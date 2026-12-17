//! Native JSONL drivers: Claude Code stream-json (also Amp), `codex exec --json` and Pi.
use super::{Access, Error, Event, Launch, Outcome, Sink, prefaced};
use graphit_core::file_io::SnapshotContext;
use graphit_hub::{NativeBinding, agents::Protocol};
use graphit_process::{Chunk, IncrementalSink, Reason, Request, Retention, SinkFailure, Stream};
use secrecy::zeroize::Zeroizing;
use serde_json::Value;
use std::{ffi::OsString, io};

/// The longest JSON line accepted from an agent.
const LINE_BYTES: usize = 16 * 1024 * 1024;
/// Prompts passed as an argument (Pi) stay under the per-argument limit of Linux.
const ARGUMENT_BYTES: usize = 120 * 1024;

/// Built-in tools a read-only Claude Code run keeps.
const CLAUDE_READ_TOOLS: &str = "Read,Grep,Glob";

/// The command line, and the prompt on stdin when the agent reads it there.
pub(super) fn command(
    protocol: Protocol,
    launch: &Launch,
    prompt: &str,
) -> Result<(Vec<OsString>, Option<String>), Error> {
    let driver = &launch.binding.spec().driver;
    let mut args: Vec<OsString> = driver.trust.iter().map(OsString::from).collect();
    let mut push = |items: &[&str]| args.extend(items.iter().map(OsString::from));
    match (protocol, launch.binding) {
        (Protocol::ClaudeStream, NativeBinding::Amp) => {
            if let Some(id) = &launch.resume {
                push(&["threads", "continue", id.as_str()]);
            }
            push(driver.argv);
            if let Some(model) = &launch.model {
                push(&["--model", model.as_str()]);
            }
            if let Some(mcp) = &launch.mcp {
                let config = serde_json::json!({ "graphit": mcp.json() });
                push(&["--mcp-config", &config.to_string()]);
            }
            // Amp runs its tools without approval and documents no read-only switch: the
            // job instructions keep read-only runs read-only.
            Ok((args, Some(prefaced(launch, prompt))))
        }
        (Protocol::ClaudeStream, _) => {
            push(driver.argv);
            if let Some(model) = &launch.model {
                push(&["--model", model.as_str()]);
            }
            if let Some(id) = &launch.resume {
                push(&["--resume", id.as_str()]);
            }
            if let Some(agent) = &launch.agent {
                push(&["--agent", agent.as_str()]);
            }
            if let Some(instructions) = &launch.instructions {
                push(&["--append-system-prompt", instructions.as_str()]);
            }
            if let Some(mcp) = &launch.mcp {
                let config = serde_json::json!({ "mcpServers": { "graphit": mcp.json() } });
                push(&["--mcp-config", &config.to_string()]);
            }
            let graphit = match &launch.tools {
                Some(tools) => tools
                    .iter()
                    .map(|tool| format!("mcp__graphit__{tool}"))
                    .collect::<Vec<_>>()
                    .join(","),
                None => "mcp__graphit".to_owned(),
            };
            // `-p` denies what needs approval unless a mode or allowlist approves it.
            match launch.access {
                Access::ReadOnly => {
                    push(&["--strict-mcp-config", "--permission-mode", "dontAsk"]);
                    push(&["--tools", CLAUDE_READ_TOOLS]);
                    push(&["--allowedTools", &format!("{CLAUDE_READ_TOOLS},{graphit}")]);
                    if launch.isolated {
                        // Claude's own environment holds the key the run uses.
                        push(&["--disallowedTools", "Read(//proc/**)"]);
                    }
                }
                Access::Write => {
                    push(&["--permission-mode", "acceptEdits"]);
                    push(&["--allowedTools", graphit.as_str()]);
                }
            }
            Ok((args, Some(prompt.to_owned())))
        }
        (Protocol::CodexJson, _) => {
            push(driver.argv);
            push(&[
                "--sandbox",
                match launch.access {
                    Access::ReadOnly => "read-only",
                    Access::Write => "workspace-write",
                },
            ]);
            if let Some(model) = &launch.model {
                push(&["--model", model.as_str()]);
            }
            if let Some(instructions) = &launch.instructions {
                push(&[
                    "-c",
                    &format!("developer_instructions={}", toml_string(instructions)),
                ]);
            }
            if let Some(mcp) = &launch.mcp {
                for (key, value) in codex_mcp(mcp) {
                    push(&["-c", &format!("mcp_servers.graphit.{key}={value}")]);
                }
            }
            if let Some(id) = &launch.resume {
                push(&["resume", id.as_str()]);
            }
            push(&["-"]);
            Ok((args, Some(prompt.to_owned())))
        }
        (Protocol::PiJson, _) => {
            // Pi reads `.pi/mcp.json` only in an approved project; it has no MCP flag.
            push(&["--approve"]);
            push(driver.argv);
            if let Some(model) = &launch.model {
                push(&["--model", model.as_str()]);
            }
            if let Some(id) = &launch.resume {
                push(&["--session", id.as_str()]);
            }
            if launch.access == Access::ReadOnly {
                push(&["--exclude-tools", "bash,edit,write"]);
            }
            let prompt = prefaced(launch, prompt);
            if prompt.len() > ARGUMENT_BYTES {
                return Err(Error::Limit);
            }
            push(&[prompt.as_str()]);
            Ok((args, None))
        }
        (Protocol::Acp, _) => Err(Error::Unsupported("ACP is not a JSONL protocol")),
    }
}

/// A TOML basic string; JSON string escapes are valid TOML escapes.
fn toml_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_default()
}
fn codex_mcp(mcp: &super::McpServer) -> Vec<(&'static str, String)> {
    let args = mcp
        .args
        .iter()
        .map(|arg| toml_string(arg))
        .collect::<Vec<_>>()
        .join(",");
    let env = mcp
        .env
        .iter()
        .map(|(name, value)| format!("{}={}", toml_string(name), toml_string(value)))
        .collect::<Vec<_>>()
        .join(",");
    vec![
        ("command", toml_string(&mcp.command.to_string_lossy())),
        ("args", format!("[{args}]")),
        ("env", format!("{{{env}}}")),
    ]
}

pub(super) async fn run(
    protocol: Protocol,
    launch: &Launch,
    prompt: &str,
    original: &SnapshotContext,
    sink: &mut impl Sink,
) -> Result<Outcome, Error> {
    let (args, stdin) = command(protocol, launch, prompt)?;
    let mut environment = launch.environment.clone();
    for (name, value) in launch.binding.spec().driver.env {
        environment.push(((*name).into(), (*value).into()));
    }
    let request = Request {
        program: launch.program.clone(),
        args,
        cwd: launch.cwd.clone(),
        environment,
        stdin: stdin.map(|text| Zeroizing::new(text.into_bytes())),
        limits: launch.limits,
    };
    let mut lines = Lines {
        decoder: Decoder::new(protocol),
        sink,
        buffer: Vec::new(),
        stderr: Vec::new(),
        failure: None,
    };
    let result = graphit_process::run_isolated(
        request,
        super::isolation(launch.binding, launch.isolated),
        Retention::None,
        &mut lines,
        original,
    )
    .await;
    if let Some(error) = lines.failure.take() {
        return Err(error);
    }
    let status = match result {
        Ok(outcome) => outcome.status,
        Err(failure) => {
            return Err(match failure.reason {
                Reason::Cancelled => Error::Cancelled,
                Reason::TimedOut => Error::TimedOut,
                Reason::OutputLimit(_) => Error::Limit,
                Reason::Io(graphit_process::Stage::Spawn, kind) => {
                    Error::Spawn(io::Error::new(kind, "spawn failed"))
                }
                _ => Error::Agent(stderr_tail(&lines.stderr, &failure.to_string())),
            });
        }
    };
    let tail = std::mem::take(&mut lines.buffer);
    lines.line(&tail).await?;
    let decoder = lines.decoder;
    if let Some(message) = decoder.error {
        return Err(Error::Agent(message));
    }
    // A Codex turn ends with `turn.completed`; without it the turn was cut short.
    if protocol == Protocol::CodexJson && !decoder.completed {
        return Err(Error::Agent(stderr_tail(
            &lines.stderr,
            "the turn ended without completing",
        )));
    }
    if !status.success() {
        return Err(Error::Agent(stderr_tail(
            &lines.stderr,
            &format!("exited with {status}"),
        )));
    }
    let answer = decoder.result.unwrap_or(decoder.text);
    if answer.trim().is_empty() {
        return Err(Error::Agent("the agent returned no answer".into()));
    }
    Ok(Outcome {
        session: decoder.session,
        answer,
    })
}

fn stderr_tail(stderr: &[u8], fallback: &str) -> String {
    let text = String::from_utf8_lossy(stderr);
    let text = text.trim();
    if text.is_empty() {
        fallback.to_owned()
    } else {
        text.to_owned()
    }
}

struct Lines<'s, S> {
    decoder: Decoder,
    sink: &'s mut S,
    buffer: Vec<u8>,
    stderr: Vec<u8>,
    failure: Option<Error>,
}
impl<S: Sink> Lines<'_, S> {
    async fn line(&mut self, line: &[u8]) -> Result<(), Error> {
        let line = line.trim_ascii();
        if line.is_empty() {
            return Ok(());
        }
        // Agents may print a banner or a warning on stdout; only JSON lines are events.
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            return Ok(());
        };
        for event in self.decoder.decode(&value) {
            self.sink.event(event).await.map_err(Error::Sink)?;
        }
        Ok(())
    }
}
impl<S: Sink> IncrementalSink for Lines<'_, S> {
    async fn push<'a>(
        &'a mut self,
        chunk: Chunk<'a>,
        _: &'a SnapshotContext,
    ) -> Result<(), SinkFailure> {
        if chunk.stream() == Stream::Stderr {
            // Keep the last few KiB for the failure message.
            self.stderr.extend_from_slice(chunk.bytes());
            let excess = self.stderr.len().saturating_sub(4096);
            self.stderr.drain(..excess);
            return Ok(());
        }
        self.buffer.extend_from_slice(chunk.bytes());
        while let Some(end) = self.buffer.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buffer.drain(..=end).collect();
            if let Err(error) = self.line(&line).await {
                self.failure = Some(error);
                return Err(SinkFailure::ConsumerFailed);
            }
        }
        if self.buffer.len() > LINE_BYTES {
            self.failure = Some(Error::Limit);
            return Err(SinkFailure::ConsumerFailed);
        }
        Ok(())
    }
}

/// Turns one protocol's JSON lines into events and keeps the answer.
pub(super) struct Decoder {
    protocol: Protocol,
    pub session: Option<String>,
    /// Streamed text (Pi deltas, Claude text blocks, Codex's last message).
    pub text: String,
    /// The final answer when the protocol reports one (Claude `result`).
    pub result: Option<String>,
    pub error: Option<String>,
    /// Codex reported `turn.completed`.
    pub completed: bool,
}
impl Decoder {
    pub(super) fn new(protocol: Protocol) -> Self {
        Self {
            protocol,
            session: None,
            text: String::new(),
            result: None,
            error: None,
            completed: false,
        }
    }
    fn session(&mut self, id: Option<&str>) -> Option<Event> {
        let id = id.filter(|id| !id.is_empty())?;
        if self.session.as_deref() == Some(id) {
            return None;
        }
        self.session = Some(id.to_owned());
        Some(Event::Session { id: id.to_owned() })
    }
    pub(super) fn decode(&mut self, value: &Value) -> Vec<Event> {
        match self.protocol {
            Protocol::ClaudeStream => self.claude(value),
            Protocol::CodexJson => self.codex(value),
            Protocol::PiJson => self.pi(value),
            Protocol::Acp => Vec::new(),
        }
    }

    fn claude(&mut self, value: &Value) -> Vec<Event> {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        let mut events: Vec<Event> = self
            .session(value["session_id"].as_str())
            .into_iter()
            .collect();
        match value["type"].as_str() {
            // Subagent traffic carries its parent tool call; only the main thread is shown.
            Some("assistant" | "user") if value["parent_tool_use_id"].is_null() => {
                for block in value["message"]["content"].as_array().into_iter().flatten() {
                    match block["type"].as_str() {
                        Some("text") if !text(&block["text"]).trim().is_empty() => {
                            let chunk = text(&block["text"]);
                            if !self.text.is_empty() {
                                self.text.push_str("\n\n");
                            }
                            self.text.push_str(&chunk);
                            events.push(Event::Text { text: chunk });
                        }
                        Some("thinking") if !text(&block["thinking"]).trim().is_empty() => {
                            events.push(Event::Thinking {
                                text: text(&block["thinking"]),
                            });
                        }
                        Some("tool_use") => {
                            let name = text(&block["name"]);
                            events.push(Event::ToolCall {
                                id: text(&block["id"]),
                                title: name
                                    .strip_prefix("mcp__graphit__")
                                    .unwrap_or(&name)
                                    .to_owned(),
                                input: block["input"].clone(),
                            });
                        }
                        Some("tool_result") => events.push(Event::ToolResult {
                            id: text(&block["tool_use_id"]),
                            output: block["content"].clone(),
                            is_error: block["is_error"].as_bool().unwrap_or(false),
                        }),
                        _ => {}
                    }
                }
            }
            Some("result") => {
                let result = value["result"].as_str().map(str::to_owned);
                if value["is_error"].as_bool().unwrap_or(false)
                    || value["subtype"].as_str().is_some_and(|s| s != "success")
                {
                    self.error = Some(
                        result
                            .or_else(|| value["subtype"].as_str().map(str::to_owned))
                            .unwrap_or_else(|| "error".into()),
                    );
                } else {
                    self.result = result;
                }
            }
            _ => {}
        }
        events
    }

    fn codex(&mut self, value: &Value) -> Vec<Event> {
        let item = &value["item"];
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        let id = text(&item["id"]);
        match (value["type"].as_str(), item["type"].as_str()) {
            (Some("thread.started"), _) => self
                .session(value["thread_id"].as_str())
                .into_iter()
                .collect(),
            (Some("item.completed"), Some("agent_message")) => {
                // The last agent message is the answer.
                self.text = text(&item["text"]);
                vec![Event::Text {
                    text: self.text.clone(),
                }]
            }
            (Some("item.completed"), Some("reasoning")) => vec![Event::Thinking {
                text: text(&item["text"]),
            }],
            (Some("item.started"), Some("mcp_tool_call")) => vec![Event::ToolCall {
                id,
                title: text(&item["tool"]),
                input: item["arguments"].clone(),
            }],
            (Some("item.completed"), Some("mcp_tool_call")) => vec![Event::ToolResult {
                id,
                is_error: !item["error"].is_null() || item["status"] == "failed",
                output: if item["error"].is_null() {
                    item["result"].clone()
                } else {
                    item["error"].clone()
                },
            }],
            (Some("item.started"), Some("command_execution")) => vec![Event::ToolCall {
                id,
                title: text(&item["command"]),
                input: Value::Null,
            }],
            (Some("item.completed"), Some("command_execution")) => vec![Event::ToolResult {
                id,
                is_error: item["exit_code"].as_i64().is_some_and(|code| code != 0),
                output: item["aggregated_output"].clone(),
            }],
            (Some("turn.completed"), _) => {
                // Codex also reports each reconnection as an `error` before it recovers.
                self.completed = true;
                self.error = None;
                Vec::new()
            }
            (Some("turn.failed"), _) => {
                self.error = Some(text(&value["error"]["message"]));
                Vec::new()
            }
            (Some("error"), _) => {
                self.error = Some(text(&value["message"]));
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn pi(&mut self, value: &Value) -> Vec<Event> {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        match value["type"].as_str() {
            Some("session") => self.session(value["id"].as_str()).into_iter().collect(),
            Some("message_update") => {
                let update = &value["assistantMessageEvent"];
                match update["type"].as_str() {
                    Some("text_delta") => {
                        let delta = text(&update["delta"]);
                        self.text.push_str(&delta);
                        vec![Event::Text { text: delta }]
                    }
                    Some("thinking_delta") => vec![Event::Thinking {
                        text: text(&update["delta"]),
                    }],
                    _ => Vec::new(),
                }
            }
            Some("tool_execution_start") => vec![Event::ToolCall {
                id: text(&value["toolCallId"]),
                title: text(&value["toolName"]),
                input: value["args"].clone(),
            }],
            Some("tool_execution_end") => vec![Event::ToolResult {
                id: text(&value["toolCallId"]),
                output: value["result"].clone(),
                is_error: value["isError"].as_bool().unwrap_or(false),
            }],
            Some("message_end")
                if value["message"]["stopReason"] == "error"
                    || value["message"]["stopReason"] == "aborted" =>
            {
                self.error = Some(
                    value["message"]["errorMessage"]
                        .as_str()
                        .unwrap_or("the agent stopped")
                        .to_owned(),
                );
                Vec::new()
            }
            _ => Vec::new(),
        }
    }
}
