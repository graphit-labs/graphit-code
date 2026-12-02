//! Production Task/browser composition for the existing foreground service owner.
use crate::{
    browser_auth::{BrowserAuth, BrowserPolicy},
    source_server::mcp_oauth::{WebAccess, WebAccessSlot},
    task_server::{TaskPolicy, TaskServer},
};
use axum::{Router, http::StatusCode, response::IntoResponse};
use graphit_auth::{
    broker::{
        BrokerPolicy, BrokerVerifier, JsonLimits, VerifierLimits,
        oauth::OAuthLimits,
        project_access::{BrokerProjectAccess, ProjectAccessPolicy},
    },
    profile::{ProviderKind, ProviderRecord},
};
use graphit_core::{
    config::{ConfigKey, ConfigSnapshot, ConfigSource},
    file_io::SnapshotContext,
};
use graphit_daemon::auth_startup::DaemonAuth;
use graphit_http::client::{ClientPolicy, Limits as NetworkLimits};
use graphit_hub::{
    NativeBinding,
    policy::{HubResourcePolicy, ResourceSetting},
};
use graphit_records::task_store::{
    TaskReferencesInputLimits, TaskStoreReadLimits, TaskStoreWriteLimits,
};
use serde::Deserialize;
use std::{
    io,
    net::SocketAddr,
    num::{NonZeroU32, NonZeroUsize},
    sync::{Arc, PoisonError, RwLock},
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

/// `task.browser`: web sign-in settings. Web users sign in through the installation's one
/// Broker provider, whichever is configured at the time, and its project-access route decides
/// their projects; with no Broker configured there is no web sign-in.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BrowserConfig {
    #[serde(default)]
    public_origin: Option<String>,
    #[serde(default)]
    knowledge_conversations: bool,
    #[serde(default)]
    allow_loopback_http: bool,
    #[serde(default = "login_default")]
    login_timeout_ms: u64,
    #[serde(default = "session_default")]
    session_lifetime_ms: u64,
    #[serde(default = "refresh_default")]
    refresh_margin_ms: u64,
}
fn login_default() -> u64 {
    300_000
}
fn session_default() -> u64 {
    3_600_000
}
fn refresh_default() -> u64 {
    60_000
}
fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// Native Task policy is usable without configuring a browser session.
pub(crate) fn task_policy(
    hub: &HubResourcePolicy,

    binding: NativeBinding,
) -> io::Result<TaskPolicy> {
    let timeout = Duration::from_millis(hub.limit(ResourceSetting::RequestDeadlineMs).value);
    if timeout.is_zero()
        || Instant::now().checked_add(timeout).is_none()
        || timeout.as_secs() > i64::MAX as u64
    {
        return Err(invalid("invalid Task request duration"));
    }
    let content = hub.content();
    let read = TaskStoreReadLimits {
        batch_rows: NonZeroU32::new(8192).expect("Lance scanner batch default is positive"),
    };
    Ok(TaskPolicy {
        imported_knowledge: None,
        content,
        timeout,
        read,
        write: TaskStoreWriteLimits {
            read,
            references: TaskReferencesInputLimits {
                max_entries: NonZeroUsize::new(content.max_collection_entries)
                    .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?,
                max_text_bytes: NonZeroUsize::new(content.max_input_bytes)
                    .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?,
            },
        },
        role_reference: hub.projection(),
        binding,
    })
}

pub(crate) struct ForegroundTaskConfig {
    config: BrowserConfig,
    browser: BrowserPolicy,
    task: TaskPolicy,
    conversation_artifacts: graphit_core::artifact_store::ArtifactLimits,
    network: NetworkLimits,
    verifier: VerifierLimits,
}
impl ForegroundTaskConfig {
    pub(crate) fn knowledge_conversations(&self) -> bool {
        self.config.knowledge_conversations
    }
    /// The web sign-in settings: `task.browser` when it is set, otherwise the defaults. They
    /// apply to whichever Broker the installation has.
    pub(crate) fn capture(
        config: &ConfigSnapshot,
        hub: &HubResourcePolicy,
        binding: NativeBinding,
        original: &SnapshotContext,
    ) -> io::Result<Self> {
        original.check()?;
        let global = ConfigSnapshot::new(
            config.brand(),
            [
                ConfigSource::Distribution,
                ConfigSource::Global,
                ConfigSource::Environment,
                ConfigSource::Command,
            ]
            .into_iter()
            .filter_map(|s| config.layer(s).cloned()),
        )?;
        let config = match global
            .get::<BrowserConfig>(&ConfigKey::new("task.browser")?)
            .map_err(|_| invalid("invalid task.browser object"))?
        {
            Some(config) => config,
            None => serde_json::from_value::<BrowserConfig>(
                serde_json::json!({"allow_loopback_http": true}),
            )
            .map_err(io::Error::other)?,
        };
        let duration = |ms: u64, zero_allowed: bool| {
            let value = Duration::from_millis(ms);
            if (!zero_allowed && value.is_zero())
                || Instant::now().checked_add(value).is_none()
                || value.as_secs() > i64::MAX as u64
            {
                Err(invalid("invalid task.browser duration"))
            } else {
                Ok(value)
            }
        };
        let task = task_policy(hub, binding)?;
        let timeout = task.timeout;
        let content = task.content;
        let json = JsonLimits {
            bytes: content.max_input_bytes,
            nodes: content.max_nodes,
            depth: content.max_depth,
            scalar_bytes: content.max_scalar_bytes,
            collection_entries: content.max_collection_entries,
        };
        let browser = BrowserPolicy {
            oauth: OAuthLimits {
                authorization_url_bytes: content.max_scalar_bytes,
                callback_bytes: content.max_input_bytes,
                callback_query_entries: content.max_collection_entries,
                form_body_bytes: content.max_input_bytes,
                token_bytes: content.max_scalar_bytes,
                response_nodes: content.max_nodes,
                response_scalar_bytes: content.max_scalar_bytes,
            },
            request_timeout: timeout,
            login_timeout: duration(config.login_timeout_ms, false)?,
            session_lifetime: duration(config.session_lifetime_ms, false)?,
            refresh_margin: duration(config.refresh_margin_ms, true)?,
            allow_loopback_http: config.allow_loopback_http,
        };
        let network = NetworkLimits {
            request_body_bytes: content.max_input_bytes,
            response_body_bytes: content.max_input_bytes,
            url_bytes: content.max_scalar_bytes,
            header_bytes: content.max_input_bytes,
            header_count: content.max_collection_entries,
            max_in_flight: usize::try_from(hub.limit(ResourceSetting::TransportInflight).value)
                .map_err(io::Error::other)?,
            max_idle_per_host: 1,
            idle_timeout: Duration::from_secs(30),
            max_certificates: 1,
            max_certificate_bytes: content.max_input_bytes,
        };
        let verifier = VerifierLimits {
            token_bytes: content.max_scalar_bytes,
            json,
            max_keys: content.max_collection_entries,
            metadata_ttl: Duration::from_secs(300),
            key_ttl: Duration::from_secs(300),
            unknown_key_cooldown: Duration::from_secs(1),
        };
        original.check()?;
        Ok(Self {
            config,
            browser,
            task,
            conversation_artifacts: hub.artifacts(),
            network,
            verifier,
        })
    }
}

/// The installation's Broker as web sign-in knows it. Configuring, updating or removing the
/// Broker changes it; signing the installation in or out and token refreshes do not.
#[derive(Clone, PartialEq, Eq)]
struct BrokerKey {
    name: String,
    revision: u64,
}

/// The web sign-in of one Broker: its sessions and the routes that serve them.
#[derive(Clone)]
struct WebSignIn {
    key: BrokerKey,
    browser: BrowserAuth,
    backend: Arc<BrokerProjectAccess>,
    /// Empty until the Source server serves (`ForegroundTasks::router`).
    router: Router,
}

/// Web sign-in for the installation's Broker. It follows the provider on the running daemon:
/// when the Broker changes, the new Broker's sign-in replaces the old one, whose browser
/// sessions and MCP tokens are refused from then on; without a Broker there is none and the
/// UI is the local one.
pub(crate) struct ForegroundTasks {
    ui_url: String,
    /// The browser origin web sign-in redirects back to.
    origin: String,
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    address: SocketAddr,
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    executable: std::path::PathBuf,
    auth: Arc<DaemonAuth>,
    tasks: TaskServer,
    captured: ForegroundTaskConfig,
    stop: CancellationToken,
    web: WebAccessSlot,
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    sources: std::sync::OnceLock<crate::source_server::SourceServer>,
    current: Arc<RwLock<Option<WebSignIn>>>,
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    conversation_limits: graphit_ai::knowledge_conversation::ConversationLimits,
}
impl ForegroundTasks {
    /// Starts with the web sign-in of the Broker configured now; an invalid one fails the start.
    pub(crate) fn new(
        auth: Arc<DaemonAuth>,
        tasks: TaskServer,
        captured: ForegroundTaskConfig,
        address: SocketAddr,
        stop: CancellationToken,
        web: WebAccessSlot,
        original: &SnapshotContext,
    ) -> io::Result<Self> {
        original.check()?;
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        let conversation_limits = graphit_ai::knowledge_conversation::ConversationLimits {
            artifacts: captured.conversation_artifacts,
            record_bytes: NonZeroUsize::new(captured.task.content.max_input_bytes)
                .ok_or_else(|| invalid("conversation input limit"))?,
            field_bytes: NonZeroUsize::new(captured.task.content.max_scalar_bytes)
                .ok_or_else(|| invalid("conversation scalar limit"))?,
            sources: NonZeroUsize::new(captured.task.content.max_collection_entries)
                .ok_or_else(|| invalid("conversation sources limit"))?,
            list_records: NonZeroUsize::new(captured.task.content.max_collection_entries)
                .ok_or_else(|| invalid("conversation list limit"))?,
        };
        let origin = captured
            .config
            .public_origin
            .clone()
            .unwrap_or_else(|| format!("http://{address}"));
        let ui_url = url::Url::parse(&origin)
            .map_err(io::Error::other)?
            .join(crate::foreground_ui::ENTRY)
            .map_err(io::Error::other)?
            .to_string();
        let this = Self {
            ui_url,
            origin,
            #[cfg(any(target_os = "linux", target_os = "macos", windows))]
            address,
            #[cfg(any(target_os = "linux", target_os = "macos", windows))]
            executable: std::env::current_exe()?,
            auth,
            tasks,
            captured,
            stop,
            web,
            #[cfg(any(target_os = "linux", target_os = "macos", windows))]
            sources: std::sync::OnceLock::new(),
            current: Arc::default(),
            #[cfg(any(target_os = "linux", target_os = "macos", windows))]
            conversation_limits,
        };
        let (_, selected) = this.select();
        selected?;
        original.check()?;
        Ok(this)
    }

    /// The web sign-in of `record`, the installation's Broker, and its web MCP access.
    fn sign_in(&self, record: &ProviderRecord) -> io::Result<(WebSignIn, WebAccess)> {
        let ProviderKind::Broker(service) = &record.config().kind else {
            return Err(invalid("web sign-in requires a Broker provider"));
        };
        let config = &self.captured.config;
        let resource = service
            .mcp_resource
            .as_deref()
            .filter(|resource| !resource.trim().is_empty());
        if config.knowledge_conversations && resource.is_none() {
            return Err(invalid(
                "task.browser conversations require a configured Broker MCP resource",
            ));
        }
        let network = || ClientPolicy {
            origin: &service.endpoint,
            allow_loopback_http: config.allow_loopback_http,
            proxy: None,
            additional_roots: &[],
        };
        let verifier = Arc::new(
            BrokerVerifier::new(
                BrokerPolicy {
                    endpoint: &service.endpoint,
                    mcp_resource: service.mcp_resource.as_deref(),
                    provider_revision: record.revision(),
                    network: network(),
                },
                self.captured.network,
                self.captured.verifier,
            )
            .map_err(io::Error::other)?,
        );
        let project_endpoint = url::Url::parse(&service.endpoint)
            .and_then(|endpoint| endpoint.join("/v1/project/access/authorize"))
            .map_err(io::Error::other)?;
        let backend = Arc::new(
            BrokerProjectAccess::new(
                ProjectAccessPolicy {
                    endpoint: project_endpoint.as_str(),
                    network: network(),
                },
                self.captured.network,
            )
            .map_err(io::Error::other)?,
        );
        let name = record.name().to_owned();
        let providers = vec![(name.clone(), Arc::clone(&verifier))];
        let mcp_oauth = resource
            .map(|resource| {
                self.web.oauth(
                    resource,
                    &service.endpoint,
                    Arc::clone(&verifier),
                    &name,
                    Arc::clone(&backend),
                )
            })
            .transpose()?;
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        let conversations = config.knowledge_conversations.then(|| {
            Arc::new(crate::knowledge_conversation::ConversationAccess {
                providers: providers.clone(),
                backend: Arc::clone(&backend),
                limits: self.conversation_limits,
            })
        });
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        let conversations = None;
        let browser = BrowserAuth::new(
            providers,
            &self.origin,
            self.captured.browser,
            self.stop.child_token(),
        )?;
        let mut web = WebSignIn {
            key: BrokerKey {
                name,
                revision: record.revision(),
            },
            browser,
            backend,
            router: Router::new(),
        };
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        if let Some(sources) = self.sources.get() {
            web.router = self.web_router(&web, sources.clone());
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        {
            web.router = self.web_router(&web);
        }
        Ok((
            web,
            WebAccess {
                mcp_oauth,
                conversations,
            },
        ))
    }

    /// Select the web sign-in of the Broker configured now, when it is not the current one,
    /// and publish its web MCP access. A Broker whose sign-in cannot be built leaves no web
    /// sign-in. Returns the replaced sign-in, which the caller shuts down.
    fn select(&self) -> (Option<BrowserAuth>, io::Result<()>) {
        if self.stop.is_cancelled() {
            return (None, Ok(()));
        }
        let snapshot = match self.auth.issuer().store().load() {
            Ok(snapshot) => snapshot,
            Err(error) => return (None, Err(io::Error::other(error))),
        };
        let broker = snapshot.document().broker();
        let key = broker.map(|record| BrokerKey {
            name: record.name().to_owned(),
            revision: record.revision(),
        });
        let mut current = self.current.write().unwrap_or_else(PoisonError::into_inner);
        if current.as_ref().map(|web| &web.key) == key.as_ref() {
            return (None, Ok(()));
        }
        let (next, access, result) = match broker.map(|record| self.sign_in(record)) {
            Some(Ok((web, access))) => (Some(web), access, Ok(())),
            Some(Err(error)) => (None, WebAccess::default(), Err(error)),
            None => (None, WebAccess::default(), Ok(())),
        };
        let replaced = std::mem::replace(&mut *current, next).map(|web| web.browser);
        let result = result.and(self.web.publish(access));
        (replaced, result)
    }

    /// Follow a provider change on the running daemon (see [`Self::select`]), then end the
    /// replaced Broker's sessions and sign-ins.
    pub(crate) async fn follow_provider(&self) -> io::Result<()> {
        let (replaced, selected) = self.select();
        let ended = match replaced {
            Some(browser) => browser.shutdown().await,
            None => Ok(()),
        };
        selected.and(ended)
    }

    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    fn web_router(&self, web: &WebSignIn, sources: crate::source_server::SourceServer) -> Router {
        web.browser
            .task_router(
                self.tasks.clone(),
                Arc::clone(&web.backend),
                Some(sources.clone()),
            )
            .merge(web.browser.daemon_router(sources.clone()))
            .merge(web.browser.now_router(sources.clone()))
            .merge(
                web.browser
                    .ast_router(sources.clone(), Arc::clone(&web.backend)),
            )
            .merge(web.browser.live_execution_router(
                self.tasks.clone(),
                Arc::clone(&web.backend),
                self.address,
                self.executable.clone(),
                Some(sources),
            ))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    fn web_router(&self, web: &WebSignIn) -> Router {
        web.browser
            .task_router(self.tasks.clone(), Arc::clone(&web.backend))
    }

    /// Whether a Broker's web sign-in is served now.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn web_sign_in(&self) -> bool {
        self.current
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }
    pub(crate) fn ui_url(&self) -> &str {
        &self.ui_url
    }
    /// The UI pages, and the current Broker's web sign-in routes behind them.
    pub(crate) fn router(
        &self,
        #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
        sources: crate::source_server::SourceServer,
    ) -> Router {
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        {
            let _ = self.sources.set(sources.clone());
            if let Some(web) = self
                .current
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .as_mut()
            {
                web.router = self.web_router(web, sources);
            }
        }
        let current = Arc::clone(&self.current);
        let routes = tower::service_fn(move |request: axum::extract::Request| {
            let router = current
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .map(|web| web.router.clone());
            async move {
                Ok::<_, std::convert::Infallible>(match router {
                    Some(router) => match router.oneshot(request).await {
                        Ok(response) => response,
                        Err(never) => match never {},
                    },
                    None => StatusCode::NOT_FOUND.into_response(),
                })
            }
        });
        crate::foreground_ui::router().fallback_service(routes)
    }
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    pub(crate) fn attach_project_configuration(
        &self,
        configuration: (
            graphit_core::project_paths::InstallationPaths,
            Arc<crate::source_server::project_hook::HookPolicy>,
        ),
    ) -> io::Result<()> {
        self.tasks.attach_project_configuration(configuration)
    }
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    pub(crate) fn attach_memory_model(
        &self,
        resources: Option<Arc<crate::foreground_memory_jobs::MemoryJobResources>>,
    ) -> io::Result<()> {
        self.tasks.attach_memory_model(resources)
    }
    pub(crate) async fn shutdown(&self) -> io::Result<()> {
        let current = self
            .current
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        match current {
            Some(web) => web.browser.shutdown().await,
            None => Ok(()),
        }
    }
}
#[cfg(test)]
mod tests;

#[cfg(test)]
mod conversation_optin_tests {
    use super::*;
    #[test]
    fn conversation_optin_is_false_unless_literal_bool_true() {
        let base = serde_json::json!({"public_origin":"https://graphit.example"});
        assert!(
            !serde_json::from_value::<BrowserConfig>(base.clone())
                .unwrap()
                .knowledge_conversations
        );
        for value in [serde_json::json!(false), serde_json::json!(true)] {
            let mut input = base.clone();
            input["knowledge_conversations"] = value.clone();
            assert_eq!(
                serde_json::from_value::<BrowserConfig>(input)
                    .unwrap()
                    .knowledge_conversations,
                value.as_bool().unwrap()
            );
        }
        for value in [
            serde_json::json!(null),
            serde_json::json!("true"),
            serde_json::json!(1),
            serde_json::json!([]),
        ] {
            let mut input = base.clone();
            input["knowledge_conversations"] = value;
            assert!(serde_json::from_value::<BrowserConfig>(input).is_err());
        }
    }
}
