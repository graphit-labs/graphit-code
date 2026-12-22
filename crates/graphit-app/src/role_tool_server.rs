//! Local MCP tools authenticated by the actual run-owned Role credential.
use crate::{
    agent_catalog::Surface,
    source_server::SourcePolicy,
    task_server::{
        TaskPolicy, TaskServer,
        request::{Arguments, Credential, Origin, Selection},
    },
};
use axum::{
    Router,
    http::{HeaderMap, request::Parts},
};
use graphit_auth::{Principal, PrincipalKind, ProjectSelection};
use graphit_core::{
    artifact_store::PublicationScope, config::ConfigSnapshot, file_lock::Cancellation,
    project_identity::ProjectId, project_paths::ProjectPaths, version_context::VersionContext,
};
use graphit_daemon::auth_startup::DaemonAuth;
use graphit_data::knowledge_index::{KnowledgeHeadReadLimits, KnowledgeIndexReadLimits};
use graphit_hub::policy::RequestContext;
use graphit_records::memory_store::{MemoryStoreReadLimits, MemoryStoreWriteLimits};
use graphit_runtime::instructions::InstructionLimits;
use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ListToolsResult,
        PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
    },
    service::RequestContext as McpRequestContext,
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
    },
};
use serde_json::{Value, json};
use std::{io, num::NonZeroUsize, sync::Arc, time::Instant};
use tokio::{sync::oneshot, task::JoinSet};
use tokio_util::sync::CancellationToken;
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
mod answer;
mod ast;
mod catalog;
mod git;
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
mod hub;
mod knowledge;
mod memory;
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
pub(crate) mod references;
mod search;
pub(crate) mod session_hook;
mod skill;
mod source;

/// Effective producer policies; none grants access or installs a profile.
#[derive(Clone)]
pub struct RoleToolPolicy {
    pub source: SourcePolicy,
    pub memory_read: MemoryStoreReadLimits,
    pub memory_write: MemoryStoreWriteLimits,
    pub task_max_query_bytes: NonZeroUsize,
    pub knowledge: KnowledgeIndexReadLimits,
    pub knowledge_heads: KnowledgeHeadReadLimits,
    pub instructions: InstructionLimits,
    pub config: ConfigSnapshot,
}
impl RoleToolPolicy {
    /// Resolve the current content policies; these bounds do not grant access.
    pub(crate) fn capture(source: SourcePolicy, config: ConfigSnapshot) -> io::Result<Self> {
        use graphit_data::knowledge_index::KnowledgeIndexContentLimits;
        use std::num::{NonZeroU32, NonZeroU64, NonZeroUsize};
        let content = source.native_install.hub.content();
        let n = |value| {
            NonZeroUsize::new(value).ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))
        };
        let rows = n(content.max_collection_entries)?;
        let text = n(content.max_output_bytes)?;
        let input = n(content.max_input_bytes)?;
        let scalar = n(content.max_scalar_bytes)?;
        let batch_rows = NonZeroU32::new(8192).expect("Lance scanner batch default is positive");
        let memory_read = MemoryStoreReadLimits {
            max_query_bytes: text,
            batch_rows,
        };
        let policy = Self {
            memory_read,
            memory_write: MemoryStoreWriteLimits {
                read: memory_read,
                max_input_bytes: input,
                max_row_bytes: input,
            },
            task_max_query_bytes: text,
            knowledge: KnowledgeIndexReadLimits {
                content: KnowledgeIndexContentLimits {
                    max_identifier_bytes: scalar,
                },

                batch_rows,
            },
            knowledge_heads: KnowledgeHeadReadLimits {
                max_slug_bytes: scalar,

                batch_rows,
            },
            instructions: InstructionLimits {
                max_templates: rows,
                max_template_bytes: input,
                max_values: rows,
                max_variable_bytes: scalar,
                max_output_bytes: text,
                fuel: NonZeroU64::new(10_000).expect("current renderer fuel is positive"),
                recursion: n(content.max_depth)?,
            },
            source,
            config,
        };
        Ok(policy)
    }
}
/// Optional non-authority selector data for a run outside the daemon current project.
pub const ROLE_SELECTION_HEADER: &str = "x-graphit-role-selection";
type SelectedProject = (ProjectPaths, ProjectId, VersionContext);
type Projects = Vec<SelectedProject>;
fn header_selection(
    headers: &HeaderMap,
    policy: &TaskPolicy,
) -> Result<Option<Selection>, &'static str> {
    headers
        .get(ROLE_SELECTION_HEADER)
        .map(|value| {
            // The captured selector is UTF-8 JSON, including literal native paths.
            let raw = value.as_bytes();
            if raw.len() > policy.content.max_input_bytes {
                return Err("invalid_selection");
            }
            serde_json::from_slice(raw).map_err(|_| "invalid_selection")
        })
        .transpose()
}
#[cfg(test)]
type NativeGate = (
    std::sync::mpsc::Sender<Cancellation>,
    tokio::sync::oneshot::Receiver<()>,
);
struct State {
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    graph: crate::graph_server::GraphServer,
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    semantic: crate::source_server::SemanticModelSlot,
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    local_models: crate::source_server::LocalModelControlSlot,
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    hub_http: Option<reqwest::Client>,
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    hub_allow_loopback_http: bool,
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    hub_verifiers: Option<Arc<graphit_daemon::broker_verifiers::BrokerVerifierCache>>,
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    memory_rescans: std::sync::RwLock<Arc<[graphit_daemon::supervisor::ProjectRescanHandle]>>,
    #[cfg(test)]
    gate: std::sync::Mutex<Option<NativeGate>>,
    #[cfg(test)]
    before_delivery: std::sync::Mutex<Option<NativeGate>>,
    auth: Arc<DaemonAuth>,
    live_projects: Arc<crate::live_project_selections::LiveProjectSelections>,
    task: TaskPolicy,
    policy: RoleToolPolicy,
    tasks: TaskServer,
    stop: CancellationToken,
    jobs: tokio::sync::Mutex<JoinSet<()>>,
}
/// A dedicated Role endpoint; a Runtime or Local credential cannot substitute for a Role.
#[derive(Clone)]
pub struct RoleToolServer(Arc<State>);
impl RoleToolServer {
    /// Build a route while retaining the component for cancellation and shutdown.
    /// The daemon supplies its own issuer and previously resolved project tuples.
    ///
    /// ```no_run
    /// use std::{io, sync::Arc};
    /// use axum::Router;
    /// use graphit_app::role_tool_server::{RoleToolPolicy, RoleToolServer};
    /// use graphit_core::{project_identity::ProjectId, project_paths::ProjectPaths,
    ///     version_context::VersionContext};
    /// use graphit_daemon::auth_startup::DaemonAuth;
    /// use tokio_util::sync::CancellationToken;
    /// fn attach(
    ///     auth: Arc<DaemonAuth>,
    ///     projects: Arc<Vec<(ProjectPaths, ProjectId, VersionContext)>>,
    ///     current: usize,
    ///     policy: RoleToolPolicy,
    ///     stop: CancellationToken,
    /// ) -> io::Result<(RoleToolServer, Router)> {
    ///     let roles = RoleToolServer::new(auth, projects, current, policy, stop)?;
    ///     let router = Router::new().nest("/roles", roles.router());
    ///     Ok((roles, router))
    /// }
    /// ```
    pub fn new(
        auth: Arc<DaemonAuth>,
        projects: Arc<Projects>,
        current: usize,
        policy: RoleToolPolicy,
        stop: CancellationToken,
    ) -> io::Result<Self> {
        let task = crate::foreground_tasks::task_policy(
            &policy.source.native_install.hub,
            policy.source.binding,
        )?;
        let tasks = TaskServer::new(
            Arc::clone(&auth),
            Arc::clone(&projects),
            current,
            task.clone(),
            stop.child_token(),
        )?;
        if policy.config.brand() != policy.source.installation.brand()
            || policy.source.installation.brand() != auth.installation().brand()
            || task.content.max_input_bytes != policy.source.content.max_input_bytes
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "inconsistent Role tool policy",
            ));
        }
        let live_projects = Arc::new(crate::live_project_selections::LiveProjectSelections::new(
            Arc::clone(&projects),
            current,
        ));
        #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
        let graph = {
            let mut graph = crate::graph_server::GraphServer::new(
                Arc::clone(&auth),
                policy.source.clone(),
                stop.child_token(),
            )?;
            graph.attach_projects(policy.config.clone(), Arc::clone(&live_projects))?;
            graph
        };
        Ok(Self(Arc::new(State {
            #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
            graph,
            #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
            semantic: Arc::new(std::sync::RwLock::new(None)),
            #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
            local_models: Arc::new(std::sync::RwLock::new(None)),
            #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
            hub_http: None,
            #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
            hub_allow_loopback_http: false,
            #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
            hub_verifiers: None,
            #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
            memory_rescans: std::sync::RwLock::new(Arc::from([])),
            #[cfg(test)]
            gate: std::sync::Mutex::new(None),
            #[cfg(test)]
            before_delivery: std::sync::Mutex::new(None),
            auth,
            live_projects,
            task,
            policy,
            tasks,
            stop,
            jobs: tokio::sync::Mutex::new(JoinSet::new()),
        })))
    }
    /// Share the owner's operational selection before any route clones are served.
    pub(crate) fn with_live_projects(
        self,
        live: Arc<crate::live_project_selections::LiveProjectSelections>,
    ) -> io::Result<Self> {
        let mut state = Arc::try_unwrap(self.0).map_err(|_| {
            io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Role selections already shared",
            )
        })?;
        state.tasks = state.tasks.with_live_projects(Arc::clone(&live))?;
        #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
        state
            .graph
            .attach_projects(state.policy.config.clone(), Arc::clone(&live))?;
        state.live_projects = live;
        Ok(Self(Arc::new(state)))
    }
    /// Reuse the daemon's graph registry and readers before serving Role routes.
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    pub(crate) fn with_graph_server(
        mut self,
        graph: crate::graph_server::GraphServer,
    ) -> io::Result<Self> {
        let state = Arc::get_mut(&mut self.0)
            .ok_or_else(|| io::Error::other("Role graph already shared"))?;
        state.graph = graph;
        Ok(self)
    }
    /// Share transport owners before serving. Every operation still captures Role authority.
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    pub(crate) fn with_hub_transport(
        mut self,
        http: reqwest::Client,
        allow_loopback_http: bool,
        verifiers: Option<Arc<graphit_daemon::broker_verifiers::BrokerVerifierCache>>,
    ) -> io::Result<Self> {
        let state = Arc::get_mut(&mut self.0).ok_or_else(|| {
            io::Error::other("Role Hub transport must be captured before serving")
        })?;
        state.hub_http = Some(http);
        state.hub_allow_loopback_http = allow_loopback_http;
        state.hub_verifiers = verifiers;
        Ok(self)
    }
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    pub(crate) fn with_local_model_control(
        mut self,
        slot: crate::source_server::LocalModelControlSlot,
    ) -> io::Result<Self> {
        let state = Arc::get_mut(&mut self.0).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Role model control already shared",
            )
        })?;
        state.tasks.attach_local_model_control(Arc::clone(&slot))?;
        state.local_models = slot;
        Ok(self)
    }

    /// Share the daemon's actual model slot; it contains no Role admission.
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    pub(crate) fn with_semantic_slot(
        mut self,
        slot: crate::source_server::SemanticModelSlot,
    ) -> io::Result<Self> {
        let state = Arc::get_mut(&mut self.0).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Role model slot already shared",
            )
        })?;
        state.semantic = slot;
        Ok(self)
    }
    /// Replace the owner's current wake hints; no handle grants project access.
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    pub(crate) fn attach_memory_rescans(
        &self,
        handles: Arc<[graphit_daemon::supervisor::ProjectRescanHandle]>,
    ) -> io::Result<()> {
        self.0.tasks.attach_rescans(Arc::clone(&handles))?;
        *self
            .0
            .memory_rescans
            .write()
            .map_err(|_| io::Error::other("Memory rescans poisoned"))? = handles;
        Ok(())
    }
    /// Dispatch to the retained owner's exact selection after caller authorization.
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    pub(crate) fn request_project_rescan(
        &self,
        paths: &ProjectPaths,
        id: ProjectId,
        version: &VersionContext,
    ) -> io::Result<()> {
        let handles = self
            .0
            .memory_rescans
            .read()
            .map_err(|_| io::Error::other("PROJECT rescans unavailable"))?;
        let handle = handles
            .iter()
            .find(|handle| {
                let key = handle.key();
                key.id == id && key.checkout == paths.root() && key.version == version.version()
            })
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "PROJECT rescan owner unavailable")
            })?;
        if handle.request_rescan() {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "PROJECT rescan owner stopped",
            ))
        }
    }
    /// Cancels admission and joins actual native operations before issuer teardown.
    pub async fn shutdown(&self) -> io::Result<()> {
        self.0.stop.cancel();
        let tasks = self.0.tasks.shutdown().await;
        let mut jobs = self.0.jobs.lock().await;
        let mut failed = false;
        while let Some(result) = jobs.join_next().await {
            failed |= result.is_err();
        }
        tasks?;
        if failed {
            Err(io::Error::other("Role native operation failed to join"))
        } else {
            Ok(())
        }
    }
    /// Merge this router at an explicit Role path in the daemon-owned listener.
    pub fn router(&self) -> Router {
        let factory = self.clone();
        let mut config = StreamableHttpServerConfig::default();
        config.cancellation_token = self.0.stop.clone();
        config.max_request_body_bytes = self.0.task.content.max_input_bytes;
        Router::new().nest_service(
            "/mcp",
            StreamableHttpService::new(
                move || Ok(factory.clone()),
                Arc::new(LocalSessionManager::default()),
                config,
            ),
        )
    }
    async fn call(
        &self,
        operation: catalog::Operation,
        selection: Selection,
        input: Value,
        credential: Credential,
        transport: CancellationToken,
    ) -> CallToolResult {
        if !matches!(&credential.origin, Origin::Role) {
            return failed("role_credential_required");
        }
        let input = Some(input);
        let snapshot = match self.0.live_projects.snapshot() {
            Ok(snapshot) => snapshot,
            Err(_) => return failed("selection_unavailable"),
        };
        let Some(current) = snapshot.current else {
            return failed("selection_unavailable");
        };
        let selected = match selection.select(&snapshot.projects, current) {
            Ok(selected) => snapshot.projects[selected].clone(),
            Err(cause) => return failed(cause),
        };
        drop(snapshot);
        if let Err(cause) = require_active(&self.0, &selected) {
            return crate::mcp_output::typed_error(cause);
        }
        let cancel = Cancellation::default();
        let _cancel = CancelOnDrop(cancel.clone());
        let state = Arc::clone(&self.0);
        let deadline = Instant::now() + state.task.timeout;
        let (mut send, receive) = oneshot::channel();
        {
            let mut jobs = tokio::select! {
                jobs=state.jobs.lock()=>jobs,
                ()=transport.cancelled()=>return failed("cancelled"),
                ()=state.stop.cancelled()=>return failed("stopped"),
                ()=tokio::time::sleep_until(deadline.into())=>return failed("deadline"),
            };
            while jobs.try_join_next().is_some() {}
            if state.stop.is_cancelled() {
                return failed("stopped");
            }
            let owner = Arc::clone(&state);
            let original_cancel = cancel.clone();
            jobs.spawn(async move {
                let result = if operation.git() {
                    git::run(
                        Arc::clone(&owner),
                        selected,
                        operation,
                        input,
                        credential,
                        original_cancel,
                        deadline,
                        &mut send,
                    )
                    .await
                    .map(RoleOutput::Structured)
                } else {
                    execute(
                        &owner,
                        selected,
                        operation,
                        input,
                        credential,
                        &original_cancel,
                        deadline,
                    )
                    .await
                    .map(|value| {
                        if operation == catalog::Operation::SessionHook {
                            RoleOutput::Text(
                                value.as_str().expect("typed Role hook output").to_owned(),
                            )
                        } else {
                            RoleOutput::Structured(value)
                        }
                    })
                };
                let _ = send.send(result);
            });
        }
        let result = tokio::select! {
            biased;
            result=receive=>result.unwrap_or_else(|_|Err(error("native_job_failed"))),
            ()=transport.cancelled()=>Err(error("cancelled")),
            ()=state.stop.cancelled()=>Err(error("stopped")),
            ()=tokio::time::sleep_until(deadline.into())=>Err(error("deadline")),
        };
        match result {
            Ok(RoleOutput::Text(value)) => CallToolResult::success(vec![ContentBlock::text(value)]),
            Ok(RoleOutput::Structured(value)) => crate::mcp_output::typed(value),
            Err(value) => crate::mcp_output::typed_error(value),
        }
    }
}
enum RoleOutput {
    Structured(Value),
    Text(String),
}
struct CancelOnDrop(Cancellation);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}
type ToolResult = Result<Value, Value>;
fn require_active(state: &State, selected: &SelectedProject) -> Result<(), Value> {
    let (paths, id, version) = selected;
    if !state
        .live_projects
        .is_active(paths, *id, version)
        .map_err(|_| error("selection_unavailable"))?
    {
        return Err(error("selection_unavailable"));
    }
    Ok(())
}

/// The Role principal of `credential`, bound to `project`. Runtime and Local credentials
/// cannot substitute for a Role.
fn role_principal(
    state: &State,
    credential: &Credential,
    project: ProjectSelection<'_>,
) -> Result<Principal, graphit_auth::AuthError> {
    if !matches!(credential.origin, Origin::Role) {
        return Err(graphit_auth::AuthError::Denied);
    }
    let binding = credential.role_binding.unwrap_or(state.task.binding);
    state
        .auth
        .issuer()
        .verify_role_for(&credential.bearer, binding)?
        .with_project(project)
}
/// The role a Role principal was minted for.
fn role_of(principal: &Principal) -> Option<graphit_hub::native::Role> {
    match principal.kind() {
        PrincipalKind::Role { reference, .. } => Some(reference.role()),
        _ => None,
    }
}

fn error(code: &'static str) -> Value {
    json!({"code":code})
}
fn failed(code: &'static str) -> CallToolResult {
    crate::mcp_output::typed_error(error(code))
}
fn parse<T: serde::de::DeserializeOwned>(input: Option<Value>) -> Result<T, Value> {
    serde_json::from_value(input.unwrap_or_else(|| json!({})))
        .map_err(|_| error("invalid_arguments"))
}
async fn execute(
    state: &State,
    selected: SelectedProject,
    operation: catalog::Operation,
    input: Option<Value>,
    credential: Credential,
    cancel: &Cancellation,
    deadline: Instant,
) -> ToolResult {
    let original = RequestContext::new(state.task.content, cancel, deadline)
        .map_err(|_| error("request_cancelled_or_expired"))?;
    require_active(state, &selected)?;
    let (paths, id, version) = &selected;
    let project =
        PublicationScope::project(paths, *id).map_err(|_| error("project_capture_failed"))?;
    let effective_binding = credential.role_binding.unwrap_or(state.task.binding);
    let principal = role_principal(
        state,
        &credential,
        ProjectSelection {
            scope: &project,
            version,
        },
    )
    .map_err(|_| error("authentication_or_permission_denied"))?;
    // The Source composer authorizes this operation itself.
    if operation == catalog::Operation::Source {
        let value = source::read(state, &principal, input, &original).await?;
        require_active(state, &selected)?;
        return Ok(value);
    }
    #[cfg(test)]
    {
        let gate = state.gate.lock().unwrap().take();
        if let Some((started, release)) = gate {
            started.send(cancel.clone()).unwrap();
            let _ = release.await;
            original
                .snapshot()
                .check()
                .map_err(|_| error("request_cancelled_or_expired"))?;
        }
    }
    require_active(state, &selected)?;
    let value = match operation {
        catalog::Operation::Skill => skill::read(
            state,
            paths,
            effective_binding,
            &principal,
            input,
            &original,
        ),
        catalog::Operation::SessionHook => {
            session_hook::read(state, paths, &principal, input, &original).await
        }
        op if op.memory() => {
            #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
            let rescans = if op.write() {
                let handles = state
                    .memory_rescans
                    .read()
                    .map_err(|_| error("rescan_unavailable"))?;
                Some(Arc::clone(&*handles))
            } else {
                None
            };
            #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
            let rescan = rescans.as_deref().and_then(|handles| {
                handles.iter().find(|handle| {
                    let key = handle.key();
                    key.id == *id
                        && key.checkout == paths.root()
                        && key.version == version.version()
                })
            });
            #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
            let rescan = None;
            memory::execute(state, &principal, op, input, &original, rescan).await
        }
        op if op.knowledge() => knowledge::execute(state, &principal, op, input, &original).await,
        #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
        op if op.answer() => {
            let rescan = if op.write() {
                let handles = state
                    .memory_rescans
                    .read()
                    .map_err(|_| error("rescan_unavailable"))?;
                Some(Arc::clone(&*handles))
            } else {
                None
            };
            let rescan = rescan.as_deref().and_then(|handles| {
                handles.iter().find(|handle| {
                    let key = handle.key();
                    key.id == *id
                        && key.checkout == paths.root()
                        && key.version == version.version()
                })
            });
            answer::execute(
                state,
                &principal,
                effective_binding,
                input,
                &original,
                rescan,
            )
            .await
        }
        #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
        op if op.hub() => {
            hub::read(
                state,
                &principal,
                &selected,
                effective_binding,
                op,
                input,
                &original,
            )
            .await
        }
        #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
        op if op.references() => references::read(state, &principal, op, input, &original).await,
        #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
        op if op.ast() => ast::execute(state, &principal, &selected, op, input, &original).await,
        catalog::Operation::Mesh => {
            crate::task_server::TaskServer::role_mesh(&selected, &principal, input, &original)
                .map_err(error)
        }
        _ => Err(error("unknown_tool")),
    }?;
    #[cfg(test)]
    {
        let gate = state.before_delivery.lock().unwrap().take();
        if let Some((started, release)) = gate {
            started.send(cancel.clone()).unwrap();
            let _ = release.await;
        }
    }
    let post = original
        .snapshot()
        .check()
        .map_err(|_| error("request_cancelled_or_expired"))
        .and_then(|()| require_active(state, &selected));
    // A confirmed write stays a success; only reads are withdrawn after a late failure.
    if let Err(cause) = post
        && !operation.write()
    {
        return Err(cause);
    }
    let length = if operation == catalog::Operation::SessionHook {
        value.as_str().expect("typed Role hook output").len()
    } else {
        serde_json::to_vec(&value)
            .map_err(|_| error("response_encoding_failed"))?
            .len()
    };
    if length > state.task.content.max_output_bytes && !operation.write() {
        return Err(error("response_limit"));
    }
    Ok(value)
}
impl RoleToolServer {
    /// Resolve the caller's selection: explicit `project`, else the run's header selection.
    fn selection(
        &self,
        project: Option<Value>,
        headers: &HeaderMap,
    ) -> Result<Selection, &'static str> {
        let Some(project) = project else {
            return Ok(header_selection(headers, &self.0.task)?.unwrap_or_default());
        };
        let project = project.as_str().ok_or("invalid_project")?;
        let snapshot = self
            .0
            .live_projects
            .snapshot()
            .map_err(|_| "selection_unavailable")?;
        match crate::agent_catalog::resolve_project(project, &snapshot.projects, snapshot.current)?
        {
            crate::agent_catalog::Target::Local(index) => {
                let (paths, id, version) = &snapshot.projects[index];
                Ok(Selection {
                    project_dir: graphit_core::native_path::NativePath::new(
                        paths.root().to_owned(),
                    )
                    .ok(),
                    project_id: Some(*id),
                    project_version: Some(version.version().to_owned()),
                })
            }
            crate::agent_catalog::Target::Context { .. } => Err("project_context_unsupported"),
        }
    }

    /// One catalogue call (or the hidden hook) with the caller's own credential.
    /// `headers` only supply the run's optional selection header.
    pub(crate) async fn dispatch(
        &self,
        call: CallToolRequestParams,
        headers: &HeaderMap,
        credential: Credential,
        transport: CancellationToken,
    ) -> CallToolResult {
        let brand = self.0.policy.source.installation.brand();
        let args = call.arguments.unwrap_or_default();
        if catalog::is_session_hook(brand, &call.name) {
            // The hook command keeps its envelope: `{selection, input}`.
            let arguments = match serde_json::from_value::<Arguments>(Value::Object(args)) {
                Ok(arguments) => arguments,
                Err(_) => return failed("invalid_arguments"),
            };
            let selection = match self.selection(None, headers) {
                Ok(header)
                    if arguments.selection.project_dir.is_none()
                        && arguments.selection.project_id.is_none()
                        && arguments.selection.project_version.is_none() =>
                {
                    header
                }
                Ok(_) => arguments.selection,
                Err(code) => return failed(code),
            };
            return self
                .call(
                    catalog::Operation::SessionHook,
                    selection,
                    arguments.input.unwrap_or_else(|| json!({})),
                    credential,
                    transport,
                )
                .await;
        }
        let Some(entry) = crate::agent_catalog::find(brand, Surface::Role, &call.name) else {
            return failed("unknown_tool");
        };
        if entry.name == crate::agent_catalog::SEARCH {
            if let Err(code) = entry.check(&args) {
                return failed(code);
            }
            return search::run(self, args, headers, &credential, transport).await;
        }
        self.dispatch_entry(entry, args, headers, credential, transport)
            .await
    }

    /// One catalogue call other than `search`.
    async fn dispatch_entry(
        &self,
        entry: &'static crate::agent_catalog::Entry,
        mut args: serde_json::Map<String, Value>,
        headers: &HeaderMap,
        credential: Credential,
        transport: CancellationToken,
    ) -> CallToolResult {
        if let Err(code) = entry.check(&args) {
            return failed(code);
        }
        let selection = match self.selection(args.remove("project"), headers) {
            Ok(selection) => selection,
            Err(code) => return failed(code),
        };
        if let Some(operation) = entry.name.strip_prefix("task_") {
            let write = crate::task_server::operation(operation).unwrap_or(false);
            if !matches!(&credential.origin, Origin::Role) {
                return failed("role_credential_required");
            }
            let arguments = Arguments {
                selection,
                input: Some(Value::Object(args)),
            };
            return crate::task_server::mcp_result(
                self.0
                    .tasks
                    .call(arguments, operation, write, credential, transport)
                    .await,
            );
        }
        let (operation, input) = match catalog::translate(
            entry,
            args,
            self.0.policy.source.native_install.hub.content(),
            || self.0.auth.issuer().active_broker(),
        ) {
            Ok(translated) => translated,
            Err(code) => return failed(code),
        };
        let mut result = self
            .call(operation, selection, input, credential, transport)
            .await;
        if let Some(value) = result.structured_content.as_mut() {
            crate::agent_catalog::encode_cursors(value);
        }
        result
    }
}

impl ServerHandler for RoleToolServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }
    fn get_tool(&self, name: &str) -> Option<Tool> {
        let brand = self.0.policy.source.installation.brand();
        crate::agent_catalog::find(brand, Surface::Role, name).map(|entry| entry.tool(brand))
    }
    async fn list_tools(
        &self,
        params: Option<PaginatedRequestParams>,
        context: McpRequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        if params.is_some_and(|p| p.cursor.is_some()) {
            return Err(ErrorData::invalid_params("unsupported cursor", None));
        }
        let parts = context
            .extensions
            .get::<Parts>()
            .ok_or_else(|| ErrorData::invalid_params("role credential required", None))?;
        let credential = Credential::read(&parts.headers, &self.0.task)
            .map_err(|_| ErrorData::invalid_params("role credential required", None))?;
        let cancel = Cancellation::default();
        let _cancel = CancelOnDrop(cancel.clone());
        if context.ct.is_cancelled() || self.0.stop.is_cancelled() {
            cancel.cancel();
        }
        let original = RequestContext::new(
            self.0.task.content,
            &cancel,
            Instant::now() + self.0.task.timeout,
        )
        .map_err(|_| ErrorData::invalid_params("request expired", None))?;
        if !matches!(&credential.origin, Origin::Role) {
            return Err(ErrorData::invalid_params("role credential required", None));
        }
        let snapshot = self
            .0
            .live_projects
            .snapshot()
            .map_err(|_| ErrorData::invalid_params("Role selection unavailable", None))?;
        let current = snapshot
            .current
            .ok_or_else(|| ErrorData::invalid_params("Role selection unavailable", None))?;
        let selected = header_selection(&parts.headers, &self.0.task)
            .map_err(|_| ErrorData::invalid_params("invalid Role selection", None))?
            .unwrap_or_default()
            .select(&snapshot.projects, current)
            .map_err(|_| ErrorData::invalid_params("Role selection unavailable", None))?;
        let selected = &snapshot.projects[selected];
        require_active(&self.0, selected)
            .map_err(|_| ErrorData::invalid_params("Role selection unavailable", None))?;
        let (paths, id, version) = selected;
        let project = PublicationScope::project(paths, *id)
            .map_err(|_| ErrorData::invalid_params("project capture failed", None))?;
        let grant = role_principal(
            &self.0,
            &credential,
            ProjectSelection {
                scope: &project,
                version,
            },
        )
        .map_err(|_| ErrorData::invalid_params("role credential denied", None))?;
        let tools: Vec<Tool> = crate::agent_catalog::surface(Surface::Role)
            .filter(|entry| entry.need.granted(&grant))
            .map(|entry| entry.tool(paths.brand()))
            .collect();
        if context.ct.is_cancelled() || self.0.stop.is_cancelled() {
            cancel.cancel();
        }
        original
            .snapshot()
            .check()
            .map_err(|_| ErrorData::invalid_params("request expired", None))?;
        require_active(&self.0, selected)
            .map_err(|_| ErrorData::invalid_params("Role selection unavailable", None))?;
        Ok(ListToolsResult::with_all_items(tools))
    }
    async fn call_tool(
        &self,
        call: CallToolRequestParams,
        context: McpRequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let brand = self.0.policy.source.installation.brand();
        let hook = catalog::is_session_hook(brand, &call.name);
        let read_only = crate::agent_catalog::find(brand, Surface::Role, &call.name)
            .is_some_and(|entry| entry.read_only);
        let incoming = context.ct.clone();
        let tool = call.name.to_string();
        let Some(parts) = context.extensions.get::<Parts>() else {
            return Ok(crate::mcp_output::toon(
                failed("role_credential_required"),
                self.0.task.content.max_output_bytes,
            )?
            .into());
        };
        let mut result = match Credential::read(&parts.headers, &self.0.task) {
            Ok(credential) => {
                self.dispatch(call, &parts.headers, credential, context.ct.clone())
                    .await
            }
            Err(code) => failed(code),
        };
        // A confirmed write is not undone by a cancellation observed after it.
        if (read_only || hook)
            && result.is_error != Some(true)
            && (incoming.is_cancelled() || self.0.stop.is_cancelled())
        {
            result = failed(if incoming.is_cancelled() {
                "cancelled"
            } else {
                "stopped"
            });
        }
        crate::usage::record(
            crate::usage::Category::Mcp,
            if hook { "hook" } else { "tool_call" },
            &tool,
            crate::usage::Outcome::of(result.is_error != Some(true)),
            None,
            None,
        );
        if hook {
            // Session hooks deliver the exact instruction text expected by the agent adapter.
            return Ok(result.into());
        }
        Ok(crate::mcp_output::toon(result, self.0.task.content.max_output_bytes)?.into())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
