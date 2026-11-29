//! Authenticated reads of the exact installed native AST graph.
use graphit_auth::{AuthError, Principal};
use graphit_core::artifact_store::PublicationScope;
use graphit_core::{
    artifact_store::{SnapshotPolicy, SourceReadLimits, StoreOwner},
    file_io::SnapshotContext,
    module_settings::Module,
};
use graphit_data::{
    CapturedLocalGraph, DataReadError, GraphNeighborhoodLimits, GraphNeighborhoodPage,
    GraphNeighborhoodRequest, GraphSample, GraphSampleLimits, GraphSchema, LocalGraphPolicy,
};
use graphit_hub::{
    ArtifactId, ArtifactType, ConcreteVersion, InstallationTarget,
    policy::RequestContext,
    registry::{HubRegistry, HubScope, InstalledBackend, InstalledPayload},
};
use std::{error::Error, fmt, io, path::PathBuf, sync::Arc};

mod entity_source;
pub use entity_source::{
    EntitySourceError, resolve_imported_entity_window, resolve_imported_entity_window_by_key,
    resolve_remote_entity_window, resolve_remote_entity_window_by_key,
};

/// The exact installed artifact and the caller's original operation context.
/// The installation is the principal's own; the transport cannot provide one.
pub struct ImportedGraphInput<'a, 'r> {
    pub registry: &'r HubRegistry,
    pub id: &'r ArtifactId,
    pub version: &'r ConcreteVersion,
    pub file_policy: &'r SnapshotPolicy,
    pub read_limits: SourceReadLimits,
    pub graph_policy: LocalGraphPolicy,
    pub request: &'a RequestContext<'a>,
}

#[derive(Debug)]
pub enum ImportedGraphError {
    Authentication(AuthError),
    InvalidInstallation,
    InstallationNotFound,
    InvalidOrigin,
    Operation(io::Error),
    Graph(DataReadError),
}
impl fmt::Display for ImportedGraphError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Authentication(e) => write!(f, "installed graph authentication: {e}"),
            Self::InvalidInstallation => f.write_str("invalid installed graph installation"),
            Self::InstallationNotFound => f.write_str("requested native AST graph not installed"),
            Self::InvalidOrigin => f.write_str("invalid native AST graph origin"),
            Self::Operation(e) => write!(f, "installed graph operation: {e}"),
            Self::Graph(e) => write!(f, "installed graph data: {e}"),
        }
    }
}
impl Error for ImportedGraphError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Authentication(e) => Some(e),
            Self::Operation(e) => Some(e),
            Self::Graph(e) => Some(e),
            _ => None,
        }
    }
}
impl From<io::Error> for ImportedGraphError {
    fn from(e: io::Error) -> Self {
        Self::Operation(e)
    }
}
impl From<DataReadError> for ImportedGraphError {
    fn from(e: DataReadError) -> Self {
        Self::Graph(e)
    }
}

/// A reader of one installed native AST graph, opened for an authorized principal.
pub struct ImportedGraph<'a, 'r> {
    input: ImportedGraphInput<'a, 'r>,
    directory: PathBuf,
    graph: Arc<CapturedLocalGraph>,
}

fn validate_installation_scope(
    registry: &HubRegistry,
    installation: &PublicationScope,
    original: &SnapshotContext,
) -> Result<(), ImportedGraphError> {
    original.check()?;
    let StoreOwner::Installation { installation_id } = installation.owner() else {
        return Err(ImportedGraphError::InvalidInstallation);
    };
    if !matches!(registry.scope(), HubScope::Global { installation_id: id } if id == installation_id.as_str())
    {
        return Err(ImportedGraphError::InvalidInstallation);
    }
    original.check()?;
    Ok(())
}

#[derive(serde::Serialize)]
pub struct InstalledAstContext {
    pub id: String,
    pub version: String,
    pub context: String,
    pub backend: &'static str,
}

/// Observe the real native AST installations. Captures grant no authorization;
/// the transport authorizes the installation AST read.
pub fn installed_ast_contexts(
    registry: &HubRegistry,
    installation: &PublicationScope,
    original: &SnapshotContext,
) -> Result<Vec<InstalledAstContext>, ImportedGraphError> {
    validate_installation_scope(registry, installation, original)?;
    let document = registry.load()?;
    let mut contexts = Vec::new();
    for (kind, _, artifact) in document.entries() {
        original.check()?;
        if kind != ArtifactType::Ast {
            continue;
        }
        for installed in &artifact.installations {
            if installed.target != InstallationTarget::GlobalNative
                || !matches!(
                    installed.backend,
                    InstalledBackend::Native | InstalledBackend::RemoteNative(_)
                )
                || !matches!(installed.payload, InstalledPayload::Original)
            {
                continue;
            }
            let id = artifact.id.as_str().to_owned();
            let version = installed.original_source.version().as_str().to_owned();
            contexts.push(InstalledAstContext {
                context: format!("{id}@{version}"),
                id,
                version,
                backend: if matches!(installed.backend, InstalledBackend::RemoteNative(_)) {
                    "remote_native"
                } else {
                    "native"
                },
            });
        }
    }
    original.check()?;
    Ok(contexts)
}

impl<'a, 'r> ImportedGraph<'a, 'r> {
    /// Run on the caller's existing blocking job while its runtime remains alive.
    pub fn query(
        &self,
        runtime: &tokio::runtime::Handle,
        query: &str,
        parameters: &std::collections::BTreeMap<String, serde_json::Value>,
        options: crate::icebug_query::QueryOptions,
    ) -> Result<crate::icebug_query::QueryResult, ImportedGraphError> {
        self.check_access()?;
        let result = crate::icebug_query::execute(
            &self.graph,
            self.input.request.snapshot(),
            runtime,
            query,
            parameters,
            options,
        );
        self.check_access()?;
        result.map_err(Into::into)
    }
    /// The caller's request is still live (not cancelled, deadline not passed).
    pub fn check_access(&self) -> Result<(), ImportedGraphError> {
        self.input.request.snapshot().check()?;
        Ok(())
    }
    /// Borrow the actual captured reader for the caller's existing owned Data job.
    /// Retain this owner and call check_access before delivery.
    pub fn reader(&self) -> Result<&Arc<CapturedLocalGraph>, ImportedGraphError> {
        self.check_access()?;
        Ok(&self.graph)
    }

    pub fn schema(&self) -> Result<GraphSchema<'_>, ImportedGraphError> {
        self.check_access()?;
        let result = self.graph.schema()?;
        self.check_access()?;
        Ok(result)
    }
    pub fn sample_graph(
        &self,
        limits: GraphSampleLimits,
    ) -> Result<GraphSample, ImportedGraphError> {
        self.check_access()?;
        let result = self.graph.sample_graph(limits);
        self.check_access()?;
        result.map_err(Into::into)
    }
    pub fn neighborhood_graph(
        &self,
        request: GraphNeighborhoodRequest<'_>,
        limits: GraphNeighborhoodLimits,
    ) -> Result<GraphNeighborhoodPage, ImportedGraphError> {
        self.check_access()?;
        let result = self.graph.neighborhood_graph(request, limits);
        self.check_access()?;
        result.map_err(Into::into)
    }
}

/// Open an exact installed AST for a principal allowed to read imported AST.
pub fn open_imported_graph<'a, 'r>(
    principal: &Principal,
    input: ImportedGraphInput<'a, 'r>,
) -> Result<ImportedGraph<'a, 'r>, ImportedGraphError> {
    principal
        .authorize_imported(Module::Ast)
        .map_err(ImportedGraphError::Authentication)?;
    validate_installation_scope(
        input.registry,
        principal.installation(),
        input.request.snapshot(),
    )?;
    let document = input.registry.load()?;
    let source = document
        .get_version(ArtifactType::Ast, input.id.as_str(), input.version)
        .and_then(|artifact| {
            artifact.installations.iter().find(|installation| {
                installation.target == InstallationTarget::GlobalNative
                    && installation.backend == InstalledBackend::Native
                    && matches!(installation.payload, InstalledPayload::Original)
                    && installation.original_source.version() == input.version
            })
        })
        .ok_or(ImportedGraphError::InstallationNotFound)?
        .original_source
        .clone();
    let directory = source.directory().as_path().join("graph.icebug");
    let graph = CapturedLocalGraph::capture(
        &directory,
        input.file_policy,
        input.read_limits,
        Arc::clone(input.request.snapshot()),
        input.graph_policy,
    )?;
    let result = ImportedGraph {
        input,
        directory,
        graph: Arc::new(graph),
    };
    result.check_access()?;
    Ok(result)
}
