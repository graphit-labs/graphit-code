//! The generic ACP driver: every agent with an ACP stdio server runs through this client.
use super::{Access, Error, Event, Launch, Model, Outcome, Sink, graphit_tool, prefaced};
use agent_client_protocol::{
    Agent, ByteStreams, Client, ConnectionTo,
    schema::{
        ProtocolVersion,
        v1::{
            ContentBlock, EnvVariable, InitializeRequest, LoadSessionRequest, McpServer,
            McpServerStdio, NewSessionRequest, PermissionOptionKind, PromptRequest,
            RequestPermissionOutcome, RequestPermissionRequest, RequestPermissionResponse,
            SelectedPermissionOutcome, SessionConfigKind, SessionConfigOption,
            SessionConfigOptionCategory, SessionConfigSelectOptions, SessionId, SessionModeState,
            SessionNotification, SessionUpdate, SetSessionConfigOptionRequest,
            SetSessionModeRequest, StopReason, TextContent, ToolCallStatus, ToolKind,
        },
    },
};
use graphit_core::file_io::SnapshotContext;
use graphit_hub::NativeBinding;
use graphit_process::{Limits, Piped, Request};
use std::{
    ffi::OsString,
    io,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};
use tokio::{io::AsyncReadExt, sync::mpsc};
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

/// Modes a read-only run picks when the agent offers one, best first. Plan modes are left out:
/// some agents answer them with a plan instead of the answer.
const READ_ONLY_MODES: [&str; 4] = ["ask", "chat", "read-only", "readonly"];

/// The ACP server's arguments: global trust options, then the entry point.
pub(super) fn command(binding: NativeBinding) -> Vec<OsString> {
    let driver = &binding.spec().driver;
    driver
        .trust
        .iter()
        .chain(driver.argv)
        .map(OsString::from)
        .collect()
}

fn spawn(
    binding: NativeBinding,
    program: &Path,
    cwd: &Path,
    environment: &[(OsString, OsString)],
    isolation: graphit_process::Isolation,
    limits: Limits,
) -> Result<Piped, Error> {
    let driver = &binding.spec().driver;
    let mut environment = environment.to_vec();
    for (name, value) in driver.env {
        environment.push(((*name).into(), (*value).into()));
    }
    let request = Request {
        program: program.to_owned(),
        args: command(binding),
        cwd: cwd.to_owned(),
        environment,
        stdin: None,
        limits,
    };
    graphit_process::spawn_piped(&request, isolation)
        .map_err(|failure| Error::Spawn(failure.into()))
}

pub(super) async fn run(
    launch: &Launch,
    prompt: &str,
    original: &SnapshotContext,
    sink: &mut impl Sink,
) -> Result<Outcome, Error> {
    let mut child = spawn(
        launch.binding,
        &launch.program,
        &launch.cwd,
        &launch.environment,
        super::isolation(launch.binding, launch.isolated),
        launch.limits,
    )?;
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(Error::Spawn(io::ErrorKind::BrokenPipe.into()));
    };
    let mut stderr = child.stderr.take();
    let (events, mut received) = mpsc::unbounded_channel();
    let prompting = AtomicBool::new(false);
    let client = Client
        .builder()
        .on_receive_notification(
            async |notification: SessionNotification, _| {
                // Updates replayed by `session/load` are history the caller already has.
                if prompting.load(Ordering::Acquire)
                    && let Some(event) = event(notification.update)
                {
                    let _ = events.send(event);
                }
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_request(
            async |request: RequestPermissionRequest, responder, _| {
                responder.respond(permission(launch, &request))
            },
            agent_client_protocol::on_receive_request!(),
        )
        .connect_with(
            ByteStreams::new(stdin.compat_write(), stdout.compat()),
            async |connection: ConnectionTo<Agent>| {
                session(launch, prompt, &events, &prompting, connection).await
            },
        );
    // Boxed so it is dropped (closing the pipes) before the process is stopped.
    let mut client = Box::pin(client);
    let mut tail = Vec::new();
    let mut scratch = [0u8; 4096];
    let deadline = async {
        match original.deadline() {
            Some(deadline) => tokio::time::sleep_until(deadline.into()).await,
            None => std::future::pending().await,
        }
    };
    let mut deadline = std::pin::pin!(deadline);
    let mut outcome = Outcome::default();
    let result = loop {
        tokio::select! {
            biased;
            () = original.cancellation().cancelled() => break Err(Error::Cancelled),
            () = &mut deadline => break Err(Error::TimedOut),
            Some(event) = received.recv() => {
                if let Err(error) = deliver(&mut outcome, sink, event).await {
                    break Err(error);
                }
            }
            read = async { match stderr.as_mut() { Some(pipe) => pipe.read(&mut scratch).await, None => std::future::pending().await } } => {
                match read {
                    Ok(0) | Err(_) => stderr = None,
                    Ok(count) => keep_tail(&mut tail, &scratch[..count]),
                }
            }
            result = &mut client => {
                let mut delivered = Ok(());
                while let Ok(event) = received.try_recv() {
                    delivered = delivered.and(deliver(&mut outcome, sink, event).await);
                }
                break delivered.and(result.map_err(|error| failure(&error, &tail)));
            }
        }
    };
    drop(client);
    child.terminate().await;
    let stop = result?;
    match stop {
        StopReason::EndTurn if outcome.answer.trim().is_empty() => {
            Err(Error::Agent("the agent returned no answer".into()))
        }
        StopReason::EndTurn => Ok(outcome),
        StopReason::Cancelled => Err(Error::Cancelled),
        other => Err(Error::Agent(format!("the turn stopped: {other:?}"))),
    }
}

async fn deliver(outcome: &mut Outcome, sink: &mut impl Sink, event: Event) -> Result<(), Error> {
    match &event {
        Event::Session { id } => outcome.session = Some(id.clone()),
        Event::Text { text } => outcome.answer.push_str(text),
        _ => {}
    }
    sink.event(event).await.map_err(Error::Sink)
}

fn keep_tail(tail: &mut Vec<u8>, bytes: &[u8]) {
    tail.extend_from_slice(bytes);
    let excess = tail.len().saturating_sub(4096);
    tail.drain(..excess);
}

fn failure(error: &agent_client_protocol::Error, stderr: &[u8]) -> Error {
    let stderr = String::from_utf8_lossy(stderr);
    let stderr = stderr.trim();
    if stderr.is_empty() {
        Error::Agent(error.to_string())
    } else {
        Error::Agent(format!("{error}: {stderr}"))
    }
}

fn agent_error(message: impl Into<String>) -> agent_client_protocol::Error {
    agent_client_protocol::Error::new(-32000, message)
}

fn mcp_servers(launch: &Launch) -> Vec<McpServer> {
    launch
        .mcp
        .iter()
        .map(|mcp| {
            McpServer::Stdio(
                McpServerStdio::new("graphit", &mcp.command)
                    .args(mcp.args.clone())
                    .env(
                        mcp.env
                            .iter()
                            .map(|(name, value)| EnvVariable::new(name, value))
                            .collect::<Vec<_>>(),
                    ),
            )
        })
        .collect()
}

/// Initialize, open or load the session, choose model and mode, then prompt.
async fn session(
    launch: &Launch,
    prompt: &str,
    events: &mpsc::UnboundedSender<Event>,
    prompting: &AtomicBool,
    connection: ConnectionTo<Agent>,
) -> Result<StopReason, agent_client_protocol::Error> {
    let initialized = connection
        .send_request(InitializeRequest::new(ProtocolVersion::V1))
        .block_task()
        .await?;
    let (id, modes, options) = match &launch.resume {
        Some(id) => {
            if !initialized.agent_capabilities.load_session {
                return Err(agent_error("this agent cannot resume a session"));
            }
            let id = SessionId::new(id.as_str());
            let loaded = connection
                .send_request(
                    LoadSessionRequest::new(id.clone(), &launch.cwd)
                        .mcp_servers(mcp_servers(launch))
                        .meta(vendor_meta(launch)),
                )
                .block_task()
                .await?;
            (id, loaded.modes, loaded.config_options)
        }
        None => {
            let created = connection
                .send_request(
                    NewSessionRequest::new(&launch.cwd)
                        .mcp_servers(mcp_servers(launch))
                        .meta(vendor_meta(launch)),
                )
                .block_task()
                .await?;
            (created.session_id, created.modes, created.config_options)
        }
    };
    let _ = events.send(Event::Session {
        id: id.0.to_string(),
    });
    let options = options.unwrap_or_default();
    if let Some(model) = &launch.model {
        let option = choice(&options, SessionConfigOptionCategory::Model, "model")
            .ok_or_else(|| agent_error("this agent offers no model choice"))?;
        if !values(option).iter().any(|value| value.id == *model) {
            return Err(agent_error(format!(
                "the agent does not offer the model {model}"
            )));
        }
        connection
            .send_request(SetSessionConfigOptionRequest::new(
                id.clone(),
                option.id.clone(),
                model.as_str(),
            ))
            .block_task()
            .await?;
    }
    // A role or Hub agent the agent offers as a mode runs in that mode; otherwise its text is
    // in the prompt. Read-only runs pick a read-only mode when there is one.
    let mut wanted: Vec<&str> = launch.agent.iter().map(String::as_str).collect();
    if launch.access == Access::ReadOnly {
        wanted.extend(READ_ONLY_MODES);
    }
    let mut profiled = launch.binding == NativeBinding::KiroV3 && launch.agent.is_some();
    if !wanted.is_empty() {
        let selected = select_mode(&connection, &id, modes.as_ref(), &options, &wanted).await?;
        profiled |= selected && launch.agent.is_some();
    }
    // A selected profile or mode carries the role's instructions; otherwise they lead the prompt.
    let prompt = if profiled {
        prompt.to_owned()
    } else {
        prefaced(launch, prompt)
    };
    prompting.store(true, Ordering::Release);
    let response = connection
        .send_request(PromptRequest::new(
            id,
            vec![ContentBlock::Text(TextContent::new(prompt))],
        ))
        .block_task()
        .await?;
    Ok(response.stop_reason)
}

/// Kiro V3 selects the agent profile and model in `_meta.kiro` of `session/new` and
/// `session/load`, Kiro's documented ACP extension; other agents get no vendor metadata.
fn vendor_meta(launch: &Launch) -> Option<agent_client_protocol::schema::v1::Meta> {
    if launch.binding != NativeBinding::KiroV3 {
        return None;
    }
    let mut kiro = serde_json::Map::new();
    if let Some(agent) = &launch.agent {
        kiro.insert("modeId".into(), agent.as_str().into());
    }
    if let Some(model) = &launch.model {
        kiro.insert("modelId".into(), model.as_str().into());
    }
    (!kiro.is_empty()).then(|| {
        let mut meta = serde_json::Map::new();
        meta.insert("kiro".into(), serde_json::Value::Object(kiro));
        meta
    })
}

/// Pick the first wanted mode the agent offers, as a session mode or a mode config option.
async fn select_mode(
    connection: &ConnectionTo<Agent>,
    id: &SessionId,
    modes: Option<&SessionModeState>,
    options: &[SessionConfigOption],
    wanted: &[&str],
) -> Result<bool, agent_client_protocol::Error> {
    if let Some(modes) = modes
        && let Some(mode) = wanted.iter().find_map(|want| {
            modes
                .available_modes
                .iter()
                .find(|mode| mode.id.0.eq_ignore_ascii_case(want))
        })
    {
        if modes.current_mode_id != mode.id {
            connection
                .send_request(SetSessionModeRequest::new(id.clone(), mode.id.clone()))
                .block_task()
                .await?;
        }
        return Ok(true);
    }
    if let Some(option) = choice(options, SessionConfigOptionCategory::Mode, "mode")
        && let Some(value) = wanted.iter().find_map(|want| {
            values(option)
                .into_iter()
                .find(|value| value.id.eq_ignore_ascii_case(want))
        })
    {
        connection
            .send_request(SetSessionConfigOptionRequest::new(
                id.clone(),
                option.id.clone(),
                value.id.as_str(),
            ))
            .block_task()
            .await?;
        return Ok(true);
    }
    Ok(false)
}

/// The select option of a category (or with that id, for agents that leave category out).
fn choice<'a>(
    options: &'a [SessionConfigOption],
    category: SessionConfigOptionCategory,
    id: &str,
) -> Option<&'a SessionConfigOption> {
    options
        .iter()
        .filter(|option| matches!(option.kind, SessionConfigKind::Select(_)))
        .find(|option| option.category.as_ref() == Some(&category) || option.id.0.as_ref() == id)
}

/// The values of a select option, groups flattened.
fn values(option: &SessionConfigOption) -> Vec<Model> {
    let SessionConfigKind::Select(select) = &option.kind else {
        return Vec::new();
    };
    let model = |value: &agent_client_protocol::schema::v1::SessionConfigSelectOption| Model {
        id: value.value.0.to_string(),
        name: value.name.clone(),
    };
    match &select.options {
        SessionConfigSelectOptions::Ungrouped(values) => values.iter().map(model).collect(),
        SessionConfigSelectOptions::Grouped(groups) => groups
            .iter()
            .flat_map(|group| group.options.iter().map(model))
            .collect(),
        _ => Vec::new(),
    }
}

/// Read-only runs allow reads, searches and the run's Graphit tools and refuse the rest.
fn permission(launch: &Launch, request: &RequestPermissionRequest) -> RequestPermissionResponse {
    let fields = &request.tool_call.fields;
    let name = fields
        .name
        .as_deref()
        .or(fields.title.as_deref())
        .unwrap_or_default();
    let allow = match launch.access {
        Access::Write => true,
        Access::ReadOnly => {
            matches!(
                fields.kind,
                Some(ToolKind::Read | ToolKind::Search | ToolKind::Think)
            ) || graphit_tool(launch, name)
        }
    };
    let kinds: &[PermissionOptionKind] = if allow {
        &[
            PermissionOptionKind::AllowOnce,
            PermissionOptionKind::AllowAlways,
        ]
    } else {
        &[
            PermissionOptionKind::RejectOnce,
            PermissionOptionKind::RejectAlways,
        ]
    };
    let option = kinds
        .iter()
        .find_map(|kind| request.options.iter().find(|option| option.kind == *kind));
    RequestPermissionResponse::new(match option {
        Some(option) => RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(
            option.option_id.clone(),
        )),
        None => RequestPermissionOutcome::Cancelled,
    })
}

/// The event an update shows, if any.
fn event(update: SessionUpdate) -> Option<Event> {
    let text = |content: ContentBlock| match content {
        ContentBlock::Text(text) => Some(text.text),
        _ => None,
    };
    match update {
        SessionUpdate::AgentMessageChunk(chunk) => {
            text(chunk.content).map(|text| Event::Text { text })
        }
        SessionUpdate::AgentThoughtChunk(chunk) => {
            text(chunk.content).map(|text| Event::Thinking { text })
        }
        SessionUpdate::ToolCall(call) => Some(Event::ToolCall {
            id: call.tool_call_id.0.to_string(),
            title: call.title,
            input: call.raw_input.unwrap_or_default(),
        }),
        SessionUpdate::ToolCallUpdate(update) => {
            let status = update.fields.status?;
            if !matches!(status, ToolCallStatus::Completed | ToolCallStatus::Failed) {
                return None;
            }
            let output = match (update.fields.raw_output, update.fields.content) {
                (Some(output), _) => output,
                (None, Some(content)) => serde_json::to_value(content).unwrap_or_default(),
                (None, None) => serde_json::Value::Null,
            };
            Some(Event::ToolResult {
                id: update.tool_call_id.0.to_string(),
                output,
                is_error: status == ToolCallStatus::Failed,
            })
        }
        _ => None,
    }
}

/// The models of the agent's `model` config option, from a fresh session in `cwd`.
pub(super) async fn models(
    binding: NativeBinding,
    program: &Path,
    cwd: &Path,
    environment: &[(OsString, OsString)],
    isolation: graphit_process::Isolation,
    limits: Limits,
    original: &SnapshotContext,
) -> io::Result<Vec<Model>> {
    let mut child = spawn(binding, program, cwd, environment, isolation, limits)?;
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(io::ErrorKind::BrokenPipe.into());
    };
    let client = Client.builder().connect_with(
        ByteStreams::new(stdin.compat_write(), stdout.compat()),
        async |connection: ConnectionTo<Agent>| {
            connection
                .send_request(InitializeRequest::new(ProtocolVersion::V1))
                .block_task()
                .await?;
            let created = connection
                .send_request(NewSessionRequest::new(cwd))
                .block_task()
                .await?;
            let options = created.config_options.unwrap_or_default();
            Ok(
                choice(&options, SessionConfigOptionCategory::Model, "model")
                    .map(values)
                    .unwrap_or_default(),
            )
        },
    );
    let deadline = original.deadline();
    let result = tokio::select! {
        biased;
        () = original.cancellation().cancelled() => Err(io::ErrorKind::Interrupted.into()),
        () = async { match deadline { Some(d) => tokio::time::sleep_until(d.into()).await, None => std::future::pending().await } } => Err(io::ErrorKind::TimedOut.into()),
        result = client => result.map_err(|error| io::Error::other(error.to_string())),
    };
    child.terminate().await;
    result
}
