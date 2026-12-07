//! Runtime-authenticated administration on the daemon's existing listener.
use axum::{
    Router,
    extract::{DefaultBodyLimit, State as AxumState},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use graphit_auth::{Permission, authorize};
use graphit_core::{file_lock::Cancellation, project_paths::InstallationPaths};
use graphit_daemon::auth_startup::DaemonAuth;
use graphit_hub::{native::ContentLimits, policy::RequestContext};
use serde::{Deserialize, Serialize};
use std::{
    io,
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

pub const ROUTE: &str = "/admin/daemon";
#[derive(Clone, Copy)]
pub(crate) struct StopAcknowledgement {
    pub(crate) deadline: Instant,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Status,
    Stop,
    OpenUi,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Running,
    Stopping,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub pid: u32,
    pub state: State,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ui_url: Option<String>,
    /// Problems the daemon keeps serving through, such as a rejected Broker inventory publish.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<String>,
    /// The automatic download of the local provider's models, while that provider is active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_models: Option<Box<serde_json::Value>>,
    /// The default agent a daemon started from the configuration read; the CLI restarts the
    /// daemon when the configuration names another one since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

/// The default agent this process's daemon read from the configuration, set once by the CLI
/// before it starts serving. An embedded daemon has none, and its status names no agent.
static CONFIGURED_AGENT: std::sync::OnceLock<graphit_hub::NativeBinding> =
    std::sync::OnceLock::new();

/// Record the agent the daemon of this process read from the configuration.
pub fn report_configured_agent(agent: graphit_hub::NativeBinding) {
    let _ = CONFIGURED_AGENT.set(agent);
}

impl Reply {
    pub(crate) fn status(stop: &CancellationToken) -> Self {
        Self {
            pid: std::process::id(),
            state: if stop.is_cancelled() {
                State::Stopping
            } else {
                State::Running
            },
            ui_url: None,
            problems: Vec::new(),
            local_models: None,
            agent: CONFIGURED_AGENT
                .get()
                .map(|agent| agent.as_str().to_owned()),
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Command {
    operation: Operation,
    #[serde(skip_serializing_if = "Option::is_none")]
    expected_pid: Option<std::num::NonZeroU32>,
}

/// Where `graphit ui` opens: the web UI while a Broker is configured, else the local UI.
#[derive(Default)]
pub(crate) struct UiUrls {
    pub broker: Option<String>,
    pub local: Option<String>,
}

struct Shared {
    auth: Arc<DaemonAuth>,
    content: ContentLimits,
    timeout: Duration,
    stop: CancellationToken,
    ui_url: UiUrls,
    indices: Option<Arc<crate::index_control::IndexControl>>,
}

/// `indices` carries what status reports beyond the process: the local models' download.
pub(crate) fn router(
    auth: Arc<DaemonAuth>,
    content: ContentLimits,
    timeout: Duration,
    stop: CancellationToken,
    ui_url: UiUrls,
    indices: Option<Arc<crate::index_control::IndexControl>>,
) -> Router {
    Router::new()
        .route(ROUTE, post(command))
        .layer(DefaultBodyLimit::max(content.max_input_bytes))
        .with_state(Arc::new(Shared {
            auth,
            content,
            timeout,
            stop,
            ui_url,
            indices,
        }))
}

async fn command(
    AxumState(server): AxumState<Arc<Shared>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    // Browser and project authorization never confer daemon administration.
    if headers.contains_key(header::ORIGIN)
        || headers.get_all("x-graphit-auth-origin").iter().count() != 1
        || headers
            .get("x-graphit-auth-origin")
            .and_then(|v| v.to_str().ok())
            != Some("runtime")
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if headers.get_all(header::AUTHORIZATION).iter().count() != 1 {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(raw) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|raw| {
            !raw.is_empty() && !raw.bytes().any(|b| b.is_ascii_whitespace() || b == b',')
        })
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let credential = Zeroizing::new(raw.to_owned());
    let input = match serde_json::from_slice::<Command>(&body) {
        Ok(input) => input,
        Err(_) => return StatusCode::BAD_REQUEST.into_response(),
    };
    let cancellation = Cancellation::default();
    let Some(deadline) = Instant::now().checked_add(server.timeout) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let original = match RequestContext::new(server.content, &cancellation, deadline) {
        Ok(original) => original,
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    let caller = match server.auth.issuer().authenticate_runtime(&credential) {
        Ok(caller) => caller,
        Err(_) => return StatusCode::UNAUTHORIZED.into_response(),
    };
    if authorize(&caller, Permission::Configure).is_err() {
        return StatusCode::FORBIDDEN.into_response();
    }
    if original.check().is_err() {
        return StatusCode::REQUEST_TIMEOUT.into_response();
    }
    // A target constrains an already authorized operation; it confers no authority.
    if input
        .expected_pid
        .is_some_and(|pid| pid.get() != std::process::id())
    {
        return (
            StatusCode::CONFLICT,
            axum::Json(serde_json::json!({"error":"daemon_process_changed"})),
        )
            .into_response();
    }
    if input.operation == Operation::OpenUi && server.stop.is_cancelled() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let ui_url = if input.operation == Operation::OpenUi {
        // The provider can change while the daemon runs: pick by the one configured now.
        let broker = server
            .auth
            .issuer()
            .store()
            .load()
            .is_ok_and(|snapshot| snapshot.document().broker().is_some());
        let url = if broker {
            &server.ui_url.broker
        } else {
            &server.ui_url.local
        };
        match url {
            Some(url) => Some(url.clone()),
            None => {
                return (
                    StatusCode::CONFLICT,
                    axum::Json(serde_json::json!({"error":"browser_not_configured"})),
                )
                    .into_response();
            }
        }
    } else {
        None
    };
    let mut reply = Reply::status(&server.stop);
    if input.operation == Operation::Stop {
        reply.state = State::Stopping;
    }
    reply.ui_url = ui_url;
    reply.local_models = server
        .indices
        .as_ref()
        .and_then(|indices| indices.local_models.report())
        .map(Box::new);
    match serde_json::to_vec(&reply) {
        Ok(body) if body.len() <= server.content.max_output_bytes => {
            if original.check().is_err()
                || (input.operation == Operation::OpenUi && server.stop.is_cancelled())
            {
                return StatusCode::REQUEST_TIMEOUT.into_response();
            }
            let mut response = ([(header::CONTENT_TYPE, "application/json")], body).into_response();
            if input.operation == Operation::Stop {
                response
                    .extensions_mut()
                    .insert(StopAcknowledgement { deadline });
                server.stop.cancel();
            }
            response
        }
        _ => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// Authenticate the exact discovered loopback listener with the live native key.
/// The caller's deadline and cancellation cover credential reads and all HTTP I/O.
/// The shared native client must disable proxies and redirects so credentials stay
/// on that listener.
pub async fn request(
    installation: &InstallationPaths,
    address: SocketAddr,
    client: &reqwest::Client,
    original: &RequestContext<'_>,
    operation: Operation,
    expected_pid: Option<std::num::NonZeroU32>,
) -> io::Result<Reply> {
    original.check()?;
    let deadline = tokio::time::Instant::from_std(original.snapshot().required_deadline()?);
    if !address.ip().is_loopback() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "daemon listener must be loopback",
        ));
    }
    let headers = crate::ast_source::runtime_headers(installation, original).await?;
    let work = async {
        let mut response = client
            .post(format!("http://{address}{ROUTE}"))
            .headers(headers.into_iter().collect())
            .json(&Command {
                operation,
                expected_pid,
            })
            .send()
            .await
            .map_err(io::Error::other)?;
        let status = response.status();
        // This protocol returns only a PID and state; cap unexpected error bodies too.
        const MAXIMUM_RESPONSE_BYTES: usize = 4096;
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(io::Error::other)? {
            if chunk.len() > MAXIMUM_RESPONSE_BYTES.saturating_sub(body.len()) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "daemon response exceeds request limit",
                ));
            }
            body.extend_from_slice(&chunk);
        }
        original.check()?;
        if !status.is_success() {
            let kind = match status {
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => io::ErrorKind::PermissionDenied,
                StatusCode::BAD_REQUEST => io::ErrorKind::InvalidInput,
                _ => io::ErrorKind::Other,
            };
            return Err(io::Error::new(
                kind,
                format!(
                    "daemon control HTTP {status}: {}",
                    String::from_utf8_lossy(&body)
                ),
            ));
        }
        let reply: Reply = serde_json::from_slice(&body)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        if reply.pid == 0
            || expected_pid.is_some_and(|pid| pid.get() != reply.pid)
            || (operation == Operation::Stop && reply.state != State::Stopping)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid daemon control acknowledgement",
            ));
        }
        if operation == Operation::OpenUi {
            if reply.state != State::Running {
                return Err(io::ErrorKind::NotConnected.into());
            }
            let value = reply
                .ui_url
                .as_deref()
                .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))?;
            validate_ui_url(value)?;
        } else if reply.ui_url.is_some() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(reply)
    };
    let result = tokio::select! {
        result = work => result,
        () = original.cancellation().cancelled() => Err(io::ErrorKind::Interrupted.into()),
        () = tokio::time::sleep_until(deadline) => Err(io::ErrorKind::TimedOut.into()),
    };
    original.check()?;
    result
}

/// Validate only the closed Browser entry URL, never credentials or arbitrary schemes.
pub(crate) fn validate_ui_url(raw: &str) -> io::Result<url::Url> {
    let url = url::Url::parse(raw).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
    let loopback = matches!(url.host_str(), Some("127.0.0.1" | "[::1]" | "::1"));
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != crate::foreground_ui::ENTRY
        || url.host_str().is_none()
        || (url.scheme() != "https" && !(url.scheme() == "http" && loopback))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid Browser entry URL",
        ));
    }
    Ok(url)
}

#[cfg(test)]
mod tests;
