//! Source MCP transport over the existing authenticated AST composer.
use axum::{Router, http::request::Parts};
use graphit_ast::imported_source::{
    ImportedSourceError, ImportedSourceInput, inspect_imported_source,
};
use graphit_ast::source_handler::SourceHandlerError;
use graphit_auth::ProjectSelection;
use graphit_core::{
    artifact_store::{PublicationScope, RetainedBytesLimits, SnapshotPolicy, SourceReadLimits},
    file_lock::Cancellation,
    project_identity::ProjectId,
    project_paths::{InstallationPaths, ProjectPaths},
    tcp_listener::BoundListener,
    version_context::VersionContext,
};
use graphit_daemon::auth_startup::DaemonAuth;
use graphit_hub::{
    ArtifactId, ConcreteVersion, NativeBinding, native::ContentLimits, policy::RequestContext,
    registry::HubRegistry,
};
use hyper::service::{Service as HyperService, service_fn};
use hyper_util::{
    rt::{TokioExecutor, TokioIo},
    server::conn::auto::Builder as ConnectionBuilder,
    service::TowerToHyperService,
};
use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ErrorCode,
        ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
    },
    service::RequestContext as McpRequestContext,
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
    },
};
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
#[cfg(test)]
use std::sync::Mutex;
use std::{
    io,
    path::Path,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};
use tokio::{runtime::Handle, sync::oneshot, task::JoinSet};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

const TOOL: &str = "graphit_ast_source";
mod agent_calls;
mod broker_calls;
mod entity;
mod local_ui;
pub(crate) mod now;
pub use now::BrokerRequest;
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
pub(crate) mod file_installation;
mod file_publication;
pub(crate) mod hub_catalog;
mod hub_unpublish;
mod knowledge_export;
mod knowledge_live;
mod knowledge_log;
mod knowledge_search;
mod knowledge_source;
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
mod local_file_install;
pub(crate) mod mcp_oauth;
mod memory_index;
mod module_skill;
mod native_installation;
mod native_publication;
mod probes;
pub(crate) mod project_hook;
mod projects;
mod record_tools;
mod remote_hub_catalog;
pub(crate) mod remote_native;
mod semantic;
mod surface;
mod sync;
mod unified_search;
pub(crate) mod web_authored_resources;
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
pub(crate) mod web_file_mutations;
pub(crate) mod web_file_publication;
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
pub(crate) mod web_file_reads;
pub(crate) mod web_hub_catalog;
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
mod web_hub_contexts;
pub(crate) mod web_hub_unpublish;
pub(crate) mod web_hub_upload;

async fn serve_http_connection<T>(io: T, router: Router, stop: CancellationToken)
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let acknowledgement = Arc::new(OnceLock::new());
    let observed = Arc::clone(&acknowledgement);
    let service = TowerToHyperService::new(router);
    let service = service_fn(move |request| {
        let response = service.call(request);
        let observed = Arc::clone(&observed);
        async move {
            response.await.inspect(|response| {
                if let Some(ack) = response
                    .extensions()
                    .get::<crate::daemon_control::StopAcknowledgement>()
                {
                    let _ = observed.set(ack.deadline);
                }
            })
        }
    });
    let builder = ConnectionBuilder::new(TokioExecutor::new()).http1_only();
    let connection = builder.serve_connection_with_upgrades(TokioIo::new(io), service);
    tokio::pin!(connection);
    tokio::select! {
        biased;
        _ = &mut connection => return,
        () = stop.cancelled() => {},
    }
    if let Some(deadline) = acknowledgement.get().copied() {
        connection.as_mut().graceful_shutdown();
        tokio::select! {
            biased;
            _ = &mut connection => {},
            () = tokio::time::sleep_until(deadline.into()) => {},
        }
    }
}

#[cfg(test)]
mod transport_tests;

/// Existing producer limits and a finite operation deadline selected by the service owner.
#[derive(Clone)]
pub struct SourcePolicy {
    pub graph_query: graphit_ast::icebug_query::QueryOptions,
    pub installation: InstallationPaths,
    pub native_install: crate::native_install_http::NativeInstallPolicy,
    pub content: ContentLimits,
    pub timeout: Duration,
    pub file: SnapshotPolicy,
    pub read: SourceReadLimits,
    pub path: RetainedBytesLimits,
    pub binding: NativeBinding,
    pub registry: HubRegistry,
}

type Projects = Vec<(ProjectPaths, ProjectId, VersionContext)>;

#[cfg(test)]
type NativeGate = (
    std::sync::mpsc::Sender<Cancellation>,
    std::sync::mpsc::Receiver<()>,
);

pub(crate) type LocalModelControlSlot =
    Arc<std::sync::RwLock<Option<crate::foreground_project_control::ProjectControl>>>;

pub(crate) type SemanticModelSlot =
    Arc<std::sync::RwLock<Option<Arc<crate::foreground_memory_jobs::MemoryJobResources>>>>;

pub(crate) type HumanActivitySlot = Arc<
    std::sync::RwLock<
        Option<(
            graphit_daemon::supervisor::ProjectContext,
            tokio::sync::watch::Sender<std::time::Instant>,
        )>,
    >,
>;

struct State {
    indices: Arc<crate::index_control::IndexControl>,
    module_skill: String,
    live_sessions: Arc<crate::knowledge_live::LiveSessionService>,
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    native_http: reqwest::Client,
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    native_allow_loopback_http: bool,
    live_projects: Arc<crate::live_project_selections::LiveProjectSelections>,
    semantic: SemanticModelSlot,
    local_models: LocalModelControlSlot,
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    native_verifiers: Option<Arc<graphit_daemon::broker_verifiers::BrokerVerifierCache>>,
    now: Option<now::NowService>,
    hook: Option<Arc<project_hook::HookPolicy>>,
    human_activity: Option<HumanActivitySlot>,
    user_activity: Option<tokio::sync::watch::Sender<Option<std::time::Instant>>>,
    /// The default agent that Live search, Dream and agent hooks run.
    agent: Option<Arc<crate::agent_service::AgentAvailability>>,
    /// The current Broker's web MCP resource.
    web: mcp_oauth::WebAccessSlot,
    /// Problems reported in Status while the daemon keeps serving.
    problems: std::sync::Mutex<Vec<String>>,
    graph: crate::graph_server::GraphServer,
    admin: crate::admin_auth::AdminAuth,
    install: crate::native_install_http::NativeInstallHttp,
    roles: crate::managed_roles::http::ManagedRolesHttp,
    role_tools: Option<crate::role_tool_server::RoleToolServer>,
    tasks: Option<crate::task_server::TaskServer>,
    auth: Arc<DaemonAuth>,
    policy: SourcePolicy,
    stop: CancellationToken,
    jobs: tokio::sync::Mutex<NativeSourceJobs>,
    #[cfg(test)]
    gate: Mutex<Option<NativeGate>>,
}

// Completed worker failures belong to the service, independent of later requests.
#[derive(Default)]
struct NativeSourceJobs {
    tasks: JoinSet<()>,
    failure: Option<tokio::task::JoinError>,
}
impl NativeSourceJobs {
    fn reap(&mut self) {
        while let Some(completion) = self.tasks.try_join_next() {
            if let Err(error) = completion {
                self.failure.get_or_insert(error);
            }
        }
    }
}

impl State {
    /// The native caller: `local` presents the active Local profile's MCP key, otherwise the
    /// runtime key.
    fn authenticate(
        &self,
        credential: &str,
        local: bool,
    ) -> Result<graphit_auth::Principal, graphit_auth::AuthError> {
        let issuer = self.auth.issuer();
        if local {
            issuer.authenticate_local(credential)
        } else {
            issuer.authenticate_runtime(credential)
        }
    }
    /// The runtime owner after verifying the active Broker profile's Native login.
    /// `InvalidData`: no usable active Broker profile; `NotConnected`: no verifier cache;
    /// `PermissionDenied`: the Native login was not accepted.
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    async fn native_principal(
        &self,
        caller: &graphit_auth::Principal,
        request: &RequestContext<'_>,
    ) -> io::Result<graphit_auth::Principal> {
        let issuer = self.auth.issuer();
        let snapshot = issuer
            .store()
            .load()
            .map_err(|cause| io::Error::new(io::ErrorKind::InvalidData, cause))?;
        let (provider, _) = snapshot
            .document()
            .active()
            .map_err(|cause| io::Error::new(io::ErrorKind::InvalidData, cause))?;
        let graphit_auth::profile::ProviderKind::Broker(binding) = &provider.config().kind else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        let verifier = self
            .native_verifiers
            .as_ref()
            .ok_or(io::ErrorKind::NotConnected)?
            .get_native(binding, provider.revision())
            .map_err(io::Error::other)?;
        issuer
            .authenticate_native(caller, &verifier, request)
            .await
            .map_err(|cause| io::Error::new(io::ErrorKind::PermissionDenied, cause))
    }
    fn semantic_model(
        &self,
    ) -> io::Result<Option<Arc<crate::foreground_memory_jobs::MemoryJobResources>>> {
        self.semantic
            .read()
            .map(|model| model.clone())
            .map_err(|_| io::Error::other("semantic model state poisoned"))
    }
}

/// Which MCP mount a handler clone serves.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mount {
    /// `/mcp`: the agent catalogue, TOON output.
    Agent,
    /// Hidden `/admin/mcp`: CLI-only operations, JSON output.
    Admin,
}

/// Cloneable SDK handler; authentication is performed for each incoming call.
#[derive(Clone)]
pub struct SourceServer(Arc<State>, Mount);

impl SourceServer {
    pub(crate) fn daemon_status(&self) -> crate::daemon_control::Reply {
        let mut reply = crate::daemon_control::Reply::status(&self.0.stop);
        reply.problems = self
            .0
            .problems
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        reply.local_models = self.0.indices.local_models.report().map(Box::new);
        reply
    }

    /// Record a problem the daemon serves through; Status reports it.
    pub(crate) fn report_problem(&self, problem: String) {
        eprintln!("Graphit: {problem}");
        let mut problems = self.0.problems.lock().unwrap_or_else(|e| e.into_inner());
        if !problems.contains(&problem) {
            problems.push(problem);
        }
    }

    pub(crate) fn graph_server(&self) -> crate::graph_server::GraphServer {
        self.0.graph.clone()
    }

    /// The installation's issuer, to authenticate callers of composed browser routes.
    pub(crate) fn issuer(&self) -> &graphit_auth::RoleIssuer {
        self.0.auth.issuer()
    }

    pub(crate) async fn ast_search(
        &self,
        selection: &(
            graphit_core::project_paths::ProjectPaths,
            graphit_core::project_identity::ProjectId,
            graphit_core::version_context::VersionContext,
        ),
        input: serde_json::Value,
        read: &graphit_auth::Principal,
        request: &RequestContext<'_>,
    ) -> io::Result<serde_json::Value> {
        semantic::execute(&self.0, selection, input, read, request).await
    }

    pub(crate) fn policy(&self) -> &SourcePolicy {
        &self.0.policy
    }

    pub(crate) fn live_projects(
        &self,
    ) -> Arc<crate::live_project_selections::LiveProjectSelections> {
        Arc::clone(&self.0.live_projects)
    }
    pub(crate) fn ast_search_context(
        &self,
    ) -> io::Result<crate::graph_server::search::Context<'_>> {
        Ok(crate::graph_server::search::Context {
            policy: &self.0.policy,
            auth: &self.0.auth,
            config: self.0.graph.project_config()?,
            local_models: &self.0.local_models,
            verifiers: self.0.native_verifiers.as_deref(),
            models: &self.0.semantic,
        })
    }

    pub(crate) fn attach_local_model_control(
        &mut self,
        control: crate::foreground_project_control::ProjectControl,
    ) -> io::Result<()> {
        let mut slot = self
            .0
            .local_models
            .write()
            .map_err(|_| io::Error::other("local model control state poisoned"))?;
        if slot.is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        *slot = Some(control);
        Ok(())
    }

    pub(crate) fn semantic_slot(&self) -> SemanticModelSlot {
        Arc::clone(&self.0.semantic)
    }

    pub(crate) fn semantic_model(
        &self,
    ) -> io::Result<Option<Arc<crate::foreground_memory_jobs::MemoryJobResources>>> {
        self.0.semantic_model()
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn shares_semantic_model(
        &self,
        model: &Arc<crate::foreground_memory_jobs::MemoryJobResources>,
    ) -> bool {
        self.semantic_model()
            .ok()
            .flatten()
            .is_some_and(|shared| Arc::ptr_eq(&shared, model))
    }

    pub(crate) fn project_modules(
        &self,
        original: &RequestContext<'_>,
    ) -> io::Result<Arc<[graphit_core::module_settings::ModuleSettings]>> {
        let hook = self.0.hook.as_ref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotConnected,
                "project configuration not captured",
            )
        })?;
        let snapshot = self.0.live_projects.snapshot()?;
        snapshot
            .projects
            .iter()
            .map(|(paths, _, _)| {
                hook.selected_modules(&self.0.policy.installation, paths, original.snapshot())
            })
            .collect::<io::Result<Vec<_>>>()
            .map(Arc::from)
    }

    pub(crate) fn attach_semantic_model(
        &mut self,
        model: Option<Arc<crate::foreground_memory_jobs::MemoryJobResources>>,
    ) -> io::Result<()> {
        if model
            .as_ref()
            .is_some_and(|model| !Arc::ptr_eq(&self.0.auth, &model.auth))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if let Some(tasks) = &self.0.tasks {
            tasks.attach_memory_model(model.clone())?;
        }
        *self
            .0
            .semantic
            .write()
            .map_err(|_| io::Error::other("semantic model state poisoned"))? = model;
        Ok(())
    }

    /// Empty PROJECT membership is valid; configure consumers before sharing the handler.
    pub fn new(
        auth: Arc<DaemonAuth>,
        projects: Arc<Projects>,
        current: usize,
        policy: SourcePolicy,
        stop: CancellationToken,
    ) -> io::Result<Self> {
        if (!projects.is_empty() && projects.get(current).is_none())
            || policy.timeout.is_zero()
            || Instant::now().checked_add(policy.timeout).is_none()
            || projects
                .iter()
                .any(|(paths, _, version)| version.scope() != paths.root())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid Source service input",
            ));
        }
        // Validate the existing policy before serving; this context is not retained.
        let cancel = Cancellation::default();
        RequestContext::new(policy.content, &cancel, Instant::now() + policy.timeout).map_err(
            |_| io::Error::new(io::ErrorKind::InvalidInput, "invalid Source content policy"),
        )?;
        let live_projects = Arc::new(crate::live_project_selections::LiveProjectSelections::new(
            Arc::clone(&projects),
            current,
        ));
        let mut graph =
            crate::graph_server::GraphServer::new(auth.clone(), policy.clone(), stop.clone())?;
        graph.attach_projects(
            graphit_core::config::ConfigSnapshot::new(policy.installation.brand(), [])?,
            Arc::clone(&live_projects),
        )?;
        let admin = crate::admin_auth::AdminAuth::new(
            auth.clone(),
            policy.content,
            policy.timeout,
            stop.clone(),
        );
        let graphit_core::artifact_store::StoreOwner::Installation { installation_id } =
            auth.installation().owner()
        else {
            return Err(io::Error::other("Source Native installation owner invalid"));
        };
        let native_registry = HubRegistry::global(
            &policy.installation,
            installation_id,
            policy.native_install.hub.hub(),
        )?;
        let install = crate::native_install_http::NativeInstallHttp::new(
            Arc::clone(&auth),
            policy.installation.clone(),
            native_registry,
            policy.native_install.clone(),
            stop.clone(),
        )?;
        let roles = crate::managed_roles::http::ManagedRolesHttp::new(
            Arc::clone(&auth),
            Arc::clone(&projects),
            current,
            policy.clone(),
            stop.clone(),
        );
        Ok(Self(
            Arc::new(State {
                indices: Arc::new(crate::index_control::IndexControl::default()),
                module_skill: policy
                    .installation
                    .brand()
                    .mcp_tool_name(&["module", "skill"])?,
                live_sessions: Arc::new(crate::knowledge_live::LiveSessionService::new(
                    crate::knowledge_live::HistoryLimits::capture(policy.content)?,
                )),
                #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
                native_http: graph.native_http(),
                #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
                native_allow_loopback_http: false,
                live_projects,
                semantic: Arc::new(std::sync::RwLock::new(None)),
                local_models: Arc::new(std::sync::RwLock::new(None)),
                #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
                native_verifiers: None,
                now: None,
                hook: None,
                human_activity: None,
                user_activity: None,
                agent: None,
                web: mcp_oauth::WebAccessSlot::new(policy.content, policy.timeout),
                problems: Default::default(),
                graph,
                admin,
                install,
                roles,
                role_tools: None,
                tasks: None,
                auth,
                policy,
                stop,
                jobs: tokio::sync::Mutex::new(NativeSourceJobs::default()),
                #[cfg(test)]
                gate: Mutex::new(None),
            }),
            Mount::Agent,
        ))
    }

    /// Share the daemon's existing discovery/JWKS owner; this grants no access.
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    pub fn attach_native_verifiers(
        &mut self,
        verifiers: Arc<graphit_daemon::broker_verifiers::BrokerVerifierCache>,
    ) -> io::Result<()> {
        let state = Arc::get_mut(&mut self.0)
            .ok_or_else(|| io::Error::other("Native verifiers must be captured before serving"))?;
        if state.native_verifiers.is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        state
            .graph
            .attach_native_verifiers(Arc::clone(&verifiers))?;
        state.native_verifiers = Some(verifiers);
        Ok(())
    }

    /// Share the Foreground-owned activity slot before cloning or serving Source.
    pub(crate) fn attach_human_activity(&mut self, activity: HumanActivitySlot) -> io::Result<()> {
        let state = Arc::get_mut(&mut self.0)
            .ok_or_else(|| io::Error::other("Human activity must be captured before serving"))?;
        if state.human_activity.is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        state.human_activity = Some(activity);
        Ok(())
    }

    /// Receives accepted human observations only; it carries no USER authority.
    pub(crate) fn attach_user_activity(
        &mut self,
        activity: tokio::sync::watch::Sender<Option<std::time::Instant>>,
    ) -> io::Result<()> {
        let state = Arc::get_mut(&mut self.0)
            .ok_or_else(|| io::Error::other("USER activity must be captured before serving"))?;
        if state.user_activity.is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        state.user_activity = Some(activity);
        Ok(())
    }

    /// Capture native Task policy before sharing the Source handler.
    pub fn attach_tasks(&mut self, policy: crate::task_server::TaskPolicy) -> io::Result<()> {
        let state = Arc::get_mut(&mut self.0)
            .ok_or_else(|| io::Error::other("Task must be captured before serving"))?;
        if state.tasks.is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let snapshot = state.live_projects.snapshot()?;
        let current = snapshot.current.unwrap_or(0);
        let tasks = crate::task_server::TaskServer::new(
            Arc::clone(&state.auth),
            Arc::clone(&snapshot.projects),
            current,
            policy,
            state.stop.child_token(),
        )?
        .with_live_projects(Arc::clone(&state.live_projects))?;
        let tasks = tasks
            .with_index_control(Arc::clone(&state.indices))?
            .with_native_storage(
                state.native_http.clone(),
                state.native_allow_loopback_http,
                state.native_verifiers.clone(),
            )?
            .with_live_sessions(Arc::clone(&state.live_sessions))?;
        tasks.attach_local_model_control(Arc::clone(&state.local_models))?;
        if let Some(hook) = &state.hook {
            tasks.attach_project_configuration((
                state.policy.installation.clone(),
                Arc::clone(hook),
            ))?;
        }
        state.tasks = Some(tasks);
        if let Some(tasks) = &state.tasks {
            tasks.attach_agent(state.agent.clone())?;
        }
        Ok(())
    }

    pub(crate) fn task_server(&self) -> io::Result<crate::task_server::TaskServer> {
        self.0
            .tasks
            .clone()
            .ok_or_else(|| io::ErrorKind::NotConnected.into())
    }

    pub(crate) fn now_service(&self) -> Option<now::NowService> {
        self.0.now.clone()
    }

    /// Capture Now policies before serving.
    pub fn attach_now(&mut self, config: &graphit_core::config::ConfigSnapshot) -> io::Result<()> {
        let state = Arc::get_mut(&mut self.0)
            .ok_or_else(|| io::Error::other("Now must be captured before serving"))?;
        let snapshot = state.live_projects.snapshot()?;
        let service = now::NowService::new(
            Arc::clone(&state.auth),
            Arc::clone(&snapshot.projects),
            state.policy.clone(),
            config,
            state.stop.child_token(),
        )?
        .with_live_projects(Arc::clone(&state.live_projects))?;
        state.now = Some(service);
        Ok(())
    }

    /// Attach the run-owned Role tools using the daemon's actual configuration.
    pub(crate) fn attach_role_tools(
        &mut self,
        config: graphit_core::config::ConfigSnapshot,
    ) -> io::Result<()> {
        self.attach_project_hook(&config)?;
        let state = Arc::get_mut(&mut self.0)
            .ok_or_else(|| io::Error::other("Role tools must be captured before serving"))?;
        let snapshot = state.live_projects.snapshot()?;
        let current = snapshot.current.unwrap_or(0);
        #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
        {
            state.native_allow_loopback_http = config
                .get::<bool>(&graphit_core::config::ConfigKey::new(
                    "broker.allow_loopback_http",
                )?)?
                .unwrap_or(false);
        }
        #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
        state
            .auth
            .issuer()
            .set_record_storage_resolver(Arc::new(
                crate::record_storage::RecordStorageResolver::new(
                    state.native_http.clone(),
                    state.native_verifiers.clone(),
                    state.native_allow_loopback_http,
                    state.policy.timeout,
                    Arc::downgrade(&state.auth),
                    state.policy.content,
                ),
            ))
            .map_err(io::Error::other)?;
        state.roles.attach_hub_transport(
            state.native_http.clone(),
            state.native_allow_loopback_http,
            state.native_verifiers.clone(),
        )?;
        state
            .graph
            .attach_projects(config.clone(), Arc::clone(&state.live_projects))?;
        let role_tools = crate::role_tool_server::RoleToolServer::new(
            Arc::clone(&state.auth),
            Arc::clone(&snapshot.projects),
            current,
            crate::role_tool_server::RoleToolPolicy::capture(state.policy.clone(), config)?,
            state.stop.child_token(),
        )?
        .with_live_projects(Arc::clone(&state.live_projects))?
        .with_graph_server(state.graph.clone())?;
        let role_tools = role_tools
            .with_semantic_slot(Arc::clone(&state.semantic))?
            .with_local_model_control(Arc::clone(&state.local_models))?
            .with_hub_transport(
                state.native_http.clone(),
                state.native_allow_loopback_http,
                state.native_verifiers.clone(),
            )?;
        state.role_tools = Some(role_tools);
        Ok(())
    }

    pub(crate) fn index_control(&self) -> Arc<crate::index_control::IndexControl> {
        Arc::clone(&self.0.indices)
    }

    /// Publish the current owner's Memory wake hints to the attached Role handler.
    pub(crate) fn attach_memory_rescans(
        &self,
        handles: Arc<[graphit_daemon::supervisor::ProjectRescanHandle]>,
    ) -> io::Result<()> {
        self.0.indices.attach(Arc::clone(&handles))?;
        self.0
            .role_tools
            .as_ref()
            .ok_or_else(|| io::Error::other("Memory rescans require attached Role tools"))?
            .attach_memory_rescans(handles)
    }

    pub(crate) fn project_configuration(
        &self,
    ) -> io::Result<(InstallationPaths, Arc<project_hook::HookPolicy>)> {
        Ok((
            self.0.policy.installation.clone(),
            Arc::clone(
                self.0
                    .hook
                    .as_ref()
                    .ok_or_else(|| io::Error::from(io::ErrorKind::NotConnected))?,
            ),
        ))
    }

    fn attach_project_hook(
        &mut self,
        config: &graphit_core::config::ConfigSnapshot,
    ) -> io::Result<()> {
        let state = Arc::get_mut(&mut self.0).ok_or_else(|| {
            io::Error::other("Hook configuration must be captured before serving")
        })?;
        let hook = project_hook::HookPolicy::capture(&state.policy, config)?;
        state.roles.attach_context(
            config.clone(),
            hook.memory_limits(),
            Arc::clone(&state.live_projects),
        )?;
        state.hook = Some(Arc::new(hook));
        if let Some(tasks) = &state.tasks {
            tasks.attach_project_configuration((
                state.policy.installation.clone(),
                Arc::clone(state.hook.as_ref().expect("hook attached")),
            ))?;
        }
        Ok(())
    }

    /// Where the daemon publishes the current Broker's web access (its MCP resource); it can
    /// be replaced while serving.
    pub(crate) fn web_access(&self) -> mcp_oauth::WebAccessSlot {
        self.0.web.clone()
    }

    /// Capture the default agent once before cloning/serving this handler.
    /// Failed readiness retains the installed owner for observed shutdown.
    pub async fn attach_agent(
        &mut self,
        config: &graphit_core::config::ConfigSnapshot,
        environment: Vec<(std::ffi::OsString, std::ffi::OsString)>,
        original: &RequestContext<'_>,
    ) -> io::Result<()> {
        let state = Arc::get_mut(&mut self.0)
            .ok_or_else(|| io::Error::other("Source agent must be captured before serving"))?;
        original.check()?;
        // `ai.cli` may name another executable for the default agent.
        let configured = config.get::<String>(&graphit_core::config::ConfigKey::new("ai.cli")?)?;
        let available = crate::agent_service::AgentAvailability::capture(
            state.policy.binding,
            configured.as_deref(),
            environment,
            // Resolution is installation-scoped. Each admitted operation supplies its own cwd.
            state.policy.installation.root(),
        )?;
        state.agent = Some(Arc::new(available));
        if let Some(tasks) = &state.tasks {
            tasks.attach_agent(state.agent.clone())?;
        }
        Ok(())
    }

    /// Stops admission and joins running native operations, including blocking FILE reads.
    /// Call before removing the DaemonAuth runtime key or dropping its singleton owner.
    pub async fn shutdown(&self) -> io::Result<()> {
        self.0.stop.cancel();
        self.0.live_sessions.request_stop();
        let now = match &self.0.now {
            Some(now) => now.shutdown().await,
            None => Ok(()),
        };
        if let Some(service) = self.0.agent.as_ref().and_then(|agent| agent.service()) {
            service.stop();
        }
        let tasks = match &self.0.tasks {
            Some(tasks) => tasks.shutdown().await,
            None => Ok(()),
        };
        let graph = self.0.graph.shutdown().await;
        let admin = self.0.admin.shutdown().await;
        let install = self.0.install.shutdown().await;
        let roles = self.0.roles.shutdown().await;
        let role_tools = match &self.0.role_tools {
            Some(tools) => tools.shutdown().await,
            None => Ok(()),
        };
        // Keep the owned set in State while joining: cancellation of a shutdown
        // waiter must not drop/abort a still-running native job.
        let mut jobs = self.0.jobs.lock().await;
        while let Some(result) = jobs.tasks.join_next().await {
            if let Err(error) = result {
                jobs.failure.get_or_insert(error);
            }
        }
        let agent = match self.0.agent.as_ref().and_then(|agent| agent.service()) {
            Some(service) => service.shutdown().await,
            None => Ok(()),
        };
        let live = if let Some(deadline) = Instant::now().checked_add(self.0.policy.timeout) {
            if self.0.live_sessions.shutdown(deadline).await {
                Ok(())
            } else {
                Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "Live execution or owned process remains pending",
                ))
            }
        } else {
            Err(io::ErrorKind::InvalidInput.into())
        };
        if let Some(error) = jobs.failure.take() {
            Err(io::Error::other(error))
        } else {
            let result = graph
                .and(admin)
                .and(install)
                .and(roles)
                .and(role_tools)
                .and(tasks);
            result.and(now).and(agent).and(live)
        }
    }

    /// Serves the listener already reserved by Core. No bind probe or credential discovery.
    pub async fn serve(&self, listener: BoundListener) -> io::Result<()> {
        self.serve_composed(listener, None, crate::foreground_ui::router(), None)
            .await
    }

    pub(crate) async fn serve_composed(
        &self,
        listener: BoundListener,
        ui_listener: Option<BoundListener>,
        additional: Router,
        ui_url: Option<String>,
    ) -> io::Result<()> {
        let accepted = |listener: &BoundListener| {
            let ip = listener.address().ip();
            ip.is_loopback() || ip.is_unspecified()
        };
        if !accepted(&listener) || ui_listener.as_ref().is_some_and(|ui| !accepted(ui)) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Source listener requires loopback or an explicit wildcard address",
            ));
        }
        // The browser reaches the UI on its own listener when there is one.
        let local_address = ui_listener
            .as_ref()
            .map_or_else(|| listener.address(), BoundListener::address);
        let local_url = local_address
            .ip()
            .is_loopback()
            .then(|| format!("http://{local_address}{}", crate::foreground_ui::ENTRY));
        let open = |listener: BoundListener| -> io::Result<tokio::net::TcpListener> {
            let listener = listener.into_listener();
            listener.set_nonblocking(true)?;
            tokio::net::TcpListener::from_std(listener)
        };
        let mut listener = open(listener)?;
        let mut ui_listener = ui_listener.map(open).transpose()?;
        // Loopback hosts plus the public UI origin and MCP resource, which reach the
        // listener through a reverse proxy with their own Host header.
        let mut allowed_hosts = StreamableHttpServerConfig::default().allowed_hosts;
        let oauth = self.0.web.current().mcp_oauth;
        allowed_hosts.extend(mcp_oauth::public_hosts(
            ui_url
                .iter()
                .map(String::as_str)
                .chain(oauth.as_ref().map(mcp_oauth::McpOAuth::resource)),
        ));
        let service = |mount| {
            let factory = Self(Arc::clone(&self.0), mount);
            let mut config = StreamableHttpServerConfig::default();
            config.allowed_hosts = allowed_hosts.clone();
            config.cancellation_token = self.0.stop.clone();
            config.max_request_body_bytes = self.0.policy.content.max_input_bytes;
            StreamableHttpService::new(
                move || Ok(factory.clone()),
                Arc::new(LocalSessionManager::default()),
                config,
            )
        };
        let stop = self.0.stop.clone();
        let router = Router::new()
            .nest_service("/mcp", service(Mount::Agent))
            .nest_service("/admin/mcp", service(Mount::Admin))
            .merge(crate::daemon_control::router(
                Arc::clone(&self.0.auth),
                self.0.policy.content,
                self.0.policy.timeout,
                self.0.stop.clone(),
                crate::daemon_control::UiUrls {
                    broker: ui_url.or_else(|| local_url.clone()),
                    local: local_url,
                },
                Some(Arc::clone(&self.0.indices)),
            ))
            .merge(self.0.admin.router())
            .merge(self.0.install.router())
            .merge(self.0.roles.router())
            .merge(self.0.graph.router())
            .merge(additional);
        let router = match &self.0.tasks {
            Some(tasks) => router.merge(tasks.native_router()),
            None => router,
        };
        let router = match &self.0.role_tools {
            Some(tools) => router.nest("/roles", tools.router()),
            None => router,
        };
        let router = match &self.0.now {
            Some(now) => router.merge(now.router()),
            None => router,
        };
        let router = router
            .layer(axum::middleware::from_fn_with_state(
                local_ui::LocalUi::new(self.clone(), local_address),
                local_ui::dispatch,
            ))
            .layer(axum::middleware::from_fn_with_state(
                self.0.web.clone(),
                mcp_oauth::guard,
            ))
            // After the layers: probes answer any Host without the UI or OAuth guards.
            .merge(probes::router(self.clone()));
        // With a UI listener, each listener serves only its own surface.
        let (router, ui_router) = if ui_listener.is_some() {
            (
                surface::restrict(router.clone(), surface::Surface::Machine),
                surface::restrict(router, surface::Surface::Browser),
            )
        } else {
            (router.clone(), router)
        };
        let mut connections = JoinSet::new();
        let mut result = Ok(());
        loop {
            tokio::select! {
                biased;
                () = stop.cancelled() => break,
                joined = connections.join_next(), if !connections.is_empty() => {
                    if let Some(Err(error)) = joined {
                        result = Err(io::Error::other(error));
                        break;
                    }
                }
                (stream, _) = axum::serve::Listener::accept(&mut listener) => {
                    connections.spawn(serve_http_connection(stream, router.clone(), stop.clone()));
                }
                (stream, _) = async {
                    axum::serve::Listener::accept(ui_listener.as_mut().expect("UI listener")).await
                }, if ui_listener.is_some() => {
                    connections.spawn(serve_http_connection(stream, ui_router.clone(), stop.clone()));
                }
            }
        }
        drop(listener);
        drop(ui_listener);
        stop.cancel();
        // HTTP cancellation stops ingress; accepted native jobs retain their owners until joined.
        let joined = self.shutdown().await;
        while let Some(connection) = connections.join_next().await {
            if let Err(error) = connection {
                result = result.and(Err(io::Error::other(error)));
            }
        }
        result.and(joined)
    }

    async fn inspect(
        &self,
        input: Arguments,
        credential: Zeroizing<String>,
        local: bool,
        transport_cancel: CancellationToken,
    ) -> CallToolResult {
        let snapshot = match self.0.live_projects.snapshot() {
            Ok(snapshot) => snapshot,
            Err(_) => return failure("Source PROJECT selection unavailable"),
        };
        let projects = Arc::clone(&snapshot.projects);
        let current = snapshot.current.unwrap_or(0);
        if projects.is_empty() && input.context.is_none() {
            return failure("Source PROJECT selection unavailable");
        }
        let selected = match input.select(&projects, current, &self.0.policy.registry) {
            Ok(selected) => selected,
            Err(message) => return failure(message),
        };
        if let Selected::Local(index)
        | Selected::Imported {
            fallback: Some(index),
            ..
        } = &selected
        {
            let (paths, id, version) = &projects[*index];
            if !matches!(
                self.0.live_projects.is_active(paths, *id, version),
                Ok(true)
            ) {
                return failure("Source PROJECT selection unavailable");
            }
        }
        let cancel = Cancellation::default();
        let guard = CancelOnDrop(cancel.clone());
        let original_cancel = cancel.clone();
        let state = Arc::clone(&self.0);
        let handle = Handle::current();
        let deadline = Instant::now() + state.policy.timeout;
        let (send, receive) = oneshot::channel();
        {
            let mut jobs = tokio::select! {
                jobs = state.jobs.lock() => jobs,
                () = transport_cancel.cancelled() => return failure("Source request cancelled"),
                () = state.stop.cancelled() => return failure("Source service stopped"),
                () = tokio::time::sleep_until(deadline.into()) => return failure("Source request deadline expired"),
            };
            jobs.reap();
            if state.stop.is_cancelled() {
                return failure("Source service stopped");
            }
            let owner = Arc::clone(&state);
            jobs.tasks.spawn_blocking(move || {
                #[cfg(test)]
                {
                    let gate = owner.gate.lock().expect("fixture gate").take();
                    if let Some((started, release)) = gate {
                        started
                            .send(original_cancel.clone())
                            .expect("fixture started");
                        release.recv().expect("fixture release");
                    }
                }
                let result = handle.block_on(async {
                    let request =
                        RequestContext::new(owner.policy.content, &original_cancel, deadline)
                            .map_err(|_| ReadFailure::Context)?;
                    read(
                        &owner,
                        &projects,
                        selected,
                        input,
                        &credential,
                        local,
                        &request,
                    )
                    .await
                });
                let _ = send.send(result);
            });
        }
        let result = tokio::select! {
            result = receive => match result {
                Ok(Ok(_)) if transport_cancel.is_cancelled() || cancel.is_cancelled() => failure("Source request cancelled"),
                Ok(Ok(_)) if state.stop.is_cancelled() => failure("Source service stopped"),
                Ok(Ok(_)) if Instant::now() >= deadline => failure("Source request deadline expired"),
                Ok(Ok(source)) => CallToolResult::success(vec![ContentBlock::text(source)]),
                Ok(Err(error)) => failure(error.category()),
                Err(_) => failure("Source native operation failed"),
            },
            () = transport_cancel.cancelled() => failure("Source request cancelled"),
            () = state.stop.cancelled() => failure("Source service stopped"),
            () = tokio::time::sleep_until(deadline.into()) => failure("Source request deadline expired"),
        };
        drop(guard);
        if let Ok(mut jobs) = state.jobs.try_lock() {
            jobs.reap();
        }
        result
    }
}

struct CancelOnDrop(Cancellation);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

#[derive(Debug)]
enum ReadFailure {
    Context,
    OutputLimit,
    Capture(io::Error),
    Project(crate::project_graph::ReadError),
    Imported(ImportedSourceError),
    Remote(Box<crate::remote_native_mount::ErrorKind>),
    Entity(graphit_ast::imported_graph::EntitySourceError),
}
impl ReadFailure {
    fn category(&self) -> &'static str {
        match self {
            Self::Remote(error) => match error.as_ref() {
                crate::remote_native_mount::ErrorKind::Auth(_) => {
                    "Source authentication or imported permission denied"
                }
                crate::remote_native_mount::ErrorKind::Service(_)
                | crate::remote_native_mount::ErrorKind::Credentials(_) => {
                    "Source remote service or credentials unavailable"
                }
                _ => "Source remote acquisition or selection failed",
            },
            Self::Project(crate::project_graph::ReadError::Authentication(_)) => {
                "Source authentication or PROJECT permission denied"
            }
            Self::Project(crate::project_graph::ReadError::Source(error)) => source_category(error),
            Self::Project(_) => "Source PROJECT graph or bound text unavailable or invalid",
            Self::Entity(error) => match error {
                graphit_ast::imported_graph::EntitySourceError::Imported(error)
                    if matches!(
                        error.as_ref(),
                        graphit_ast::imported_graph::ImportedGraphError::Authentication(_)
                    ) =>
                {
                    "Source authentication or permission denied"
                }
                graphit_ast::imported_graph::EntitySourceError::Ambiguous => {
                    "Source entity selection is ambiguous"
                }
                graphit_ast::imported_graph::EntitySourceError::UnknownType => {
                    "Source entity type unavailable"
                }
                graphit_ast::imported_graph::EntitySourceError::Unavailable => {
                    "Source entity or bound text unavailable"
                }
                graphit_ast::imported_graph::EntitySourceError::InvalidRequest => {
                    "Source entity request invalid"
                }
                graphit_ast::imported_graph::EntitySourceError::InvalidExtent => {
                    "Source entity extent invalid"
                }
                _ => "Source entity acquisition or selection failed",
            },
            Self::Imported(ImportedSourceError::Authentication(_)) => {
                "Source authentication or permission denied"
            }
            Self::Imported(ImportedSourceError::InstallationNotFound) => {
                "Source imported installation/version unavailable"
            }
            Self::Imported(ImportedSourceError::SourceUnavailable) => {
                "Source imported text unavailable without explicit project fallback"
            }
            Self::Imported(
                ImportedSourceError::InvalidInstallation | ImportedSourceError::InvalidOrigin,
            ) => "Source imported origin invalid",
            Self::Imported(
                ImportedSourceError::InvalidFallback | ImportedSourceError::InvalidPath,
            ) => "Source imported project or path invalid",
            Self::Imported(ImportedSourceError::Storage(_)) => {
                "Source imported storage unavailable or invalid"
            }
            Self::Imported(ImportedSourceError::Indexed(_)) => {
                "Source imported indexed content invalid"
            }
            Self::Imported(ImportedSourceError::Inspection(_)) => {
                "Source imported inspection failed"
            }
            Self::Imported(ImportedSourceError::Operation(_)) => "Source imported operation failed",
            Self::Context => "Source request cancelled or deadline expired",
            Self::OutputLimit => "Source response exceeds configured output limit",
            Self::Capture(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                "Source project access denied"
            }
            Self::Capture(_) => "Source project capture failed",
        }
    }
}

fn source_category(error: &SourceHandlerError) -> &'static str {
    match error {
        SourceHandlerError::Authentication(_) => "Source authentication or permission denied",
        SourceHandlerError::Index(_) => "Source index unavailable or invalid",
        SourceHandlerError::Indexed(_) => "Source indexed content invalid",
        SourceHandlerError::Inspection(_) => "Source inspection failed",
        SourceHandlerError::Operation(_) => "Source operation failed",
        SourceHandlerError::MissingProject | SourceHandlerError::InvalidPath => {
            "Source project or path invalid"
        }
    }
}

async fn read(
    state: &State,
    projects: &Projects,
    selected: Selected,
    input: Arguments,
    credential: &str,
    local: bool,
    request: &RequestContext<'_>,
) -> Result<String, ReadFailure> {
    request
        .snapshot()
        .check()
        .map_err(|_| ReadFailure::Context)?;
    let project_index = match &selected {
        Selected::Local(_) => None,
        Selected::Imported { fallback, .. } if !input.source.has_entity() => *fallback,
        Selected::Imported { .. } => None,
    };
    let captured = if let Some(index) = project_index {
        let (paths, id, _) = &projects[index];
        let project = PublicationScope::project(paths, *id).map_err(ReadFailure::Capture)?;

        Some(project)
    } else {
        None
    };
    let project = captured.as_ref().map(|scope| ProjectSelection {
        scope,
        version: &projects[project_index.expect("captured selected project")].2,
    });
    let selection = input.source.selection();
    let result = match &selected {
        Selected::Local(index) => {
            let (paths, id, version) = &projects[*index];
            state
                .graph
                .inspect_source_native(
                    (paths, *id, version),
                    &input.source,
                    credential,
                    local,
                    request,
                )
                .await
                .map_err(ReadFailure::Project)?
        }
        Selected::Imported { id, version, .. } => {
            if let Some(result) = remote_native::inspect_with_auth(
                state,
                id,
                version,
                &input.source,
                project,
                request,
                credential,
                local,
            )
            .await
            .map_err(|error| ReadFailure::Remote(Box::new(error)))?
            {
                if result.selection.source.len() > state.policy.content.max_output_bytes {
                    return Err(ReadFailure::OutputLimit);
                }
                return Ok(result.selection.source);
            }
            if input.source.has_entity() {
                let result =
                    entity::inspect(state, id, version, &input, request, credential, local)
                        .await
                        .map_err(ReadFailure::Entity)?;
                if result.selection.source.len() > state.policy.content.max_output_bytes {
                    return Err(ReadFailure::OutputLimit);
                }
                return Ok(result.selection.source);
            }
            let input = ImportedSourceInput {
                registry: &state.policy.registry,
                id,
                version,
                fallback: project,
                requested_relative: Path::new(&input.source.path),
                selection: &selection,
                file_policy: &state.policy.file,
                read_limits: state.policy.read,
                path_limits: state.policy.path,
                request,
            };
            let caller = if local {
                state.auth.issuer().authenticate_local(credential)
            } else {
                state.auth.issuer().authenticate_runtime(credential)
            }
            .map_err(|error| ReadFailure::Imported(ImportedSourceError::Authentication(error)))?;
            inspect_imported_source(&caller, input, None)
                .await
                .map_err(ReadFailure::Imported)?
        }
    };
    if result.selection.source.len() > state.policy.content.max_output_bytes {
        return Err(ReadFailure::OutputLimit);
    }
    Ok(result.selection.source)
}

/// `caller` in one PROJECT selection, holding `need` there.
fn project_principal(
    caller: &graphit_auth::Principal,
    scope: &PublicationScope,
    version: &VersionContext,
    need: graphit_auth::Permission,
) -> Result<graphit_auth::Principal, graphit_auth::AuthError> {
    let principal = caller.with_project(ProjectSelection { scope, version })?;
    graphit_auth::authorize(&principal, need)?;
    Ok(principal)
}

fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

type Arguments = crate::ast_source::SourceArguments;

enum Selected {
    Local(usize),
    Imported {
        id: ArtifactId,
        version: ConcreteVersion,
        fallback: Option<usize>,
    },
}
impl Arguments {
    fn select(
        &self,
        projects: &Projects,
        current: usize,
        registry: &HubRegistry,
    ) -> Result<Selected, &'static str> {
        self.source.validate()?;
        if self
            .project_dir
            .as_ref()
            .is_some_and(|s| s.is_empty() || s.contains('\0'))
            || self
                .project_version
                .as_ref()
                .is_some_and(|s| s.is_empty() || s.contains('\0'))
        {
            return Err("Source project selection invalid");
        }
        if let Some(context) = &self.context {
            let (id, version) = context
                .rsplit_once('@')
                .filter(|(id, version)| !id.is_empty() && !version.is_empty())
                .ok_or("Source imported context must be id@version")?;
            let limits = registry.limits().projection();
            let id =
                ArtifactId::new(id, limits).map_err(|_| "Source imported context ID invalid")?;
            let version = ConcreteVersion::new(version, limits)
                .map_err(|_| "Source imported context version invalid")?;
            let fallback = if let Some(root) = self.project_dir.as_deref() {
                Some(select_project(
                    projects,
                    Path::new(root),
                    self.project_version.as_deref(),
                )?)
            } else if self.project_version.is_some() {
                return Err("Source imported fallback requires explicit project_dir");
            } else {
                None
            };
            return Ok(Selected::Imported {
                id,
                version,
                fallback,
            });
        }
        if self.project_dir.is_none() && self.project_version.is_none() {
            return Ok(Selected::Local(current));
        }
        let root = self
            .project_dir
            .as_deref()
            .map(Path::new)
            .unwrap_or(projects[current].0.root());
        if self.project_version.is_none() && root == projects[current].0.root() {
            return Ok(Selected::Local(current));
        }
        self.select_project(projects, root).map(Selected::Local)
    }
    fn select_project(&self, projects: &Projects, root: &Path) -> Result<usize, &'static str> {
        select_read_project(projects, root, self.project_version.as_deref())
    }
}

fn select_project(
    projects: &Projects,
    root: &Path,
    requested_version: Option<&str>,
) -> Result<usize, &'static str> {
    let mut matches = projects
        .iter()
        .enumerate()
        .filter(|(_, (paths, _, version))| {
            paths.root() == root && requested_version.is_none_or(|v| version.version() == v)
        });
    let (index, _) = matches.next().ok_or("Source project/version unavailable")?;
    if matches.next().is_some() {
        return Err("Source project/version selection ambiguous");
    }
    Ok(index)
}

fn select_project_or_only(
    snapshot: &crate::live_project_selections::LiveProjectSnapshot,
    root: Option<&Path>,
    version: Option<&str>,
) -> Result<usize, &'static str> {
    match root {
        Some(root) if root.is_absolute() => select_project(&snapshot.projects, root, version),
        // Project-bound stdio already sends its own checkout. A direct daemon
        // call has no session checkout, and the inventory's first entry can
        // merely be an internal default.
        None if version.is_none() => match snapshot.projects.len() {
            0 => Err("Source project/version unavailable"),
            1 => Ok(0),
            _ => Err("Source project/version selection ambiguous"),
        },
        _ => Err("invalid_arguments"),
    }
}

fn select_read_project(
    projects: &Projects,
    root: &Path,
    requested_version: Option<&str>,
) -> Result<usize, &'static str> {
    crate::live_project_selections::select_project_version(projects, root, requested_version)
        .map_err(|code| match code {
            "selection_ambiguous" => "Source project/version selection ambiguous",
            _ => "Source project/version unavailable",
        })
}

fn failure(message: &str) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(message)])
}

/// Operations served only on the hidden `/admin/mcp` mount (JSON, CLI and hooks).
const ADMIN_TOOLS: &[&str] = &[
    "graphit_index_run",
    "graphit_index_status",
    "graphit_memory_index",
    "graphit_projects_labels_set",
    "graphit_projects_labels_unset",
    "graphit_hub_publish_file",
    "graphit_hub_publish_native",
    "graphit_hub_unpublish",
    "graphit_hub_set_latest",
    "graphit_hub_purge",
    "graphit_hub_alias",
    "graphit_hub_install_local",
    "graphit_hub_install_native",
    "graphit_hub_sync",
    "graphit_hub_forget",
    "graphit_knowledge_export",
    "graphit_ast_export",
    "graphit_sync",
    "graphit_now",
    "graphit_instances",
    "graphit_session_hook",
    "graphit_knowledge_live_history",
    "graphit_answer_refine",
];

impl SourceServer {
    /// Whether an attached owner serves this catalogue entry.
    fn entry_available(&self, entry: &crate::agent_catalog::Entry) -> bool {
        use crate::agent_catalog as catalog;
        let attached = match entry.name {
            catalog::TASK_FIND
            | catalog::TASK_GET
            | catalog::TASK_SAVE
            | catalog::TASK_NOTE
            | catalog::MEMORY_SEARCH
            | catalog::MEMORY_GET
            | catalog::MEMORY_SAVE
            | catalog::MEMORY_DELETE
            | catalog::DREAM_APPLY
            | catalog::ANSWER_SEARCH
            | catalog::ANSWER_GET
            | catalog::ANSWER_SAVE
            | catalog::ANSWER_DELETE
            | catalog::ANSWER_SHARE
            | catalog::REFERENCES
            | catalog::KNOWLEDGE_LIST => self.0.tasks.is_some(),
            _ => true,
        };
        // Source reads physical files too, so it stays available without AST indexing.
        attached
            && (entry.name == catalog::AST_SOURCE
                || entry
                    .need
                    .module()
                    .is_none_or(|module| self.module_enabled(module)))
    }

    /// A module is enabled when any retained project enables it (or none is captured yet).
    fn module_enabled(&self, module: graphit_core::module_settings::Module) -> bool {
        let cancel = Cancellation::default();
        let Ok(original) = RequestContext::new(
            self.0.policy.content,
            &cancel,
            Instant::now() + self.0.policy.timeout,
        ) else {
            return true;
        };
        match self.project_modules(&original) {
            Ok(modules) if !modules.is_empty() => {
                modules.iter().any(|settings| settings.enabled(module))
            }
            _ => true,
        }
    }

    fn admin_available(&self, name: &str) -> bool {
        let brand = self.0.policy.installation.brand();
        let branded = |suffix: &str| {
            brand
                .mcp_tool_name(&[suffix])
                .is_ok_and(|branded| branded == name)
        };
        if branded("now") || branded("instances") {
            return self.0.now.is_some();
        }
        if !ADMIN_TOOLS.contains(&name) {
            return false;
        }
        match name {
            project_hook::TOOL => self.0.hook.is_some(),
            "graphit_now" | "graphit_instances" => false,
            record_tools::INDEX_STATUS | record_tools::INDEX_RUN | record_tools::ANSWER_REFINE => {
                self.0.tasks.is_some()
            }
            _ => true,
        }
    }

    /// Admin calls reach the handler even when it is unavailable; it reports why.
    fn admin_known(&self, name: &str) -> bool {
        let brand = self.0.policy.installation.brand();
        ADMIN_TOOLS.contains(&name)
            || ["now", "instances"].iter().any(|suffix| {
                brand
                    .mcp_tool_name(&[suffix])
                    .is_ok_and(|branded| branded == name)
            })
    }

    /// A test handle on the hidden admin mount.
    #[cfg(test)]
    pub(crate) fn admin(&self) -> Self {
        Self(Arc::clone(&self.0), Mount::Admin)
    }

    fn admin_names(&self) -> Vec<String> {
        let brand = self.0.policy.installation.brand();
        ADMIN_TOOLS
            .iter()
            .map(|name| (*name).to_owned())
            .chain(
                ["now", "instances"]
                    .iter()
                    .filter_map(|suffix| brand.mcp_tool_name(&[suffix]).ok()),
            )
            .filter(|name| self.admin_available(name))
            .fold(Vec::new(), |mut names, name| {
                if !names.contains(&name) {
                    names.push(name);
                }
                names
            })
    }
}

fn admin_tool(name: String) -> Tool {
    Tool::new(
        name,
        "CLI-only operation.",
        json!({"type":"object"})
            .as_object()
            .expect("object")
            .clone(),
    )
}

/// The verified Broker user of a web MCP request, if any.
/// Counts one MCP tool call for the Broker's usage dashboard.
fn record_call(
    tool: &str,
    ok: bool,
    project: Option<&(String, String)>,
    person: Option<crate::usage::Person>,
) {
    crate::usage::record(
        crate::usage::Category::Mcp,
        "tool_call",
        tool,
        crate::usage::Outcome::of(ok),
        project.map(|(id, version)| (id.as_str(), version.as_str())),
        person,
    );
}

impl SourceServer {
    /// The project version a tool call is for: its `project` argument, else the current one.
    fn usage_project(
        &self,
        args: Option<&serde_json::Map<String, serde_json::Value>>,
    ) -> Option<(String, String)> {
        let snapshot = self.0.live_projects.snapshot().ok()?;
        let index = match args
            .and_then(|args| args.get("project"))
            .and_then(serde_json::Value::as_str)
        {
            Some(project) => match crate::agent_catalog::resolve_project(
                project,
                &snapshot.projects,
                snapshot.current,
            )
            .ok()?
            {
                crate::agent_catalog::Target::Local(index) => index,
                crate::agent_catalog::Target::Context { id, version } => {
                    return Some((id, version));
                }
            },
            None => snapshot.current?,
        };
        let (_, id, version) = snapshot.projects.get(index)?;
        Some((id.to_string(), version.version().to_owned()))
    }
}

fn broker_caller(context: &McpRequestContext<RoleServer>) -> Option<mcp_oauth::BrokerCaller> {
    context
        .extensions
        .get::<Parts>()
        .and_then(|parts| parts.extensions.get::<mcp_oauth::BrokerCaller>())
        .cloned()
}

impl ServerHandler for SourceServer {
    fn get_info(&self) -> ServerConfig {
        if self.1 != Mount::Agent {
            return ServerConfig::new(ServerCapabilities::builder().enable_tools().build());
        }
        let info = ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_prompts()
                .build(),
        );
        match crate::host_install::mcp_instructions(self.0.policy.installation.brand()) {
            Ok(text) => info.with_instructions(text),
            Err(_) => info,
        }
    }
    /// The Live search and Dream jobs, for a connected agent to do itself.
    async fn list_prompts(
        &self,
        _: Option<rmcp::model::PaginatedRequestParams>,
        _: McpRequestContext<RoleServer>,
    ) -> Result<rmcp::model::ListPromptsResult, ErrorData> {
        Ok(rmcp::model::ListPromptsResult::with_all_items(
            if self.1 == Mount::Agent {
                crate::feature_prompts::list()
            } else {
                Vec::new()
            },
        ))
    }
    async fn get_prompt(
        &self,
        request: rmcp::model::GetPromptRequestParams,
        _: McpRequestContext<RoleServer>,
    ) -> Result<rmcp::model::GetPromptResponse, ErrorData> {
        crate::feature_prompts::get(&request).map(Into::into)
    }
    fn get_tool(&self, name: &str) -> Option<Tool> {
        let brand = self.0.policy.installation.brand();
        match self.1 {
            Mount::Agent => {
                crate::agent_catalog::find(brand, crate::agent_catalog::Surface::Root, name)
                    .filter(|entry| self.entry_available(entry))
                    .map(|entry| entry.tool(brand))
            }
            Mount::Admin => self
                .admin_available(name)
                .then(|| admin_tool(name.to_owned())),
        }
    }
    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        context: McpRequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let brand = self.0.policy.installation.brand();
        let broker = broker_caller(&context).is_some();
        let tools = match self.1 {
            Mount::Agent => crate::agent_catalog::surface(crate::agent_catalog::Surface::Root)
                .filter(|entry| self.entry_available(entry))
                // Web MCP clients are not offered what only local agents can use.
                .filter(|entry| !broker || broker_calls::unavailable(entry.name).is_none())
                .map(|entry| entry.tool(brand))
                .collect(),
            Mount::Admin => self.admin_names().into_iter().map(admin_tool).collect(),
        };
        Ok(ListToolsResult::with_all_items(tools))
    }
    async fn call_tool(
        &self,
        call: CallToolRequestParams,
        context: McpRequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let max = self.0.policy.content.max_output_bytes;
        if self.1 == Mount::Admin {
            if !self.admin_known(&call.name) {
                return Err(ErrorData::new(
                    ErrorCode::METHOD_NOT_FOUND,
                    "unknown tool",
                    None,
                ));
            }
            let response = self.call_legacy(call, context).await?;
            return crate::mcp_output::json_response(response, max);
        }
        // The CLI reads the same catalogue as JSON; agents always receive TOON.
        let deliver = if context
            .extensions
            .get::<Parts>()
            .and_then(|parts| parts.headers.get(crate::mcp_output::JSON_HEADER))
            .is_some_and(|value| value == "json")
        {
            crate::mcp_output::json_response
        } else {
            crate::mcp_output::toon_response
        };
        let brand = self.0.policy.installation.brand();
        let Some(entry) =
            crate::agent_catalog::find(brand, crate::agent_catalog::Surface::Root, &call.name)
                .filter(|entry| self.entry_available(entry))
        else {
            return Err(ErrorData::new(
                ErrorCode::METHOD_NOT_FOUND,
                "unknown tool",
                None,
            ));
        };
        // Web MCP clients signed in through the Broker use the web UI's Broker-mode path.
        // Boxed: the module paths it can take make a large future.
        let usage_project = self.usage_project(call.arguments.as_ref());
        if let Some(caller) = broker_caller(&context) {
            let arguments = call.arguments.unwrap_or_default();
            let result: CallToolResult =
                Box::pin(self.call_broker(entry.name, arguments, &caller, context.ct.clone()))
                    .await;
            record_call(
                entry.name,
                result.is_error != Some(true),
                usage_project.as_ref(),
                Some(crate::usage::Person::of(&caller.identity)),
            );
            return deliver(result.into(), max);
        }
        let cancel = context.ct.clone();
        let deadline = Instant::now() + self.0.policy.timeout;
        let response = self
            .call_entry(entry, call.arguments.unwrap_or_default(), context)
            .await;
        record_call(
            entry.name,
            matches!(&response, Ok(CallToolResponse::Complete(result)) if result.is_error != Some(true)),
            usage_project.as_ref(),
            None,
        );
        let response = response?;
        if let CallToolResponse::Complete(result) = &response
            && result.is_error != Some(true)
            && entry.read_only
        {
            if cancel.is_cancelled() || self.0.stop.is_cancelled() {
                return deliver(
                    crate::mcp_output::error("cancelled", "request cancelled or service stopped")
                        .into(),
                    max,
                );
            }
            if Instant::now() >= deadline {
                return deliver(
                    crate::mcp_output::error("deadline", "request deadline expired").into(),
                    max,
                );
            }
        }
        deliver(response, max)
    }
}

impl SourceServer {
    async fn call_legacy(
        &self,
        call: CallToolRequestParams,
        context: McpRequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        if call.name == self.0.module_skill {
            return Ok(module_skill::call(self, call, context).await.into());
        }
        if self.0.graph.handles(&call.name) {
            let Some(parts) = context.extensions.get::<Parts>() else {
                return Ok(failure("graph incoming HTTP credentials required").into());
            };
            return Ok(self
                .0
                .graph
                .call_mcp(call, parts.headers.clone(), context.ct)
                .await
                .into());
        }
        if call.name == semantic::TOOL {
            let Some(parts) = context.extensions.get::<Parts>() else {
                return Ok(failure("AST search incoming HTTP credentials required").into());
            };
            return Ok(self
                .0
                .graph
                .call_search_mcp(self, call, parts.headers.clone(), context.ct)
                .await
                .into());
        }
        if matches!(
            call.name.as_ref(),
            record_tools::LIST
                | record_tools::LINT
                | record_tools::TASK_REFERENCES
                | record_tools::KNOWLEDGE_REFERENCES
                | record_tools::INDEX_STATUS
                | record_tools::INDEX_RUN
                | record_tools::ANSWER_REFINE
        ) {
            return Ok(record_tools::call(self, call, context).await.into());
        }
        if matches!(
            call.name.as_ref(),
            projects::LIST
                | projects::GET
                | projects::ITEMS
                | projects::LABEL_SET
                | projects::LABEL_UNSET
        ) {
            return Ok(projects::call(self, call, context).await.into());
        }
        if call.name == memory_index::TOOL {
            return Ok(memory_index::call(self, call, context).await.into());
        }
        if let Some(now) = &self.0.now
            && now.tool(call.name.as_ref()).is_some()
        {
            let Some(parts) = context.extensions.get::<Parts>() else {
                return Ok(failure("Now incoming credentials required").into());
            };
            let credential = match now.credential(&parts.headers) {
                Ok(value) => value,
                Err(_) => return Ok(failure("Now credentials required").into()),
            };
            return Ok(now.call(call, credential, context.ct, None).await.into());
        }
        if call.name == project_hook::TOOL {
            return Ok(project_hook::call(self, call, context).await.into());
        }
        if call.name == knowledge_log::TOOL {
            return Ok(knowledge_log::call(self, call, context).await.into());
        }
        if call.name == knowledge_search::TOOL {
            return Ok(knowledge_search::call(self, call, context).await.into());
        }
        if call.name == knowledge_source::TOOL {
            return Ok(knowledge_source::call(self, call, context).await.into());
        }
        if call.name == knowledge_export::TOOL {
            return Ok(knowledge_export::call(self, call, context).await.into());
        }
        if call.name == native_publication::TOOL || call.name == file_publication::TOOL {
            return Ok(native_publication::call(self, call, context).await.into());
        }
        if call.name == remote_hub_catalog::TOOL || call.name == remote_hub_catalog::SEARCH_TOOL {
            return Ok(remote_hub_catalog::call(self, call, context).await.into());
        }
        if hub_unpublish::TOOLS.contains(&call.name.as_ref()) {
            return Ok(hub_unpublish::call(self, call, context).await.into());
        }
        #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
        if file_installation::handles(call.name.as_ref()) {
            return Ok(file_installation::call(self, call, context).await.into());
        }
        if call.name == native_installation::TOOL {
            return Ok(native_installation::call(self, call, context).await.into());
        }
        if call.name == knowledge_live::TOOL {
            return Ok(knowledge_live::call(
                self,
                Arc::clone(&self.0.live_sessions),
                call,
                context,
            )
            .await
            .into());
        }
        if call.name != TOOL {
            return Err(ErrorData::new(
                ErrorCode::METHOD_NOT_FOUND,
                "unknown tool",
                None,
            ));
        }
        let input: Arguments =
            match serde_json::from_value(Value::Object(call.arguments.unwrap_or_default())) {
                Ok(input) => input,
                Err(_) => return Ok(failure("Source arguments invalid").into()),
            };
        let Some(parts) = context.extensions.get::<Parts>() else {
            return Ok(failure("Source incoming HTTP credentials required").into());
        };
        let local = match parts
            .headers
            .get("x-graphit-auth-origin")
            .and_then(|v| v.to_str().ok())
        {
            Some("runtime") => false,
            Some("local") => true,
            _ => return Ok(failure("Source credential origin missing or unsupported").into()),
        };
        let Some(raw) = parts
            .headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .filter(|v| !v.is_empty())
        else {
            return Ok(failure("Source bearer credential required").into());
        };
        let credential = Zeroizing::new(raw.to_owned());
        Ok(self
            .inspect(input, credential, local, context.ct)
            .await
            .into())
    }
}

#[cfg(test)]
pub(crate) fn test_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(30))
        .build()
        .expect("loopback fixture HTTP client")
}

/// Unit tests reach the handlers behind the catalogue by name, as `call_entry` does,
/// through a route they compose themselves (`/handlers`); production serves no such route.
#[cfg(test)]
#[derive(Clone)]
pub(crate) struct Handlers(SourceServer);
#[cfg(test)]
impl Handlers {
    /// Serve the production routes plus `/handlers`.
    pub(crate) async fn serve(server: &SourceServer, listener: BoundListener) -> io::Result<()> {
        server
            .serve_composed(
                listener,
                None,
                crate::foreground_ui::router().merge(Self::router(server)),
                None,
            )
            .await
    }
    pub(crate) fn router(server: &SourceServer) -> Router {
        let handlers = Self(server.clone());
        let mut config = StreamableHttpServerConfig::default();
        config.cancellation_token = server.0.stop.clone();
        config.max_request_body_bytes = server.0.policy.content.max_input_bytes;
        Router::new().nest_service(
            "/handlers",
            StreamableHttpService::new(
                move || Ok(handlers.clone()),
                Arc::new(LocalSessionManager::default()),
                config,
            ),
        )
    }
}
#[cfg(test)]
impl ServerHandler for Handlers {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }
    /// The catalogue and the admin operations.
    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: McpRequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let brand = self.0.0.policy.installation.brand();
        let tools = crate::agent_catalog::surface(crate::agent_catalog::Surface::Root)
            .filter(|entry| self.0.entry_available(entry))
            .map(|entry| entry.tool(brand))
            .chain(self.0.admin_names().into_iter().map(admin_tool))
            .collect();
        Ok(ListToolsResult::with_all_items(tools))
    }
    async fn call_tool(
        &self,
        call: CallToolRequestParams,
        context: McpRequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let response = self.0.call_legacy(call, context).await?;
        crate::mcp_output::json_response(response, self.0.0.policy.content.max_output_bytes)
    }
}

#[cfg(test)]
#[path = "../tests/support/source_fixture.rs"]
pub(crate) mod test_fixture;
#[cfg(test)]
use crate::native_install_http::NativeInstallPolicy;

#[cfg(test)]
mod tests {
    use super::*;
    use graphit_auth::Permission;
    use graphit_core::{brand::Brand, module_settings::Module};
    use std::sync::mpsc;

    fn fixture() -> (tempfile::TempDir, SourceServer, String) {
        fixture_with_permissions(&[Permission::Read(Module::Ast)])
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_shutdown_joins_the_same_source_without_live_work() {
        let (_directory, server, _credential) = fixture();
        let jobs = server.0.jobs.lock().await;
        let mut first = Box::pin(server.shutdown());
        let mut second = Box::pin(server.shutdown());

        // Both shutdowns have started while the real owned drain is held.
        std::future::poll_fn(|context| {
            assert!(std::future::Future::poll(first.as_mut(), context).is_pending());
            assert!(std::future::Future::poll(second.as_mut(), context).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        drop(jobs);

        let (first, second) = tokio::join!(first, second);
        first.expect("first shutdown joins the source");
        second.expect("concurrent shutdown observes the same completed source");
    }

    pub(super) fn fixture_with_permissions(
        permissions: &[Permission],
    ) -> (tempfile::TempDir, SourceServer, String) {
        let fixture =
            super::test_fixture::fixture(permissions, Brand::default(), NativeBinding::KiroV3);
        assert!(Arc::ptr_eq(&fixture.auth, &fixture.server.0.auth));
        let snapshot = fixture.server.0.live_projects.snapshot().unwrap();
        assert!(Arc::ptr_eq(&fixture.projects, &snapshot.projects));
        assert_eq!(
            fixture.paths.root(),
            fixture.server.0.policy.installation.root()
        );
        (fixture.temp, fixture.server, fixture.raw)
    }

    fn arguments() -> Arguments {
        serde_json::from_value(json!({"path":"raw"})).unwrap()
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn empty_inventory_composes_before_clone_and_tracks_first_and_last_project() {
        use std::os::unix::fs::PermissionsExt;

        let fixture = super::test_fixture::fixture(
            &[Permission::Read(Module::Ast)],
            Brand::default(),
            NativeBinding::Codex,
        );
        let mut policy = fixture.server.policy().clone();
        let task = crate::foreground_tasks::task_policy(&policy.native_install.hub, policy.binding)
            .unwrap();
        policy.content = task.content;
        let config =
            graphit_core::config::ConfigSnapshot::new(policy.installation.brand(), []).unwrap();
        let mut server = SourceServer::new(
            Arc::clone(&fixture.auth),
            Arc::new(Vec::new()),
            0,
            policy,
            CancellationToken::new(),
        )
        .unwrap();
        server.attach_role_tools(config.clone()).unwrap();
        server.attach_tasks(task).unwrap();
        server.attach_now(&config).unwrap();

        let bin = fixture.paths.root().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let program = bin.join("codex");
        std::fs::write(&program, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let cancel = Cancellation::default();
        let original = RequestContext::new(
            server.0.policy.content,
            &cancel,
            Instant::now() + Duration::from_secs(30),
        )
        .unwrap();
        server
            .attach_agent(&config, vec![("PATH".into(), "bin".into())], &original)
            .await
            .unwrap();
        assert_eq!(
            server
                .0
                .agent
                .as_ref()
                .unwrap()
                .service()
                .unwrap()
                .program(),
            program
        );
        assert!(server.0.tasks.is_some());
        assert!(server.0.role_tools.is_some());
        assert!(server.0.now.is_some());
        assert!(server.0.hook.is_some());

        let served = server.clone();
        let live = server.live_projects();
        let empty = live.snapshot().unwrap();
        assert!(empty.projects.is_empty());
        assert_eq!(empty.current, None);
        let read = || {
            served.inspect(
                arguments(),
                Zeroizing::new(fixture.raw.clone()),
                false,
                CancellationToken::new(),
            )
        };
        assert_eq!(read().await.is_error, Some(true));
        live.replace(Arc::clone(&fixture.projects), 0).unwrap();
        assert!(empty.projects.is_empty(), "captured roster stays immutable");
        assert_eq!(live.snapshot().unwrap().current, Some(0));
        let result = read().await;
        assert_ne!(result.is_error, Some(true), "{result:?}");
        assert!(format!("{:?}", result.content).contains("actual native payload"));
        let active = live.snapshot().unwrap();
        assert_eq!(
            live.replace(Arc::clone(&fixture.projects), fixture.projects.len())
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(Arc::ptr_eq(&active, &live.snapshot().unwrap()));
        let (paths, id, _) = &fixture.projects[0];
        live.retire_checkout(*id, paths.root()).unwrap();
        assert_eq!(live.snapshot().unwrap().current, None);
        assert_eq!(read().await.is_error, Some(true));
        live.replace(Arc::clone(&fixture.projects), 0).unwrap();
        live.replace(Arc::new(Vec::new()), 0).unwrap();
        assert_eq!(live.snapshot().unwrap().current, None);
        assert_eq!(read().await.is_error, Some(true));
        server.shutdown().await.unwrap();
        fixture.server.shutdown().await.unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn empty_inventory_preserves_source_and_task_policy_validation() {
        let fixture = super::test_fixture::fixture(
            &[Permission::Read(Module::Ast)],
            Brand::default(),
            NativeBinding::Codex,
        );
        let source = fixture.server.policy().clone();
        let task = crate::foreground_tasks::task_policy(&source.native_install.hub, source.binding)
            .unwrap();
        for invalid_content in [false, true] {
            let mut source = source.clone();
            let mut task = task.clone();
            if invalid_content {
                source.content.max_input_bytes = 0;
                task.content.max_input_bytes = 0;
            } else {
                source.timeout = Duration::ZERO;
                task.timeout = Duration::ZERO;
            }
            assert_eq!(
                SourceServer::new(
                    Arc::clone(&fixture.auth),
                    Arc::new(Vec::new()),
                    0,
                    source,
                    CancellationToken::new(),
                )
                .err()
                .unwrap()
                .kind(),
                io::ErrorKind::InvalidInput
            );
            assert_eq!(
                crate::task_server::TaskServer::new(
                    Arc::clone(&fixture.auth),
                    Arc::new(Vec::new()),
                    0,
                    task,
                    CancellationToken::new(),
                )
                .err()
                .unwrap()
                .kind(),
                io::ErrorKind::InvalidInput
            );
        }
        assert_eq!(
            SourceServer::new(
                Arc::clone(&fixture.auth),
                Arc::clone(&fixture.projects),
                fixture.projects.len(),
                source,
                CancellationToken::new(),
            )
            .err()
            .unwrap()
            .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            crate::task_server::TaskServer::new(
                Arc::clone(&fixture.auth),
                Arc::clone(&fixture.projects),
                fixture.projects.len(),
                task,
                CancellationToken::new(),
            )
            .err()
            .unwrap()
            .kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[tokio::test]
    async fn actual_http_cancel_joins_native_job_and_sibling_reads_real_payload() {
        use rmcp::{
            model::{CallToolRequest, ClientRequest, ProtocolVersion},
            service::{ClientLifecycleMode, ClientServiceExt},
            transport::{
                StreamableHttpClientTransport,
                streamable_http_client::StreamableHttpClientTransportConfig,
            },
        };
        let (_temp, server, raw) = fixture();
        let listener = graphit_core::tcp_listener::reserve(
            graphit_core::tcp_listener::Options {
                address: std::net::Ipv4Addr::LOCALHOST.into(),
                ports: graphit_core::tcp_listener::PortSelection::Ephemeral,
                timeout: Duration::from_secs(5),
            },
            &Cancellation::default(),
        )
        .unwrap();
        let uri = format!("http://{}/mcp", listener.address());
        let serving = server.clone();
        let served = tokio::spawn(async move { SourceServer::serve(&serving, listener).await });
        let mut headers = std::collections::HashMap::new();
        let mut bearer = axum::http::HeaderValue::from_str(&format!("Bearer {raw}")).unwrap();
        bearer.set_sensitive(true);
        headers.insert(axum::http::header::AUTHORIZATION, bearer);
        headers.insert(
            axum::http::HeaderName::from_static("x-graphit-auth-origin"),
            axum::http::HeaderValue::from_static("runtime"),
        );
        let client = ()
            .serve_with_lifecycle(
                StreamableHttpClientTransport::with_client(
                    crate::source_server::test_http_client(),
                    StreamableHttpClientTransportConfig::with_uri(uri).custom_headers(headers),
                ),
                ClientLifecycleMode::Discover {
                    preferred_versions: vec![ProtocolVersion::LATEST],
                },
            )
            .await
            .unwrap();
        let (started, observed) = mpsc::channel();
        let (release, waiting) = mpsc::channel();
        *server.0.gate.lock().unwrap() = Some((started, waiting));
        let params = || {
            CallToolRequestParams::new(TOOL)
                .with_arguments(json!({"path":"raw"}).as_object().unwrap().clone())
        };
        let pending = client
            .send_cancellable_request(
                ClientRequest::CallToolRequest(CallToolRequest::new(params())),
                Default::default(),
            )
            .await
            .unwrap();
        let cancelled = tokio::task::spawn_blocking(move || {
            observed.recv_timeout(Duration::from_secs(5)).unwrap()
        })
        .await
        .unwrap();
        pending.cancel(None).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while !cancelled.is_cancelled() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let sibling = client.call_tool(params()).await.unwrap();
        assert_eq!(sibling.is_error, Some(false));
        assert_eq!(
            sibling.content[0].as_text().unwrap().text,
            "actual native payload"
        );
        let (disconnect_started, disconnect_observed) = mpsc::channel();
        let (disconnect_release, disconnect_waiting) = mpsc::channel();
        *server.0.gate.lock().unwrap() = Some((disconnect_started, disconnect_waiting));
        let _disconnecting = client
            .send_cancellable_request(
                ClientRequest::CallToolRequest(CallToolRequest::new(params())),
                Default::default(),
            )
            .await
            .unwrap();
        let disconnected = tokio::task::spawn_blocking(move || {
            disconnect_observed
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
        })
        .await
        .unwrap();
        // The current stateless SDK transport closes an unfinished response.
        client.cancel().await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while !disconnected.is_cancelled() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let owner = Arc::downgrade(&server.0.auth);
        {
            let shutdown = server.shutdown();
            tokio::pin!(shutdown);
            assert!(futures_util::poll!(&mut shutdown).is_pending());
            assert!(owner.upgrade().is_some());
            // Leaving this scope cancels a polled waiter, preserving the owned JoinSet.
        }
        {
            let shutdown = server.shutdown();
            tokio::pin!(shutdown);
            assert!(futures_util::poll!(&mut shutdown).is_pending());
            release.send(()).unwrap();
            disconnect_release.send(()).unwrap();
            shutdown.await.unwrap();
        }
        served.await.unwrap().unwrap();
        assert!(server.0.jobs.lock().await.tasks.is_empty());
        drop(server);
        assert!(owner.upgrade().is_none());
    }

    #[tokio::test]
    async fn original_deadline_and_service_cancellation_refuse_payload() {
        let (_temp, server, raw) = fixture();
        let (started, observed) = mpsc::channel();
        let (release, waiting) = mpsc::channel();
        *server.0.gate.lock().unwrap() = Some((started, waiting));
        let a = server.clone();
        let credential = raw.clone();
        let task = tokio::spawn(async move {
            a.inspect(
                arguments(),
                Zeroizing::new(credential),
                false,
                CancellationToken::new(),
            )
            .await
        });
        let core = tokio::task::spawn_blocking(move || {
            observed.recv_timeout(Duration::from_secs(5)).unwrap()
        })
        .await
        .unwrap();
        server.0.stop.cancel();
        assert_eq!(task.await.unwrap().is_error, Some(true));
        assert!(core.is_cancelled());
        release.send(()).unwrap();
        server.shutdown().await.unwrap();
        let cancel = Cancellation::default();
        let deadline = Instant::now() + Duration::from_millis(20);
        let request = RequestContext::new(server.0.policy.content, &cancel, deadline).unwrap();
        tokio::time::sleep_until(deadline.into()).await;
        let result = read(
            &server.0,
            &server.0.live_projects.snapshot().unwrap().projects,
            Selected::Local(0),
            arguments(),
            &raw,
            false,
            &request,
        )
        .await;
        assert!(matches!(result, Err(ReadFailure::Context)));
    }
}

#[cfg(test)]
#[path = "../tests/support/task_root_server.rs"]
mod task_root_server;

#[cfg(all(test, target_os = "linux"))]
pub(crate) fn replace_fixture_graph(
    fixture: &mut test_fixture::Fixture,
    graph: crate::graph_server::GraphServer,
) {
    Arc::get_mut(&mut fixture.server.0)
        .expect("compose before cloning Source")
        .graph = graph;
}
