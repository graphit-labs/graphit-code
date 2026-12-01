//! Explicitly selected AST readers for Live. Persisted stamps are data, never grants.
#![cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
mod read;
#[cfg(all(test, target_os = "linux"))]
pub(crate) use read::test_query_join;

use crate::{
    graph_server::GraphServer,
    knowledge_live::{ArtifactSelection, PreparedSelection},
    reference_explorer::Resources,
    source_server::{SourceServer, remote_native::Opened},
};
use graphit_ast::{
    entity_search::EntitySearch,
    imported_graph::{ImportedGraph, ImportedGraphInput, open_imported_graph},
    source_index_locator::{SourceIndexPresence, open_local_source_index},
};
use graphit_auth::{Principal, Service};
use graphit_core::{
    artifact_store::{PublicationScope, StoreOwner},
    file_io::SnapshotContext,
    project_identity::ProjectId,
    project_paths::ProjectPaths,
    version_context::VersionContext,
};
use graphit_data::{CapturedLocalGraph, remote_graph::RemoteIcebugGraph};
use graphit_hub::{
    ArtifactId, ArtifactType, ConcreteVersion, InstallationTarget,
    policy::RequestContext,
    registry::{HubScope, InstalledBackend},
};
use std::{io, sync::Arc};

/// IDs are owned before the readers borrowing them are opened by the caller.
pub(crate) struct AstSelection<'a> {
    pub(crate) selection: &'a ArtifactSelection,
    pub(crate) project_index: Option<usize>,
    pub(crate) imported: Option<(ArtifactId, ConcreteVersion)>,
    /// Where `imported` is published when it is read without being installed.
    pub(crate) published: Option<crate::remote_native_mount::published::Published>,
}

fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}
fn invalid() -> io::Error {
    io::ErrorKind::InvalidInput.into()
}
fn absent() -> io::Error {
    io::ErrorKind::NotFound.into()
}

/// `principal` must already hold installed Hub reads.
pub(crate) fn select_contexts<'a>(
    resources: &Resources<'_>,
    principal: &Principal,
    source: &SourceServer,
    selections: impl IntoIterator<Item = &'a ArtifactSelection>,
) -> io::Result<Vec<AstSelection<'a>>> {
    let mut result = Vec::new();
    for selection in selections {
        if selection.artifact_type != "ast" {
            return Err(invalid());
        }
        let mut published = None;
        let (project_index, imported) = match selection.source.as_str() {
            "project" => {
                if selection.project_id.as_deref() != Some(selection.id.as_str())
                    || selection.instance_id.is_some()
                    || selection.project_kind.is_some()
                {
                    return Err(denied());
                }
                let mut projects =
                    resources
                        .projects
                        .iter()
                        .enumerate()
                        .filter(|(_, (_, id, version))| {
                            id.to_string() == selection.id && version.version() == selection.version
                        });
                let (index, project) = projects.next().ok_or_else(absent)?;
                if projects.next().is_some() {
                    return Err(invalid());
                }
                resources.require_active(project).map_err(|failure| {
                    let (status, code) = failure.response();
                    let kind = match failure {
                        crate::reference_explorer::Failure::Physical(cause) => cause.kind(),
                        crate::reference_explorer::Failure::Stopped => io::ErrorKind::Interrupted,
                        _ => match status.as_u16() {
                            400 | 409 => io::ErrorKind::InvalidInput,
                            401 | 403 => io::ErrorKind::PermissionDenied,
                            404 => io::ErrorKind::NotFound,
                            408 | 504 => io::ErrorKind::TimedOut,
                            _ => io::ErrorKind::Other,
                        },
                    };
                    io::Error::new(kind, code)
                })?;
                (Some(index), None)
            }
            "published" => {
                // Resolved from the provider's catalogue when read; never installed here.
                published = Some(
                    crate::remote_native_mount::published::Published::from_selection(selection)
                        .ok_or_else(invalid)?,
                );
                let id = ArtifactId::new(&selection.id, resources.policy.role_reference)
                    .map_err(|_| invalid())?;
                let version =
                    ConcreteVersion::new(&selection.version, resources.policy.role_reference)
                        .map_err(|_| invalid())?;
                (None, Some((id, version)))
            }
            "hub" => {
                let id = ArtifactId::new(&selection.id, resources.policy.role_reference)
                    .map_err(|_| invalid())?;
                let version =
                    ConcreteVersion::new(&selection.version, resources.policy.role_reference)
                        .map_err(|_| invalid())?;
                let scope = principal.installation();
                let StoreOwner::Installation { installation_id } = scope.owner() else {
                    return Err(denied());
                };
                let registry = &source.policy().registry;
                if !matches!(registry.scope(),HubScope::Global {installation_id:id} if id == installation_id.as_str())
                {
                    return Err(denied());
                }
                let document = registry.load()?;
                let artifact = document
                    .get_version(ArtifactType::Ast, id.as_str(), &version)
                    .ok_or_else(absent)?;
                let mut entries = artifact.installations.iter().filter(|v| {
                    v.target == InstallationTarget::GlobalNative
                        && matches!(
                            v.backend,
                            InstalledBackend::Native | InstalledBackend::RemoteNative(_)
                        )
                });
                let installed = entries.next().ok_or_else(absent)?;
                if entries.next().is_some()
                    || crate::live_agent_catalog::selection(&installed.original_source)
                        != *selection
                {
                    return Err(denied());
                }
                (None, Some((id, version)))
            }
            _ => return Err(invalid()),
        };
        result.push(AstSelection {
            selection,
            project_index,
            imported,
            published,
        });
    }
    Ok(result)
}

enum GraphPin {
    Project,
    Local(Arc<CapturedLocalGraph>),
    Remote(Arc<RemoteIcebugGraph>),
}
enum Reader<'a> {
    Project {
        capture: Box<crate::project_graph::PreparedRead>,
        read: &'a Principal,
        installation: &'a PublicationScope,
    },
    Imported {
        graph: Box<ImportedGraph<'a, 'a>>,
        read: &'a Principal,
    },
    Remote {
        opened: &'a Opened<'a>,
        lease: &'a Service,
        read: &'a Principal,
    },
}

pub(crate) struct CapturedAstContext<'a> {
    selected: &'a AstSelection<'a>,
    source: &'a SourceServer,
    server: &'a GraphServer,
    request: &'a RequestContext<'a>,
    original: Arc<SnapshotContext>,
    graph: GraphPin,
    reader: Reader<'a>,
}
impl CapturedAstContext<'_> {
    pub(crate) fn selection(&self) -> &ArtifactSelection {
        self.selected.selection
    }
    pub(crate) fn prepared(&self) -> PreparedSelection<'_> {
        PreparedSelection::ReadContext {
            selection: self.selected.selection,
            original: &self.original,
        }
    }
    pub(crate) fn recheck(&self) -> io::Result<()> {
        self.request.snapshot().check()?;
        match &self.reader {
            Reader::Project { capture, .. } => {
                self.server.recheck_project_search(capture, self.request)?;
            }
            Reader::Imported { graph, .. } => {
                graph.check_access().map_err(io::Error::other)?;
            }
            Reader::Remote { opened, lease, .. } => {
                opened.check(lease).map_err(io::Error::other)?;
            }
        }
        self.request.snapshot().check()
    }
    fn finish(self) -> io::Result<Self> {
        self.recheck()?;
        Ok(self)
    }
}

pub(crate) async fn capture_project<'a>(
    selected: &'a AstSelection<'a>,
    project: &(ProjectPaths, ProjectId, VersionContext),
    server: &'a GraphServer,
    source: &'a SourceServer,
    read: &'a Principal,
    installation: &'a PublicationScope,
    request: &'a RequestContext<'a>,
) -> io::Result<CapturedAstContext<'a>> {
    if selected.project_index.is_none()
        || selected.imported.is_some()
        || selected.selection.id != project.1.to_string()
        || selected.selection.version != project.2.version()
    {
        return Err(denied());
    }
    let capture = server.capture_project_read(project, read, request)?;
    CapturedAstContext {
        selected,
        source,
        server,
        request,
        original: Arc::clone(request.snapshot()),
        graph: GraphPin::Project,
        reader: Reader::Project {
            capture: Box::new(capture),
            read,
            installation,
        },
    }
    .finish()
}

pub(crate) async fn capture_local_imported<'a>(
    selected: &'a AstSelection<'a>,
    server: &'a GraphServer,
    source: &'a SourceServer,
    read: &'a Principal,
    request: &'a RequestContext<'a>,
) -> io::Result<CapturedAstContext<'a>> {
    let (id, version) = selected.imported.as_ref().ok_or_else(invalid)?;
    let policy = source.policy();
    let graph = Box::new(
        open_imported_graph(
            read,
            ImportedGraphInput {
                registry: &policy.registry,
                id,
                version,
                file_policy: &policy.file,
                read_limits: policy.read,
                graph_policy: policy.native_install.graph,
                request,
            },
        )
        .map_err(io::Error::other)?,
    );
    let pin = Arc::clone(graph.reader().map_err(io::Error::other)?);
    CapturedAstContext {
        selected,
        source,
        server,
        request,
        original: Arc::clone(request.snapshot()),
        graph: GraphPin::Local(pin),
        reader: Reader::Imported { graph, read },
    }
    .finish()
}

pub(crate) async fn capture_remote_imported<'a>(
    selected: &'a AstSelection<'a>,
    server: &'a GraphServer,
    source: &'a SourceServer,
    opened: &'a Opened<'a>,
    lease: &'a Service,
    read: &'a Principal,
) -> io::Result<CapturedAstContext<'a>> {
    if selected.imported.is_none()
        || opened.selection.source().artifact_type() != ArtifactType::Ast
        || !crate::live_agent_catalog::names(selected.selection, opened.selection.source())
    {
        return Err(denied());
    }
    opened.check(lease).map_err(io::Error::other)?;
    let graph = opened
        .mount
        .graph(
            &opened.selection,
            lease,
            source.policy().native_install.graph,
        )
        .await
        .map_err(io::Error::other)?;
    CapturedAstContext {
        selected,
        source,
        server,
        request: opened.selection.request(),
        original: Arc::clone(opened.selection.request().snapshot()),
        graph: GraphPin::Remote(graph),
        reader: Reader::Remote {
            opened,
            lease,
            read,
        },
    }
    .finish()
}
