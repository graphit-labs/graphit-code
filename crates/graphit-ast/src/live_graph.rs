//! Mutable FILE publications over immutable Icebug Parquet shards.
//! The composing caller owns PROJECT/version admission and the exact private directory.
use crate::icebug_query::{QueryOptions, QueryResult};
use graphit_core::file_io::SnapshotContext;
use graphit_data::graph_writer::{GraphEdge, GraphNode, GraphValue};
use serde::{Deserialize, Serialize};
use serde_json::{Value, Value as Json, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
#[cfg(test)]
#[path = "live_graph/bench.rs"]
mod bench;
mod maintenance;
mod oracle;
mod pending;
mod portable;
#[cfg(test)]
#[path = "live_graph/remote_bench.rs"]
mod remote_bench;
mod scip;
mod scip_export;
mod snapshot;
#[cfg(test)]
#[path = "live_graph/tests.rs"]
mod tests;
use portable::{Catalog, FileFacts, Index};
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LiveGraphSchema {
    pub revision: u64,
    pub nodes: BTreeMap<String, BTreeMap<String, String>>,
    pub relationships: BTreeMap<String, BTreeSet<(String, String)>>,
}

pub struct LiveFileInput<'a> {
    pub path: &'a str,
    pub source_sha256: [u8; 32],
    pub raw_version: u64,
    pub nodes: &'a [GraphNode],
    pub edges: &'a [GraphEdge],
    pub definitions: &'a [crate::semantic_graph::scip_document::AstScipDocumentDefinition],
    pub references: &'a [crate::semantic_graph::scip_document::AstScipDocumentReference],
    pub scip_document: Option<&'a [u8]>,
    pub oracle: &'a [crate::semantic_graph::oracle::AstOracleGraphRows],
    pub oracle_file: Option<&'a crate::semantic_graph::AstGraphNode>,
    /// Original normalized parser batches awaiting their compiler; no tree or vectors.
    pub pending_compiler: Option<&'a str>,
    /// Exact selected Docker image; None for syntax-only extraction.
    pub scip_compiler: Option<&'a str>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LiveFileObservation {
    pub path: String,
    pub source_sha256: [u8; 32],
    pub file_revision: u64,
    pub raw_version: u64,
    pub scip_compiler: Option<String>,
}

/// One bounded publication. Reclaimed bytes count logical sizes of removed files.
#[derive(Clone, Debug)]
pub struct LiveGraphMaintenance {
    pub revision: u64,
    pub files: u64,
    pub consolidated_files: u64,
    pub more: bool,
    pub reclaimed_files: u64,
    pub reclaimed_directories: u64,
    pub reclaimed_bytes: u64,
}

#[derive(Debug)]
struct FileMutationError {
    path: String,
    cause: io::Error,
}
impl std::fmt::Display for FileMutationError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "FILE {:?}: {}", self.path, self.cause)
    }
}
impl std::error::Error for FileMutationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.cause)
    }
}

pub struct LiveGraph {
    directory: PathBuf,
    namespace: [u8; 32],
    state: Mutex<portable::State>,
    closed: tokio::sync::watch::Sender<()>,
    /// The last captured publication and its revision, shared by reads until a
    /// write publishes another. Captured under the graph's own service context,
    /// so a request's deadline or cancellation never invalidates it.
    published: Mutex<Option<(u64, Arc<graphit_data::CapturedLocalGraph>)>>,
    /// Footers and CSRs one revision's capture hands to the next, so an incremental write
    /// costs the next read only the shards it rewrote.
    carry: Arc<graphit_data::CaptureCarry>,
    service: Arc<SnapshotContext>,
}
fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}
fn ident(value: &str) -> io::Result<String> {
    if value.is_empty() || value.contains('\0') || value.starts_with("_Graphit") {
        return Err(invalid("invalid or reserved graph identifier"));
    }
    Ok(format!("`{}`", value.replace('`', "``")))
}
fn encoded<T: Serialize>(value: &T) -> io::Result<String> {
    serde_json::to_string(value).map_err(io::Error::other)
}
fn decoded<T: serde::de::DeserializeOwned>(value: &str) -> io::Result<T> {
    serde_json::from_str(value).map_err(|error| invalid(error.to_string()))
}
fn node_text<'a>(node: &'a GraphNode, key: &str) -> Option<&'a str> {
    match node.properties.get(key) {
        Some(GraphValue::String(value)) => Some(value),
        _ => None,
    }
}
fn ast_node(node: &GraphNode) -> io::Result<crate::semantic_graph::AstGraphNode> {
    use crate::semantic_graph::AstGraphValue;
    let properties = node
        .properties
        .iter()
        .map(|(key, value)| {
            (
                key.clone(),
                match value {
                    GraphValue::String(value) => AstGraphValue::String(value.clone()),
                    GraphValue::Int64(value) => AstGraphValue::Int64(*value),
                    GraphValue::Bool(value) => AstGraphValue::Bool(*value),
                },
            )
        })
        .collect::<BTreeMap<_, _>>();
    serde_json::from_value(json!({"label":node.label,"key":node.key,"properties":properties}))
        .map_err(io::Error::other)
}
fn update_outcomes(
    node: &mut GraphNode,
    file: &crate::semantic_graph::AstGraphNode,
) -> io::Result<()> {
    let Some(crate::semantic_graph::AstGraphValue::String(outcomes)) =
        file.properties().get("resolution_outcomes_json")
    else {
        return Err(invalid("resolution produced no FILE outcomes"));
    };
    node.properties.insert(
        "resolution_outcomes_json".into(),
        GraphValue::String(outcomes.clone()),
    );
    Ok(())
}
impl LiveGraph {
    pub fn open_path_owned(
        path: PathBuf,
        original: &Arc<SnapshotContext>,
        namespace: [u8; 32],
        create: bool,
    ) -> io::Result<Self> {
        original.check()?;
        match std::fs::metadata(&path) {
            Ok(metadata) if metadata.is_dir() => (),
            Ok(_) => return Err(invalid("local graph is not a directory")),
            Err(error) if create && error.kind() == io::ErrorKind::NotFound => {
                std::fs::create_dir(&path)?
            }
            Err(error) => return Err(error),
        }
        let manifest = path.join("icebug.json");
        let catalog = match std::fs::read(&manifest) {
            Ok(bytes) => {
                struct LiveManifest(portable::CatalogHeader);
                impl<'de> Deserialize<'de> for LiveManifest {
                    fn deserialize<D: serde::Deserializer<'de>>(
                        deserializer: D,
                    ) -> Result<Self, D::Error> {
                        struct ManifestObject;
                        impl<'de> serde::de::Visitor<'de> for ManifestObject {
                            type Value = portable::CatalogHeader;
                            fn expecting(
                                &self,
                                f: &mut std::fmt::Formatter<'_>,
                            ) -> std::fmt::Result {
                                f.write_str("a local graph manifest object")
                            }
                            fn visit_map<M: serde::de::MapAccess<'de>>(
                                self,
                                mut fields: M,
                            ) -> Result<portable::CatalogHeader, M::Error>
                            {
                                let mut catalog = None;
                                while let Some(field) = fields.next_key::<String>()? {
                                    if field == "live" {
                                        catalog = Some(fields.next_value()?);
                                    } else {
                                        fields.next_value::<serde::de::IgnoredAny>()?;
                                    }
                                }
                                catalog.ok_or_else(|| {
                                    serde::de::Error::custom("local graph has no FILE catalogue")
                                })
                            }
                        }
                        deserializer.deserialize_map(ManifestObject).map(Self)
                    }
                }
                let manifest_sha256: [u8; 32] = Sha256::digest(&bytes).into();
                let manifest: LiveManifest =
                    serde_json::from_slice(&bytes).map_err(|error| invalid(error.to_string()))?;
                Catalog::load(&path, manifest.0, manifest_sha256, original)?
            }
            Err(error) if create && error.kind() == io::ErrorKind::NotFound => {
                let mut catalog = Catalog::new(namespace);
                portable::publish(&path, None, &mut catalog, original)?;
                catalog
            }
            Err(error) => return Err(error),
        };
        if catalog.namespace != namespace {
            return Err(invalid("local graph belongs to another PROJECT/version"));
        }
        original.check()?;
        Ok(Self {
            directory: path,
            namespace,
            state: Mutex::new(portable::State {
                catalog,
                index: None,
            }),
            closed: tokio::sync::watch::channel(()).0,
            published: Mutex::new(None),
            carry: Arc::default(),
            service: Arc::new(SnapshotContext::service(
                graphit_core::file_lock::Cancellation::default(),
            )),
        })
    }
    pub fn close_notification(&self) -> tokio::sync::watch::Receiver<()> {
        self.closed.subscribe()
    }
    pub fn revision(&self) -> io::Result<u64> {
        Ok(self
            .state
            .lock()
            .map_err(|_| invalid("graph writer poisoned"))?
            .catalog
            .schema
            .revision)
    }
    pub fn schema(&self) -> io::Result<LiveGraphSchema> {
        Ok(self
            .state
            .lock()
            .map_err(|_| invalid("graph writer poisoned"))?
            .catalog
            .schema
            .clone())
    }
    pub fn namespace(&self) -> [u8; 32] {
        self.namespace
    }
    pub fn files(&self, original: &Arc<SnapshotContext>) -> io::Result<Vec<LiveFileObservation>> {
        self.files_under("", original)
    }
    pub fn files_under(
        &self,
        prefix: &str,
        original: &Arc<SnapshotContext>,
    ) -> io::Result<Vec<LiveFileObservation>> {
        if prefix.contains('\0') || prefix.ends_with('/') {
            return Err(invalid("invalid FILE prefix"));
        }
        original.check()?;
        let state = self
            .state
            .lock()
            .map_err(|_| invalid("graph writer poisoned"))?;
        state
            .catalog
            .files
            .range(prefix.to_owned()..)
            .take_while(|(path, _)| path.starts_with(prefix))
            .filter(|(path, _)| {
                prefix.is_empty()
                    || path.as_str() == prefix
                    || path
                        .strip_prefix(prefix)
                        .is_some_and(|suffix| suffix.starts_with('/'))
            })
            .map(|(_, file)| {
                original.check()?;
                Ok(file.observation.clone())
            })
            .collect()
    }
    pub fn file_observation(
        &self,
        path: &str,
        original: &Arc<SnapshotContext>,
    ) -> io::Result<Option<LiveFileObservation>> {
        original.check()?;
        Ok(self
            .state
            .lock()
            .map_err(|_| invalid("graph writer poisoned"))?
            .catalog
            .files
            .get(path)
            .map(|file| file.observation.clone()))
    }
    pub fn replace_file(
        &self,
        input: LiveFileInput<'_>,
        original: &Arc<SnapshotContext>,
    ) -> io::Result<u64> {
        self.mutate(input.path, Some(input), None, original)
    }
    pub fn enrich_file(
        &self,
        input: LiveFileInput<'_>,
        expected: u64,
        original: &Arc<SnapshotContext>,
    ) -> io::Result<u64> {
        self.mutate(input.path, Some(input), Some(expected), original)
    }
    pub fn remove_file(&self, path: &str, original: &Arc<SnapshotContext>) -> io::Result<u64> {
        self.mutate(path, None, None, original)
    }
    fn mutate(
        &self,
        path: &str,
        replacement: Option<LiveFileInput<'_>>,
        expected: Option<u64>,
        original: &Arc<SnapshotContext>,
    ) -> io::Result<u64> {
        portable::mutate(self, path, replacement, expected, original)
    }
    pub fn query(
        &self,
        query: &str,
        parameters: &BTreeMap<String, Json>,
        options: QueryOptions,
        original: &Arc<SnapshotContext>,
    ) -> io::Result<QueryResult> {
        self.with_graph(original, |graph| {
            crate::icebug_query::execute(
                graph,
                original,
                &tokio::runtime::Handle::try_current().map_err(io::Error::other)?,
                query,
                parameters,
                options,
            )
        })?
    }
    /// Read the current publication. Reads share one capture per revision: a read
    /// recaptures (under the writer mutex, so it sees a whole publication) only after
    /// a write published a newer revision. While a write is in progress a read uses
    /// the last capture instead of waiting for it; only the first read waits.
    /// The capture retains its open files, so reads never coordinate Source,
    /// search or embedding publication beyond that one capture.
    pub fn with_graph<T>(
        &self,
        original: &Arc<SnapshotContext>,
        read: impl FnOnce(&Arc<graphit_data::CapturedLocalGraph>) -> T,
    ) -> io::Result<T> {
        original.check()?;
        let graph = self.current_capture()?;
        original.check()?;
        let result = read(&graph);
        original.check()?;
        Ok(result)
    }
    fn current_capture(&self) -> io::Result<Arc<graphit_data::CapturedLocalGraph>> {
        use graphit_core::{brand::Brand, config::ConfigSnapshot};
        // A kept capture answers only while the directory still holds its manifest:
        // one stat, so a graph replaced or removed underneath is captured again.
        let cached = || {
            self.published
                .lock()
                .map(|published| {
                    published
                        .clone()
                        .filter(|(_, graph)| graph.manifest_unchanged(&self.directory))
                })
                .map_err(|_| invalid("graph capture poisoned"))
        };
        let state = match self.state.try_lock() {
            Ok(state) => state,
            Err(std::sync::TryLockError::WouldBlock) => match cached()? {
                Some((_, graph)) => return Ok(graph),
                None => self
                    .state
                    .lock()
                    .map_err(|_| invalid("graph writer poisoned"))?,
            },
            Err(std::sync::TryLockError::Poisoned(_)) => {
                return Err(invalid("graph writer poisoned"));
            }
        };
        let revision = state.catalog.schema.revision;
        if let Some((captured, graph)) = cached()?
            && captured == revision
        {
            return Ok(graph);
        }
        let config = ConfigSnapshot::new(&Brand::default(), [])?;
        let policy = graphit_data::LocalGraphPolicy::resolve(&config, &self.service)?;
        let graph = Arc::new(
            graphit_data::CapturedLocalGraph::capture_generated_carrying(
                &self.directory,
                Arc::clone(&self.service),
                policy,
                &self.carry,
            )
            .map_err(io::Error::other)?,
        );
        *self
            .published
            .lock()
            .map_err(|_| invalid("graph capture poisoned"))? = Some((revision, Arc::clone(&graph)));
        drop(state);
        Ok(graph)
    }
    /// Close the shared capture's files before obsolete shards are removed (Windows
    /// cannot remove a directory while one of its files is still open).
    fn release_capture(&self) -> io::Result<()> {
        self.published
            .lock()
            .map_err(|_| invalid("graph capture poisoned"))?
            .take();
        Ok(())
    }
}
