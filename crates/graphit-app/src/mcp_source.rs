//! SDK stdio proxy for the authenticated Source service catalog.
mod failure;
mod stdio;
use crate::ast_source::connect_source;
use failure::ForwardFailure;
use graphit_core::{file_lock::Cancellation, project_paths::InstallationPaths};
use graphit_hub::{native::ContentLimits, policy::RequestContext};
use rmcp::{
    ErrorData, RoleServer, ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ErrorCode,
        ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
    },
    service::RequestContext as Incoming,
};
use std::{
    io,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
pub use stdio::stdout as stdio_stdout;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{Mutex, oneshot},
    task::JoinSet,
};
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

struct State {
    installation: InstallationPaths,
    client: reqwest::Client,
    content: ContentLimits,
    timeout: Duration,
    current: Option<(PathBuf, Option<String>)>,
    bound_version: Option<String>,
    catalog: Vec<Tool>,
    stop: CancellationToken,
    jobs: Mutex<JoinSet<()>>,
}
/// Transport pools and schema are shared; credentials and cancellation belong to each call.
#[derive(Clone)]
pub struct SourceProxy(Arc<State>);
impl SourceProxy {
    pub async fn new(
        installation: InstallationPaths,
        address: SocketAddr,
        client: reqwest::Client,
        policy: (ContentLimits, Duration),
        current: Option<(&Path, Option<&str>)>,
        original: &RequestContext<'_>,
    ) -> io::Result<Self> {
        // These launcher inputs only deny Root access; RoleProxy authenticates Roles.
        if [
            "GRAPHIT_ROLE_BEARER",
            "GRAPHIT_ROLE_REFERENCE",
            "GRAPHIT_ROLE_SELECTION",
        ]
        .iter()
        .any(|key| std::env::var_os(key).is_some())
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Root MCP is unavailable in a managed-role transport context",
            ));
        }
        let (content, timeout) = policy;
        let deadline = original.snapshot().required_deadline()?;
        if timeout.is_zero() || Instant::now().checked_add(timeout).is_none() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let current = current
            .map(|(root, version)| {
                root.to_str().ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "Source project root is not UTF-8",
                    )
                })?;
                Ok::<_, io::Error>((root.to_path_buf(), version.map(str::to_owned)))
            })
            .transpose()?;
        let remote = connect_source(&installation, address, &client, original, ()).await?;
        let tools = tokio::select! {
            result=remote.peer().list_all_tools()=>result.map_err(io::Error::other),
            ()=original.cancellation().cancelled()=>Err(io::ErrorKind::Interrupted.into()),
            ()=tokio::time::sleep_until(deadline.into())=>Err(io::ErrorKind::TimedOut.into()),
        };
        remote.cancel().await.map_err(io::Error::other)?;
        original.snapshot().check()?;
        let tools = tools?;
        let bound_version = match &current {
            Some((root, None)) => {
                Some(crate::cli_catalog::checkout_version(&installation, root, original).await?)
            }
            Some((_, Some(version))) => Some(version.clone()),
            None => None,
        };
        Ok(Self(Arc::new(State {
            installation,
            client,
            content,
            timeout,
            current,
            bound_version,
            catalog: tools,
            stop: CancellationToken::new(),
            jobs: Mutex::new(JoinSet::new()),
        })))
    }
    /// The SDK owns framing and negotiation; EOF cancels outgoing calls and joins owners.
    pub async fn serve_stream<R, W>(&self, read: R, write: W) -> io::Result<()>
    where
        R: AsyncRead + Send + Unpin + 'static,
        W: AsyncWrite + Send + Unpin + 'static,
    {
        let service = self
            .clone()
            .serve_with_ct((read, write), self.0.stop.child_token())
            .await
            .map_err(io::Error::other)?;
        let result = service.waiting().await.map_err(io::Error::other);
        self.shutdown().await?;
        result.map(|_| ())
    }
    pub async fn shutdown(&self) -> io::Result<()> {
        self.0.stop.cancel();
        let mut jobs = self.0.jobs.lock().await;
        let mut failed = false;
        while let Some(result) = jobs.join_next().await {
            failed |= result.is_err();
        }
        if failed {
            Err(io::Error::other("Source proxy worker failed"))
        } else {
            Ok(())
        }
    }

    // The launch checkout selects `project` when the call names none; never an authority claim.
    fn select_catalog_call(
        &self,
        mut call: CallToolRequestParams,
        tool: &Tool,
    ) -> Result<CallToolRequestParams, ErrorData> {
        let Some((root, explicit)) = &self.0.current else {
            return Ok(call);
        };
        if !tool
            .input_schema
            .get("properties")
            .and_then(serde_json::Value::as_object)
            .is_some_and(|properties| properties.contains_key("project"))
        {
            return Ok(call);
        }
        let arguments = call.arguments.get_or_insert_with(Default::default);
        if arguments.contains_key("project")
            || arguments.get("scope").and_then(serde_json::Value::as_str) == Some("user")
        {
            return Ok(call);
        }
        let root = root.to_str().expect("validated Unicode root");
        // An explicit launch version pins every call. Otherwise Task records and installed
        // Hub files follow the checkout's version, and other reads use the daemon's
        // retained selection for this root.
        let pinned = tool.name.starts_with("graphit_task_") || tool.name == "graphit_hub_read";
        let version = explicit
            .as_ref()
            .or(self.0.bound_version.as_ref().filter(|_| pinned));
        let project = match version {
            Some(version) => format!("{root}@{version}"),
            None => root.to_owned(),
        };
        arguments.insert("project".into(), serde_json::Value::String(project));
        Ok(call)
    }

    async fn call_remote(
        &self,
        call: CallToolRequestParams,
        context: Incoming<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let timing_started = Instant::now();
        let timing_span = tracing::debug_span!(
            target: "graphit_app::mcp_source::timing",
            "source_proxy_call"
        );
        let deadline = Instant::now()
            .checked_add(self.0.timeout)
            .ok_or_else(|| ErrorData::internal_error("invalid forwarding deadline", None))?;
        let cancel = Cancellation::default();
        let _guard = CancelOnDrop(cancel.clone());
        let (send, receive) = oneshot::channel();
        let mut jobs = tokio::select! {
            jobs = self.0.jobs.lock() => jobs,
            () = context.ct.cancelled() => return Ok(CallToolResult::error(vec![ContentBlock::text("Source forwarding cancelled")]).into()),
            () = self.0.stop.cancelled() => return Ok(CallToolResult::error(vec![ContentBlock::text("Source proxy stopped")]).into()),
            () = tokio::time::sleep_until(deadline.into()) => return Ok(CallToolResult::error(vec![ContentBlock::text("Source forwarding deadline")]).into()),
        };
        while jobs.try_join_next().is_some() {}
        if self.0.stop.is_cancelled() || context.ct.is_cancelled() {
            return Ok(
                CallToolResult::error(vec![ContentBlock::text("Source proxy stopped")]).into(),
            );
        }
        let owner = Arc::clone(&self.0);
        let worker_cancel = cancel.clone();
        let incoming = context.ct.clone();
        let worker_span = timing_span.clone();
        jobs.spawn(async move {
            let result = async {
                let original = RequestContext::new(owner.content, &worker_cancel, deadline)
                    .map_err(|error| ForwardFailure::new("original", io::Error::other(error)))?;
                let address = crate::source_entry::address(&owner.installation, &original).await;
                // Preparation includes the existing jobs queue and discovery.
                tracing::debug!(
                    target: "graphit_app::mcp_source::timing",
                    phase = "prepare",
                    elapsed_us = timing_started.elapsed().as_micros() as u64,
                    await_ok = address.is_ok(),
                    "Source proxy phase"
                );
                let address = address.map_err(|error| ForwardFailure::new("discovery", error))?;
                let connect_started = Instant::now();
                let remote = connect_source(&owner.installation, address, &owner.client, &original, ())
                    .await;
                tracing::debug!(
                    target: "graphit_app::mcp_source::timing",
                    phase = "connect",
                    elapsed_us = connect_started.elapsed().as_micros() as u64,
                    await_ok = remote.is_ok(),
                    "Source proxy phase"
                );
                let remote = remote.map_err(|error| ForwardFailure::new("connect", error))?;
                let rpc_started = Instant::now();
                let result = tokio::select! {
                    value = remote.peer().call_tool(call) => value.map_err(io::Error::other),
                    () = incoming.cancelled() => { worker_cancel.cancel(); Err(io::ErrorKind::Interrupted.into()) },
                    () = worker_cancel.cancelled() => Err(io::ErrorKind::Interrupted.into()),
                    () = owner.stop.cancelled() => { worker_cancel.cancel(); Err(io::ErrorKind::Interrupted.into()) },
                    () = tokio::time::sleep_until(deadline.into()) => Err(io::ErrorKind::TimedOut.into()),
                };
                let rpc_elapsed = rpc_started.elapsed();
                // Always join SDK cleanup, retaining a call failure if cleanup also fails.
                let cleanup_started = Instant::now();
                let cleanup = remote.cancel().await.map(|_| ()).map_err(io::Error::other);
                let cleanup_elapsed = cleanup_started.elapsed();
                let valid = original.check();
                tracing::debug!(
                    target: "graphit_app::mcp_source::timing",
                    phase = "rpc",
                    elapsed_us = rpc_elapsed.as_micros() as u64,
                    await_ok = result.is_ok(),
                    "Source proxy phase"
                );
                tracing::debug!(
                    target: "graphit_app::mcp_source::timing",
                    phase = "cleanup",
                    elapsed_us = cleanup_elapsed.as_micros() as u64,
                    await_ok = cleanup.is_ok(),
                    "Source proxy phase"
                );
                ForwardFailure::finish(result, cleanup, valid)
            }.await;
            let _ = send.send(result);
        }.instrument(worker_span));
        drop(jobs);
        let result = tokio::select! {
            result = receive => result.map_err(|_| ErrorData::internal_error("Source proxy worker failed", None))?,
            () = context.ct.cancelled() => Err(ForwardFailure::new("forward", io::ErrorKind::Interrupted.into())),
            () = self.0.stop.cancelled() => Err(ForwardFailure::new("forward", io::ErrorKind::Interrupted.into())),
            () = tokio::time::sleep_until(deadline.into()) => Err(ForwardFailure::new("forward", io::ErrorKind::TimedOut.into())),
        };
        let current = !context.ct.is_cancelled()
            && !self.0.stop.is_cancelled()
            && !cancel.is_cancelled()
            && Instant::now() < deadline;
        tracing::debug!(
            target: "graphit_app::mcp_source::timing",
            parent: &timing_span,
            phase = "total",
            elapsed_us = timing_started.elapsed().as_micros() as u64,
            forward_ok = result.is_ok(),
            current,
            "Source proxy phase"
        );
        Ok(match result {
            Ok(value) if current => value,
            Ok(_) => CallToolResult::error(vec![ContentBlock::text("Source forwarding cancelled")]),
            Err(error) => {
                // Receiving a finished job can race the same terminal signals as a success.
                // An RPC rejection is deliverable only while this transport is still current.
                let error = if !current && error.protocol_error().is_some() {
                    error.terminal(if Instant::now() >= deadline {
                        io::ErrorKind::TimedOut
                    } else {
                        io::ErrorKind::Interrupted
                    })
                } else {
                    error
                };
                if let Some(protocol) = error.protocol_error() {
                    return Err(protocol);
                }
                CallToolResult::error(vec![ContentBlock::text(error.message())])
            }
        }
        .into())
    }
}
struct CancelOnDrop(Cancellation);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

impl ServerHandler for SourceProxy {
    fn get_info(&self) -> ServerConfig {
        let info = ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_prompts()
                .build(),
        );
        match crate::host_install::mcp_instructions(self.0.installation.brand()) {
            Ok(text) => info.with_instructions(text),
            Err(_) => info,
        }
    }
    async fn list_prompts(
        &self,
        _: Option<rmcp::model::PaginatedRequestParams>,
        _: Incoming<RoleServer>,
    ) -> Result<rmcp::model::ListPromptsResult, ErrorData> {
        Ok(rmcp::model::ListPromptsResult::with_all_items(
            crate::feature_prompts::list(),
        ))
    }
    async fn get_prompt(
        &self,
        request: rmcp::model::GetPromptRequestParams,
        _: Incoming<RoleServer>,
    ) -> Result<rmcp::model::GetPromptResponse, ErrorData> {
        crate::feature_prompts::get(&request).map(Into::into)
    }
    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.0
            .catalog
            .iter()
            .find(|tool| tool.name == name)
            .cloned()
    }
    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: Incoming<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(self.0.catalog.clone()))
    }
    async fn call_tool(
        &self,
        call: CallToolRequestParams,
        context: Incoming<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let Some(tool) = self.0.catalog.iter().find(|tool| tool.name == call.name) else {
            return Err(ErrorData::new(
                ErrorCode::METHOD_NOT_FOUND,
                "unknown tool",
                None,
            ));
        };
        let call = self.select_catalog_call(call, tool)?;
        self.call_remote(call, context).await
    }
}
/// Run the native child's Web-bound MCP transport without Runtime credentials.
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
pub async fn serve_live_user_stdio(
    limits: graphit_hub::native::ContentLimits,
    timeout: std::time::Duration,
    cancellation: &graphit_core::file_lock::Cancellation,
) -> std::io::Result<()> {
    let proxy = crate::live_agent_tools::stdio::LiveMcpProxy::from_environment(limits, timeout)?;
    let serve = proxy
        .clone()
        .serve_stream(tokio::io::stdin(), stdio_stdout());
    tokio::pin!(serve);
    tokio::select! {
        result = &mut serve => result,
        () = cancellation.cancelled() => {
            proxy.request_stop();
            serve.await
        }
    }
}
