//! A per-run queue, not an authority cache. Auth/IO borrow the original run job.
//!
//! A run is a Live turn or an Answer refinement by a signed-in Web user: the agent reaches
//! the read tools through `graphit mcp --live-user`, and each call is admitted again as the
//! user who owns the run.
use super::{BrowserAuth, Session};
use crate::{
    knowledge_live::{
        Access, LiveSessionService, ProjectSelection, ReadContexts, SendRequest,
        Session as LiveSession,
    },
    live_agent_tools::{self, CallContext, Run, SelectedContext},
    reference_explorer::Resources,
};
use axum::{
    Router,
    extract::{FromRequestParts, Path},
    http::{header, request::Parts},
};
use graphit_auth::{
    BrokerIdentity, Permission, Principal, authorize, broker::BrokerRequestContext,
};
use graphit_core::file_io::SnapshotContext;
use graphit_core::module_settings::Module;
use graphit_hub::{native::ContentLimits, policy::RequestContext};
use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ListToolsResult,
        PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
    },
    service::RequestContext as Incoming,
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
    },
};
use serde_json::json;
use std::{
    collections::HashMap,
    io,
    net::SocketAddr,
    sync::{Arc, Mutex, Weak},
    time::Instant,
};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

pub(crate) const URL_ENV: &str = "GRAPHIT_LIVE_MCP_URL";
pub(crate) const BEARER_ENV: &str = "GRAPHIT_LIVE_MCP_BEARER";
pub(crate) const SESSION_ENV: &str = "GRAPHIT_LIVE_WEB_SESSION";
const SESSION_HEADER: &str = "x-graphit-live-web-session";

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
enum Kind {
    Live,
    Refine,
}
/// One run of one Web session: a Live session's turn, or a refinement's turn (`live` empty).
#[derive(Clone, Hash, PartialEq, Eq)]
struct Key {
    web: String,
    kind: Kind,
    live: String,
    turn: String,
}
/// What a route serves.
enum Bound {
    Live {
        session: Box<LiveSession>,
        read_contexts: ReadContexts,
    },
    /// The project whose Knowledge the refinement reads.
    Refine { project: ProjectSelection },
}
/// The live services a running route reads with; the route itself holds what it serves.
#[derive(Clone, Copy)]
pub(crate) enum Served<'a> {
    Live {
        live: &'a LiveSessionService,
        session: &'a LiveSession,
        turn: &'a SendRequest,
    },
    Refine,
}
#[derive(Default)]
struct Routing {
    runs: Mutex<HashMap<Key, Arc<Route>>>,
}
#[derive(Clone, Default)]
pub(crate) struct LiveMcpBroker(Arc<Routing>);
/// Where a run's agent reaches its read tools: this broker, served at the daemon's loopback
/// `address`, through `executable`'s `mcp --live-user`.
#[derive(Clone)]
pub(crate) struct ToolIngress {
    pub mcp: LiveMcpBroker,
    pub address: SocketAddr,
    pub executable: std::path::PathBuf,
}

enum Operation {
    List,
    Call(Box<CallToolRequestParams>),
}
struct Message {
    bearer: Zeroizing<String>,
    operation: Operation,
    incoming: CancellationToken,
    reply: oneshot::Sender<CallToolResult>,
}
struct Route {
    key: Key,
    entry: Arc<Session>,
    bound: Bound,
    issuer: String,
    subject: String,
    provider_revision: u64,
    original: Arc<SnapshotContext>,
    send: mpsc::Sender<Message>,
    stop: CancellationToken,
    broker: Weak<Routing>,
}
pub(crate) struct OwnedRunRoute {
    route: Arc<Route>,
    sessions: BrowserAuth,
    receive: mpsc::Receiver<Message>,
}
/// Signal only this route. Its caller still awaits the same borrowed serve future.
#[derive(Clone)]
pub(crate) struct RunRouteStop(CancellationToken);
impl RunRouteStop {
    pub(crate) fn stop(&self) {
        self.0.cancel();
    }
}
/// Only the browser parent can supply its actual private registered session.
pub(super) struct Registration<'a> {
    pub sessions: &'a BrowserAuth,
    pub web_session: &'a str,
    pub entry: Arc<Session>,
    pub session: &'a LiveSession,
    pub read_contexts: &'a ReadContexts,
    pub turn: &'a SendRequest,
    /// The signed-in Web user who owns the run.
    pub principal: &'a Principal,
    pub original: &'a RequestContext<'a>,
}
/// The browser parent's registration of one Answer refinement by its signed-in user.
pub(super) struct RefineRegistration<'a> {
    pub sessions: &'a BrowserAuth,
    pub web_session: &'a str,
    pub entry: Arc<Session>,
    /// The refinement's turn id, unique per user.
    pub turn: &'a str,
    pub project: &'a ProjectSelection,
    pub principal: &'a Principal,
    pub original: &'a RequestContext<'a>,
}
pub(crate) struct RunContext<'a> {
    pub resources: &'a Resources<'a>,
    pub backend: &'a graphit_auth::broker::project_access::BrokerProjectAccess,
    pub original: &'a RequestContext<'a>,
    pub access: &'a Access<'a>,
    pub served: Served<'a>,
    pub selected: &'a [SelectedContext<'a>],
    pub source: Option<&'a crate::source_server::SourceServer>,
    pub ast: &'a [crate::live_agent_ast::AstSelection<'a>],
    pub model: Option<&'a Arc<crate::foreground_memory_jobs::MemoryJobResources>>,
    pub allowed: &'a (dyn Fn() -> bool + Sync),
}

fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}
fn failure(code: &str) -> CallToolResult {
    crate::mcp_output::typed_error(json!({"error":{"code":code}}))
}
fn io_failure(error: &io::Error) -> CallToolResult {
    failure(match error.kind() {
        io::ErrorKind::Interrupted => "cancelled",
        io::ErrorKind::TimedOut => "deadline",
        io::ErrorKind::PermissionDenied => "permission_denied",
        _ => "live_mcp_unavailable",
    })
}
fn entry_check(entry: &Session, original: &SnapshotContext) -> io::Result<()> {
    original.check()?;
    if entry.cancelled.is_cancelled() || entry.expires <= Instant::now() {
        return Err(denied());
    }
    Ok(())
}
async fn current_entry(
    sessions: &BrowserAuth,
    key: &Key,
    entry: &Arc<Session>,
    original: &SnapshotContext,
) -> io::Result<()> {
    entry_check(entry, original)?;
    let deadline = original.required_deadline()?;
    let entries = tokio::select! {
        entries=sessions.0.sessions.lock()=>entries,
        ()=sessions.0.stop.cancelled()=>return Err(denied()),
        ()=original.cancellation().cancelled()=>return Err(io::ErrorKind::Interrupted.into()),
        ()=tokio::time::sleep_until(deadline.into())=>return Err(io::ErrorKind::TimedOut.into()),
    };
    if !entries
        .get(&key.web)
        .is_some_and(|actual| Arc::ptr_eq(actual, entry))
    {
        return Err(denied());
    }
    entry_check(entry, original)
}
fn same_session(bound: &LiveSession, session: &LiveSession) -> bool {
    bound.id == session.id
        && bound.cursor.generation == session.cursor.generation
        && bound.project == session.project
        && bound.binding == session.binding
        && bound.agent == session.agent
        && bound.artifacts == session.artifacts
        && bound.model == session.model
}
impl Route {
    /// The tools' view of this run, when `served` is the run this route was registered for.
    fn run<'a>(&'a self, served: Served<'a>) -> Option<Run<'a>> {
        match (&self.bound, served) {
            (
                Bound::Live {
                    session: bound,
                    read_contexts,
                },
                Served::Live {
                    live,
                    session,
                    turn,
                },
            ) if same_session(bound, session) && turn.turn_id == self.key.turn => Some(Run::Live {
                live,
                session,
                read_contexts,
                turn,
            }),
            (Bound::Refine { project }, Served::Refine) => Some(Run::Refine { project }),
            _ => None,
        }
    }
    /// A Live MCP call is served only for the Web user who owns the run.
    fn owner(&self, identity: &BrokerIdentity) -> io::Result<()> {
        if self.stop.is_cancelled() {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        if identity.issuer != self.issuer
            || identity.subject != self.subject
            || identity.provider_revision != self.provider_revision
        {
            return Err(denied());
        }
        Ok(())
    }
    fn publish(self: &Arc<Self>) -> io::Result<()> {
        entry_check(&self.entry, &self.original)?;
        if self.stop.is_cancelled() || self.send.is_closed() {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let broker = self.broker.upgrade().ok_or(io::ErrorKind::BrokenPipe)?;
        let mut runs = broker
            .runs
            .lock()
            .map_err(|_| io::Error::other("Live MCP routing lock"))?;
        if let Some(previous) = runs.get(&self.key) {
            if !Arc::ptr_eq(previous, self) {
                return Err(io::ErrorKind::WouldBlock.into());
            }
        } else {
            runs.insert(self.key.clone(), Arc::clone(self));
        }
        Ok(())
    }
}
impl LiveMcpBroker {
    pub(crate) fn new() -> Self {
        Self::default()
    }
    pub(super) async fn begin_run(&self, input: Registration<'_>) -> io::Result<OwnedRunRoute> {
        let key = Key {
            web: input.web_session.to_owned(),
            kind: Kind::Live,
            live: input.session.id.clone(),
            turn: input.turn.turn_id.clone(),
        };
        let bound = Bound::Live {
            session: Box::new(input.session.clone()),
            read_contexts: input.read_contexts.clone(),
        };
        self.begin(
            key,
            bound,
            input.sessions,
            input.entry,
            input.principal,
            input.original,
        )
        .await
    }
    /// Register an Answer refinement's route; its tools read `project`'s Knowledge and the
    /// user's Answers.
    pub(super) async fn begin_refine(
        &self,
        input: RefineRegistration<'_>,
    ) -> io::Result<OwnedRunRoute> {
        let key = Key {
            web: input.web_session.to_owned(),
            kind: Kind::Refine,
            live: String::new(),
            turn: input.turn.to_owned(),
        };
        let bound = Bound::Refine {
            project: input.project.clone(),
        };
        self.begin(
            key,
            bound,
            input.sessions,
            input.entry,
            input.principal,
            input.original,
        )
        .await
    }
    async fn begin(
        &self,
        key: Key,
        bound: Bound,
        sessions: &BrowserAuth,
        entry: Arc<Session>,
        principal: &Principal,
        original: &RequestContext<'_>,
    ) -> io::Result<OwnedRunRoute> {
        let limits = original.content_limits();
        let live = (key.kind == Kind::Live).then_some(&key.live);
        for value in [Some(&key.web), live, Some(&key.turn)]
            .into_iter()
            .flatten()
        {
            if value.is_empty() || value.len() > limits.max_scalar_bytes || value.contains('\0') {
                return Err(io::ErrorKind::InvalidInput.into());
            }
        }
        current_entry(sessions, &key, &entry, original.snapshot()).await?;
        let owner = principal.identity().ok_or_else(denied)?;
        let issuer = owner.issuer.clone();
        let subject = owner.subject.clone();
        let provider_revision = owner.provider_revision;
        let (send, receive) = mpsc::channel(1);
        let route = Arc::new(Route {
            key,
            entry,
            bound,
            issuer,
            subject,
            provider_revision,
            original: Arc::clone(original.snapshot()),
            send,
            stop: CancellationToken::new(),
            broker: Arc::downgrade(&self.0),
        });
        Ok(OwnedRunRoute {
            route,
            sessions: sessions.clone(),
            receive,
        })
    }
    pub(crate) fn router(&self, limits: ContentLimits, stop: CancellationToken) -> Router {
        let service = |kind| {
            let factory = Forwarder {
                broker: self.clone(),
                limits,
                kind,
            };
            let mut config = StreamableHttpServerConfig::default();
            // The bridge owns no MCP session authority or replay cache.
            config.legacy_session_mode = false;
            config.json_response = true;
            config.max_request_body_bytes = limits.max_input_bytes;
            config.cancellation_token = stop.clone();
            StreamableHttpService::new(
                move || Ok(factory.clone()),
                Arc::new(LocalSessionManager::default()),
                config,
            )
        };
        Router::new()
            .route_service(
                "/api/live/sessions/{id}/turns/{turn}/mcp",
                service(Kind::Live),
            )
            .route_service("/api/answers/refine/{turn_id}/mcp", service(Kind::Refine))
            .layer(axum::middleware::map_response(
                super::private_response_async,
            ))
    }
}
impl Drop for OwnedRunRoute {
    fn drop(&mut self) {
        self.route.stop.cancel();
        self.receive.close();
        if let Some(broker) = self.route.broker.upgrade() {
            let mut runs = broker.runs.lock().unwrap_or_else(|e| e.into_inner());
            if runs
                .get(&self.route.key)
                .is_some_and(|actual| Arc::ptr_eq(actual, &self.route))
            {
                runs.remove(&self.route.key);
            }
        }
    }
}
impl OwnedRunRoute {
    /// Capture before borrowing this owner in serve; stopping never cancels Original.
    pub(crate) fn stop_handle(&self) -> RunRouteStop {
        RunRouteStop(self.route.stop.clone())
    }
    fn finish(&mut self) -> io::Result<()> {
        self.receive.close();
        while let Ok(message) = self.receive.try_recv() {
            let _ = message.reply.send(failure("live_mcp_unavailable"));
        }
        self.route.original.check()
    }
    /// Construction does not publish a route; only the real native launch does.
    pub(crate) fn launch<'a>(
        &self,
        principal: &Principal,
        original: &'a RequestContext<'a>,
        address: SocketAddr,
        installation: &graphit_core::project_paths::InstallationPaths,
        executable: &std::path::Path,
    ) -> io::Result<LiveMcpLaunch<'a>> {
        let owner = principal.identity().ok_or_else(denied)?;
        self.route.owner(owner)?;
        if !address.ip().is_loopback() || address.port() == 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut url = url::Url::parse(&format!("http://{address}/"))
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        let key = &self.route.key;
        let path: &[&str] = match key.kind {
            Kind::Live => &[
                "api", "live", "sessions", &key.live, "turns", &key.turn, "mcp",
            ],
            Kind::Refine => &["api", "answers", "refine", &key.turn, "mcp"],
        };
        url.path_segments_mut()
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?
            .extend(path);
        let private = Zeroizing::new(vec![
            url.to_string(),
            owner.bearer_for_broker().to_owned(),
            self.route.key.web.clone(),
        ]);
        for value in &private[1..] {
            header::HeaderValue::from_str(value)
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        }
        Ok(LiveMcpLaunch {
            route: Arc::clone(&self.route),
            original,
            private,
            global_variable: installation.brand().environment_variable("GLOBAL_DIR")?,
            global_directory: installation.root().as_os_str().to_owned(),
            executable_directory: executable
                .parent()
                .ok_or(io::ErrorKind::InvalidInput)?
                .to_owned(),
            executable: executable.to_owned(),
            person: None,
            instructions: None,
        })
    }
    /// Poll this future independently alongside run_turn, then retain the native join.
    pub(crate) async fn serve(&mut self, input: RunContext<'_>) -> io::Result<()> {
        if self.route.run(input.served).is_none() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if let (
            Served::Live {
                live,
                session,
                turn,
            },
            Bound::Live { read_contexts, .. },
        ) = (input.served, &self.route.bound)
        {
            let stored = live
                .read_contexts(input.access, &session.id, &session.cursor.generation)
                .map_err(|error| io::Error::from(error.kind()))?;
            let current = Served::Live {
                live,
                session: &stored.session,
                turn,
            };
            if self.route.run(current).is_none() || &stored.contexts != read_contexts {
                return Err(io::ErrorKind::InvalidInput.into());
            }
        }
        let deadline = input.original.snapshot().required_deadline()?;
        loop {
            let message = tokio::select! {
                biased;
                ()=self.route.stop.cancelled()=>return self.finish(),
                message=self.receive.recv()=>message.ok_or(io::ErrorKind::BrokenPipe)?,
                ()=input.original.cancellation().cancelled()=>return Err(io::ErrorKind::Interrupted.into()),
                ()=tokio::time::sleep_until(deadline.into())=>return Err(io::ErrorKind::TimedOut.into()),
                ()=self.sessions.0.stop.cancelled()=>return Err(denied()),
            };
            if message.reply.is_closed() || message.incoming.is_cancelled() {
                continue;
            }
            let result = {
                let mut work = Box::pin(self.execute(&input, &message));
                if matches!(&message.operation, Operation::Call(call) if live_agent_tools::is_ast_tool(&call.name))
                {
                    // Retain the same future, admission, lease and blocking JoinHandle.
                    // Capture the first observed cancellation before awaiting quiescence.
                    tokio::select! {
                        biased;
                        ()=self.route.stop.cancelled()=>{ let _ = work.await; Err(io::ErrorKind::BrokenPipe.into()) },
                        ()=message.incoming.cancelled()=>{ let _ = work.await; Err(io::ErrorKind::Interrupted.into()) },
                        ()=input.original.cancellation().cancelled()=>{ let _ = work.await; Err(io::ErrorKind::Interrupted.into()) },
                        ()=tokio::time::sleep_until(deadline.into())=>{ let _ = work.await; Err(io::ErrorKind::TimedOut.into()) },
                        result=&mut work=>result,
                    }
                } else {
                    tokio::select! {
                        biased;
                        ()=self.route.stop.cancelled()=>work.await,
                        result=&mut work=>result,
                        ()=message.incoming.cancelled()=>Err(io::ErrorKind::Interrupted.into()),
                        ()=input.original.cancellation().cancelled()=>Err(io::ErrorKind::Interrupted.into()),
                        ()=tokio::time::sleep_until(deadline.into())=>Err(io::ErrorKind::TimedOut.into()),
                    }
                }
            };
            if self.route.stop.is_cancelled() {
                return self.finish();
            }
            let result = result.unwrap_or_else(|e| io_failure(&e));
            if !message.incoming.is_cancelled() {
                let _ = message.reply.send(result);
            }
        }
    }
    async fn execute(
        &self,
        input: &RunContext<'_>,
        message: &Message,
    ) -> io::Result<CallToolResult> {
        current_entry(
            &self.sessions,
            &self.route.key,
            &self.route.entry,
            input.original.snapshot(),
        )
        .await?;
        input.access.read()?;
        if !(input.allowed)() {
            return Err(denied());
        }
        let (provider, verifier) = self
            .sessions
            .0
            .providers
            .get(self.route.entry.provider)
            .ok_or_else(denied)?;
        let flow = self
            .sessions
            .0
            .flow(self.route.entry.provider)
            .map_err(|_| denied())?;
        let identity = flow
            .verify_access(
                &self.route.entry.registered,
                &message.bearer,
                BrokerRequestContext::new(input.original.snapshot()),
            )
            .await
            .map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, e))?;
        self.route.owner(&identity)?;
        let refused = |e| io::Error::new(io::ErrorKind::PermissionDenied, e);
        let principal = input
            .resources
            .auth
            .issuer()
            .web_principal(identity, verifier, provider)
            .map_err(refused)?;
        authorize(&principal, Permission::ReadUser).map_err(refused)?;
        authorize(&principal, Permission::Read(Module::Knowledge)).map_err(refused)?;
        let access = Access::user(&principal, input.original)?;
        let run = self
            .route
            .run(input.served)
            .ok_or(io::ErrorKind::InvalidInput)?;
        let context = CallContext {
            resources: input.resources,
            backend: input.backend,
            principal: &principal,
            original: input.original,
            access: &access,
            run,
            selected: input.selected,
            source: input.source,
            ast: input.ast,
            incoming: &message.incoming,
            model: input.model,
            allowed: input.allowed,
        };
        let result = match &message.operation {
            Operation::List => live_agent_tools::list(context),
            Operation::Call(call) => {
                Box::pin(live_agent_tools::call(context, call.as_ref().clone())).await
            }
        };
        current_entry(
            &self.sessions,
            &self.route.key,
            &self.route.entry,
            input.original.snapshot(),
        )
        .await?;
        access.read()?;
        if !(input.allowed)() {
            return Err(denied());
        }
        Ok(match result {
            Ok(value) => value,
            Err(error) => error.response(),
        })
    }
}

/// A borrowed launch proof plus process-only secrets; never Debug or Serialize.
pub(crate) struct LiveMcpLaunch<'a> {
    route: Arc<Route>,
    original: &'a RequestContext<'a>,
    private: Zeroizing<Vec<String>>,
    global_variable: String,
    global_directory: std::ffi::OsString,
    executable_directory: std::path::PathBuf,
    executable: std::path::PathBuf,
    person: Option<crate::ai_keys::Person>,
    instructions: Option<String>,
}
impl LiveMcpLaunch<'_> {
    /// The turn runs with `person`'s own AI keys.
    pub(crate) fn with_person(mut self, person: crate::ai_keys::Person) -> Self {
        self.private.extend(person.secrets().map(str::to_owned));
        self.person = Some(person);
        self
    }
    pub(crate) fn person(&self) -> Option<&crate::ai_keys::Person> {
        self.person.as_ref()
    }
    /// The Hub agent's text, for an agent that takes it as the run's instructions.
    pub(crate) fn with_instructions(mut self, instructions: Option<String>) -> Self {
        self.instructions = instructions;
        self
    }
    pub(crate) fn instructions(&self) -> Option<&str> {
        self.instructions.as_deref()
    }
    /// Publish this turn's route and return the Live MCP server the agent starts
    /// (`graphit mcp --live-user`) with the environment the agent process runs with: the
    /// bridge variables, `PATH` led by Graphit's directory, and the installation directory.
    pub(crate) fn prepare(
        &self,
        original: &Arc<SnapshotContext>,
        inherited: &[(std::ffi::OsString, std::ffi::OsString)],
    ) -> io::Result<(
        graphit_ai::agent::McpServer,
        Vec<(std::ffi::OsString, std::ffi::OsString)>,
    )> {
        if !Arc::ptr_eq(original, self.original.snapshot()) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if self.route.stop.is_cancelled() {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        entry_check(&self.route.entry, original)?;
        let inherited_path = inherited
            .iter()
            .find(|(key, _)| key == std::ffi::OsStr::new("PATH"))
            .map(|(_, value)| value);
        let path = std::env::join_paths(
            std::iter::once(self.executable_directory.clone())
                .chain(inherited_path.into_iter().flat_map(std::env::split_paths)),
        )
        .map_err(|cause| io::Error::new(io::ErrorKind::InvalidInput, cause))?;
        self.route.publish()?;
        let bridge: Vec<(String, String)> = [URL_ENV, BEARER_ENV, SESSION_ENV]
            .into_iter()
            .zip(self.private.iter())
            .map(|(key, value)| (key.to_owned(), value.clone()))
            .chain(std::iter::once((
                self.global_variable.clone(),
                self.global_directory.to_string_lossy().into_owned(),
            )))
            .collect();
        let mut environment: Vec<(std::ffi::OsString, std::ffi::OsString)> = bridge
            .iter()
            .map(|(key, value)| (key.into(), value.into()))
            .collect();
        environment.push(("PATH".into(), path));
        let server = graphit_ai::agent::McpServer {
            command: self.executable.clone(),
            args: vec!["mcp".into(), "--live-user".into()],
            env: bridge,
        };
        Ok((server, environment))
    }
    pub(crate) fn private_output(&self) -> &[String] {
        &self.private
    }
}

#[derive(Clone)]
struct Forwarder {
    broker: LiveMcpBroker,
    limits: ContentLimits,
    kind: Kind,
}
impl Forwarder {
    async fn forward(&self, operation: Operation, context: Incoming<RoleServer>) -> CallToolResult {
        let work=async {
            let mut parts=context.extensions.get::<Parts>().cloned().ok_or_else(denied)?;
            if parts.uri.query().is_some(){return Err(denied());}
            let (live,turn)=match self.kind {
                Kind::Live=>Path::<(String,String)>::from_request_parts(&mut parts,&()).await.map_err(|_|denied())?.0,
                Kind::Refine=>(String::new(),Path::<String>::from_request_parts(&mut parts,&()).await.map_err(|_|denied())?.0),
            };
            let web=parts.headers.get(SESSION_HEADER).and_then(|v|v.to_str().ok()).filter(|s|!s.is_empty()&&s.len()<=self.limits.max_scalar_bytes).ok_or_else(denied)?.to_owned();
            let bearer=Zeroizing::new(parts.headers.get(header::AUTHORIZATION).and_then(|v|v.to_str().ok()).and_then(|s|s.strip_prefix("Bearer ")).filter(|s|!s.is_empty()&&s.len()<=self.limits.max_input_bytes).ok_or_else(denied)?.to_owned());
            let route=self.broker.0.runs.lock().map_err(|_|io::Error::other("Live MCP routing lock"))?.get(&Key {web,kind:self.kind,live,turn}).cloned().ok_or_else(denied)?;
            route.original.check()?;
            if route.stop.is_cancelled() {return Err(io::ErrorKind::BrokenPipe.into());}
            let deadline=route.original.required_deadline()?;
            let(send,receive)=oneshot::channel();
            let message=Message {bearer,operation,incoming:context.ct.clone(),reply:send};
            tokio::select! {
                result=route.send.send(message)=>result.map_err(|_|io::Error::from(io::ErrorKind::BrokenPipe))?,
                ()=context.ct.cancelled()=>return Err(io::ErrorKind::Interrupted.into()),
                ()=route.stop.cancelled()=>return Err(io::ErrorKind::BrokenPipe.into()),
                ()=route.original.cancellation().cancelled()=>return Err(io::ErrorKind::Interrupted.into()),
                ()=tokio::time::sleep_until(deadline.into())=>return Err(io::ErrorKind::TimedOut.into()),
            }
            let response=tokio::select! {
                ()=route.stop.cancelled()=>return Err(io::ErrorKind::BrokenPipe.into()),
                result=receive=>result.map_err(|_|io::Error::from(io::ErrorKind::BrokenPipe))?,
                ()=context.ct.cancelled()=>return Err(io::ErrorKind::Interrupted.into()),
                ()=route.original.cancellation().cancelled()=>return Err(io::ErrorKind::Interrupted.into()),
                ()=tokio::time::sleep_until(deadline.into())=>return Err(io::ErrorKind::TimedOut.into()),
            };
            route.original.check()?;
            entry_check(&route.entry,&route.original)?;
            if route.stop.is_cancelled() {return Err(io::ErrorKind::BrokenPipe.into());}
            Ok::<_,io::Error>(response)
        }.await;
        work.unwrap_or_else(|e| io_failure(&e))
    }
}
impl ServerHandler for Forwarder {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }
    fn get_tool(&self, name: &str) -> Option<Tool> {
        live_agent_tools::potential_catalog()
            .into_iter()
            .find(|tool| tool.name == name)
    }
    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        context: Incoming<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let result = self.forward(Operation::List, context).await;
        if result.is_error == Some(true) {
            return Err(ErrorData::invalid_request(
                "Live tool admission denied",
                None,
            ));
        }
        let tools: Vec<Tool> = result
            .structured_content
            .as_ref()
            .and_then(|value| value.get("tools"))
            .and_then(|value| serde_json::from_value(value.clone()).ok())
            .ok_or_else(|| ErrorData::internal_error("Live catalogue unavailable", None))?;
        let tools = live_agent_tools::catalog_from_tools(&tools)
            .ok_or_else(|| ErrorData::internal_error("Live catalogue unavailable", None))?;
        Ok(ListToolsResult::with_all_items(tools))
    }
    async fn call_tool(
        &self,
        call: CallToolRequestParams,
        context: Incoming<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        if self.get_tool(&call.name).is_none() {
            return Err(ErrorData::invalid_params("unknown Live tool", None));
        }
        let incoming = context.ct.clone();
        let result = self.forward(Operation::Call(Box::new(call)), context).await;
        let result = if result.is_error != Some(true) && incoming.is_cancelled() {
            failure("cancelled")
        } else {
            result
        };
        Ok(crate::mcp_output::toon(result, self.limits.max_output_bytes)?.into())
    }
}
