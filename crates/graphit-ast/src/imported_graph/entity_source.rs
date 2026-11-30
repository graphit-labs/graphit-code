//! Entity windows over the graph and raw Source of one captured native payload.
use super::{ImportedGraph, ImportedGraphError};
use crate::{
    entity_source::select_entity_source,
    icebug_query::QueryOptions,
    indexed_source::{IndexedSourceError, read_indexed_source, source_schema},
    project_entity_source::{resolve_named, schema_fields, validate_name_request},
    source_inspection::{IndexedSource, SourceInspection, SourceInspectionError, SourceOrigin},
};
use graphit_core::text_slice;
use graphit_data::lance_module_store::{LanceModuleStore, StoreError};
use serde_json::Value;
use std::{error::Error, fmt, io};
use tokio::runtime::Handle;

#[derive(Debug)]
pub enum EntitySourceError {
    InvalidRequest,
    Unavailable,
    Ambiguous,
    UnknownType,
    InvalidExtent,
    Imported(Box<ImportedGraphError>),
    Storage(Box<StoreError>),
    Indexed(Box<IndexedSourceError>),
    Selection(SourceInspectionError),
    Operation(io::Error),
}
impl fmt::Display for EntitySourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidRequest => "invalid entity Source request",
            Self::Unavailable => "entity or bound Source unavailable",
            Self::Ambiguous => "entity Source selection is ambiguous",
            Self::UnknownType => "entity Source type unavailable",
            Self::InvalidExtent => "invalid entity Source extent",
            Self::Imported(_) => "entity Source graph acquisition or query failed",
            Self::Storage(_) => "entity Source storage failed",
            Self::Indexed(_) => "entity Source indexed text failed",
            Self::Selection(_) => "entity Source selection failed",
            Self::Operation(_) => "entity Source operation failed",
        })
    }
}
impl Error for EntitySourceError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Imported(e) => Some(e.as_ref()),
            Self::Storage(e) => Some(e.as_ref()),
            Self::Indexed(e) => Some(e.as_ref()),
            Self::Selection(e) => Some(e),
            Self::Operation(e) => Some(e),
            _ => None,
        }
    }
}
impl From<ImportedGraphError> for EntitySourceError {
    fn from(e: ImportedGraphError) -> Self {
        Self::Imported(Box::new(e))
    }
}
impl From<io::Error> for EntitySourceError {
    fn from(e: io::Error) -> Self {
        Self::Operation(e)
    }
}

impl From<graphit_data::DataReadError> for EntitySourceError {
    fn from(error: graphit_data::DataReadError) -> Self {
        use graphit_data::DataReadError as E;
        match error {
            E::UnknownNodeLabel => Self::UnknownType,
            E::InvalidAnchorKey | E::InvalidNeighborhoodRequest => Self::InvalidRequest,
            E::Source(error) => Self::Operation(error),
            error => ImportedGraphError::Graph(error).into(),
        }
    }
}
impl From<graphit_data::remote_graph::RemoteGraphError> for EntitySourceError {
    fn from(error: graphit_data::remote_graph::RemoteGraphError) -> Self {
        use graphit_data::remote_graph::RemoteGraphError as E;
        match error {
            E::Data(error) => error.into(),
            E::Original(error) => Self::Operation(error),
            error => Self::Operation(io::Error::other(error)),
        }
    }
}

fn window(row: &[Value]) -> Result<(usize, usize), EntitySourceError> {
    let line = |cell: &Value| {
        let object = cell.as_object().ok_or(EntitySourceError::InvalidExtent)?;
        if object.len() != 2 || object.get("type").and_then(Value::as_str) != Some("INT64") {
            return Err(EntitySourceError::InvalidExtent);
        }
        object
            .get("value")
            .and_then(Value::as_str)
            .and_then(|value| value.parse::<usize>().ok())
            .filter(|value| *value > 0)
            .ok_or(EntitySourceError::InvalidExtent)
    };
    let [start, end] = row else {
        return Err(EntitySourceError::InvalidExtent);
    };
    let (start, end) = (line(start)?, line(end)?);
    if start > end {
        return Err(EntitySourceError::InvalidExtent);
    }
    Ok((start, end))
}

/// Resolve an observed extent from the supplied captured imported graph.
/// Run inside the transport's existing Data job while its read grant is retained.
pub fn resolve_imported_entity_window(
    graph: &std::sync::Arc<graphit_data::CapturedLocalGraph>,
    original: &std::sync::Arc<graphit_core::file_io::SnapshotContext>,
    runtime: &Handle,
    path: &str,
    entity: &str,
    entity_type: Option<&str>,
    options: QueryOptions,
) -> Result<(usize, usize), EntitySourceError> {
    validate_name_request(path, entity, entity_type, options)?;
    original.check()?;
    let schema = graph.schema().map_err(ImportedGraphError::Graph)?;
    let catalog = crate::icebug_query::QueryCatalog::new();
    resolve_named(
        schema_fields(schema),
        original,
        Some(path),
        entity,
        entity_type,
        options,
        false,
        |query, parameters| catalog.execute(graph, original, runtime, query, parameters, options),
        window,
    )
}

/// Resolve the same entity extent over captured remote table range handles.
/// The composing installed consumer retains its actual admission and service lease.
pub fn resolve_remote_entity_window(
    graph: &std::sync::Arc<graphit_data::remote_graph::RemoteIcebugGraph>,
    original: &std::sync::Arc<graphit_core::file_io::SnapshotContext>,
    runtime: &Handle,
    path: &str,
    entity: &str,
    entity_type: Option<&str>,
    options: QueryOptions,
) -> Result<(usize, usize), EntitySourceError> {
    validate_name_request(path, entity, entity_type, options)?;
    original.check()?;
    let catalog = crate::icebug_query::QueryCatalog::new();
    resolve_named(
        schema_fields(graph.schema()),
        original,
        Some(path),
        entity,
        entity_type,
        options,
        false,
        |query, parameters| {
            catalog.execute_remote(graph, original, runtime, query, parameters, options)
        },
        window,
    )
}

/// Resolve one PK and read only its association columns from this same payload capture.
pub fn resolve_imported_entity_window_by_key(
    graph: &std::sync::Arc<graphit_data::CapturedLocalGraph>,
    original: &std::sync::Arc<graphit_core::file_io::SnapshotContext>,
    path: &str,
    label: &str,
    key: graphit_data::GraphAnchorKey<'_>,
    row_batch_size: usize,
) -> Result<(usize, usize), EntitySourceError> {
    use crate::project_entity_source::{resolved_window, source_projection, validate_key_request};
    validate_key_request(path, label, row_batch_size)?;
    original.check()?;
    let columns = source_projection(graph.schema()?, label, false)?;
    let resolved = graph
        .resolve_query_node(label, key, row_batch_size)?
        .ok_or(EntitySourceError::Unavailable)?;
    let node = graph.read_query_node(&resolved, &columns, row_batch_size)?;
    original.check()?;
    resolved_window(&node, path)
}
/// Resolve the typed PK over the current remote pin and operation's range readers.
pub fn resolve_remote_entity_window_by_key(
    graph: &std::sync::Arc<graphit_data::remote_graph::RemoteIcebugGraph>,
    original: &std::sync::Arc<graphit_core::file_io::SnapshotContext>,
    runtime: &Handle,
    path: &str,
    label: &str,
    key: graphit_data::GraphAnchorKey<'_>,
    row_batch_size: usize,
) -> Result<(usize, usize), EntitySourceError> {
    use crate::project_entity_source::{resolved_window, source_projection, validate_key_request};
    validate_key_request(path, label, row_batch_size)?;
    original.check()?;
    let columns = source_projection(graph.schema(), label, false)?;
    let node = runtime.block_on(async {
        let resolved = graph
            .resolve_query_node(label, key, row_batch_size, std::sync::Arc::clone(original))
            .await?
            .ok_or(EntitySourceError::Unavailable)?;
        graph
            .read_query_node(
                &resolved,
                &columns,
                row_batch_size,
                std::sync::Arc::clone(original),
            )
            .await
            .map_err(EntitySourceError::from)
    })?;
    original.check()?;
    resolved_window(&node, path)
}

impl ImportedGraph<'_, '_> {
    fn entity_window(
        &self,
        runtime: &Handle,
        path: &str,
        entity: &str,
        entity_type: Option<&str>,
        options: QueryOptions,
    ) -> Result<(usize, usize), EntitySourceError> {
        self.check_access()?;
        let result = resolve_imported_entity_window(
            &self.graph,
            self.input.request.snapshot(),
            runtime,
            path,
            entity,
            entity_type,
            options,
        );
        self.check_access()?;
        result
    }

    /// Select an entity from this same registered native graph/raw payload.
    ///
    /// Call on the caller's owned blocking job. Missing raw text does not permit
    /// applying artifact coordinates to unrelated physical workspace bytes.
    pub async fn entity_source(
        &self,
        runtime: &Handle,
        path: &str,
        entity: &str,
        entity_type: Option<&str>,
        selection: &text_slice::Request,
        options: QueryOptions,
    ) -> Result<SourceInspection, EntitySourceError> {
        validate_name_request(path, entity, entity_type, options)?;
        self.entity_source_with(path, selection, || {
            self.entity_window(runtime, path, entity, entity_type, options)
        })
        .await
    }
    /// Select Source by a typed PK while retaining the same native payload/raw captures.
    pub async fn entity_source_by_key(
        &self,
        path: &str,
        label: &str,
        key: graphit_data::GraphAnchorKey<'_>,
        selection: &text_slice::Request,
        row_batch_size: usize,
    ) -> Result<SourceInspection, EntitySourceError> {
        crate::project_entity_source::validate_key_request(path, label, row_batch_size)?;
        self.entity_source_with(path, selection, || {
            resolve_imported_entity_window_by_key(
                &self.graph,
                self.input.request.snapshot(),
                path,
                label,
                key,
                row_batch_size,
            )
        })
        .await
    }
    async fn entity_source_with(
        &self,
        path: &str,
        selection: &text_slice::Request,
        window: impl FnOnce() -> Result<(usize, usize), EntitySourceError>,
    ) -> Result<SourceInspection, EntitySourceError> {
        self.input.request.snapshot().check()?;
        self.check_access()?;
        let original = self.input.request.snapshot();
        let source_path = self.directory.join("source.lance");
        match std::fs::metadata(&source_path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(EntitySourceError::Unavailable);
            }
            Err(e) => return Err(e.into()),
            Ok(_) => (),
        }
        self.check_access()?;
        let uri = source_path
            .to_str()
            .ok_or(EntitySourceError::InvalidRequest)?;
        let store = LanceModuleStore::open(uri, source_schema()).await;
        self.check_access()?;
        let snapshot = store
            .map_err(|e| EntitySourceError::Storage(Box::new(e)))?
            .snapshot();
        let (start, end) = tokio::task::block_in_place(window)?;
        let indexed = read_indexed_source(&snapshot, path, original).await;
        self.check_access()?;
        let indexed = indexed.map_err(|e| EntitySourceError::Indexed(Box::new(e)))?;
        let IndexedSource::Available(text) = indexed
            .source(original)
            .map_err(|e| EntitySourceError::Indexed(Box::new(e)))?
        else {
            return Err(EntitySourceError::Unavailable);
        };
        let result = select_entity_source(text, start, end, selection, original);
        self.schema()?;
        self.check_access()?;
        original.check()?;
        Ok(SourceInspection {
            origin: SourceOrigin::Indexed,
            selection: result.map_err(EntitySourceError::Selection)?,
        })
    }
}
