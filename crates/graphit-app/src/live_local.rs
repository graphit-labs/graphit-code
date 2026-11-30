//! Live search over the daemon's own projects, for local (non-Broker) daemons.
//!
//! A session runs an installed agent CLI once per question. The agent's only tools are the
//! read-only entries of the Graphit catalogue (AST, Knowledge, Memory, Task reads), reached
//! through `graphit mcp` with this installation's runtime key; its built-in tools are off.
//! Transcripts use the Live wire shapes (`knowledge_live::wire`) and live in daemon memory:
//! a restart ends every session.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]

use crate::cli_launch_policy::CliLaunchPolicy;
use crate::knowledge_live::{
    ArtifactSelection, Event, EventData, FailureCode, ProjectSelection, Replay, ReplayCursor,
    SendRequest, Session, SessionState, TurnOutcome, generation, timestamp,
};
use graphit_ai::{
    cli_claude::Claude,
    cli_claude_wire::ClaudeEventData,
    cli_stream::{StreamLimits, StreamReason, StreamSink, run_stream},
    cli_stream_wire::StreamEvent,
};
use graphit_core::{file_io::SnapshotContext, file_lock::Cancellation};
use graphit_hub::NativeBinding;
use graphit_process::{Request, SinkFailure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    io,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{sync::watch, task::JoinSet};

/// An agent CLI Live can drive, with the models it offers. Models are the CLI's own names.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Agent {
    pub binding: NativeBinding,
    pub models: Vec<&'static str>,
    pub default_model: &'static str,
}
/// Agent CLIs with a Live adapter. Claude Code accepts these aliases for its current models.
const AGENTS: [(NativeBinding, &[&str]); 1] =
    [(NativeBinding::Claude, &["sonnet", "opus", "haiku"])];

/// A local project a session may search.
#[derive(Clone, Debug)]
pub(crate) struct Source {
    pub id: String,
    pub version: String,
    pub name: String,
    pub dir: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreateRequest {
    pub request_id: String,
    pub sources: Vec<ProjectSelection>,
    pub binding: NativeBinding,
    pub model: String,
    pub title: Option<String>,
    pub prompt: String,
}

/// How a turn starts the agent and reaches the catalogue.
#[derive(Clone)]
pub(crate) struct Launcher {
    /// Explicit programs (tests); otherwise each binding's executable is found on PATH.
    pub programs: Vec<(NativeBinding, PathBuf)>,
    /// `graphit` itself, run by the agent as its MCP server.
    pub graphit: PathBuf,
    /// Environment the MCP server needs to find this daemon (the installation directory).
    pub server_environment: Vec<(String, String)>,
    pub turn_timeout: Duration,
    /// Whether meaning (semantic) search works on this machine; the agent is told when not.
    pub semantic: Arc<dyn Fn() -> bool + Send + Sync>,
}
impl Launcher {
    fn program(&self, binding: NativeBinding) -> Option<PathBuf> {
        if let Some((_, path)) = self.programs.iter().find(|(b, _)| *b == binding) {
            return Some(path.clone());
        }
        if !self.programs.is_empty() {
            return None;
        }
        let program = match binding {
            NativeBinding::Claude => {
                graphit_ai::cli_provider::CliCompletionProvider::Claude.executable()
            }
            _ => return None,
        };
        which::which(program).ok()
    }
}

fn lock(
    entry: &Mutex<LocalSession>,
) -> Result<std::sync::MutexGuard<'_, LocalSession>, LiveLocalError> {
    entry.lock().map_err(|_| LiveLocalError::Io)
}

struct LocalSession {
    session: Session,
    sources: Vec<Source>,
    events: Vec<Event>,
    native: Option<String>,
    active: Option<Cancellation>,
    changed: watch::Sender<()>,
}
impl LocalSession {
    fn push(&mut self, turn: Option<&str>, data: EventData) {
        let sequence = self.session.cursor.sequence + 1;
        self.session.cursor.sequence = sequence;
        if let EventData::State { state } = &data {
            self.session.state = *state;
        }
        self.session.updated_at = timestamp();
        self.events.push(Event {
            sequence,
            turn_id: turn.map(str::to_owned),
            data,
        });
        self.changed.send_replace(());
    }
}

#[derive(Debug)]
pub(crate) enum LiveLocalError {
    NotFound,
    Invalid,
    Busy,
    Closed,
    NoAgent,
    Io,
}
impl LiveLocalError {
    pub(crate) fn code(&self) -> &'static str {
        match self {
            Self::NotFound => "live_session_not_found",
            Self::Invalid => "invalid_arguments",
            Self::Busy => "live_session_busy",
            Self::Closed => "live_session_closed",
            Self::NoAgent => "live_agent_unavailable",
            Self::Io => "unavailable",
        }
    }
}

/// The sessions of one daemon. Turns run on owned tasks that end with the daemon.
#[derive(Clone)]
pub(crate) struct LiveLocal(Arc<Inner>);
struct Inner {
    launcher: Launcher,
    sessions: Mutex<BTreeMap<String, Arc<Mutex<LocalSession>>>>,
    jobs: Mutex<JoinSet<()>>,
}
impl LiveLocal {
    pub fn new(launcher: Launcher) -> Self {
        Self(Arc::new(Inner {
            launcher,
            sessions: Mutex::default(),
            jobs: Mutex::new(JoinSet::new()),
        }))
    }
    /// The agent CLIs found on this machine that Live can drive.
    pub fn agents(&self) -> Vec<Agent> {
        AGENTS
            .iter()
            .filter(|(binding, _)| self.0.launcher.program(*binding).is_some())
            .map(|(binding, models)| Agent {
                binding: *binding,
                models: models.to_vec(),
                default_model: models[0],
            })
            .collect()
    }
    fn session(&self, id: &str) -> Result<Arc<Mutex<LocalSession>>, LiveLocalError> {
        self.0
            .sessions
            .lock()
            .map_err(|_| LiveLocalError::Io)?
            .get(id)
            .cloned()
            .ok_or(LiveLocalError::NotFound)
    }
    /// Start a session and its first turn. `resolve` maps a selection to a local project.
    pub fn create(
        &self,
        request: CreateRequest,
        resolve: impl Fn(&ProjectSelection) -> Option<Source>,
    ) -> Result<Session, LiveLocalError> {
        let valid = |text: &str, max: usize| !text.trim().is_empty() && text.len() <= max;
        let models = AGENTS
            .iter()
            .find(|(binding, _)| *binding == request.binding)
            .map(|(_, models)| *models)
            .ok_or(LiveLocalError::NoAgent)?;
        if !valid(&request.request_id, 128)
            || !valid(&request.prompt, 64 * 1024)
            || request.sources.is_empty()
            || request.sources.len() > 16
            || !models.contains(&request.model.as_str())
            || request.title.as_deref().is_some_and(|t| !valid(t, 512))
        {
            return Err(LiveLocalError::Invalid);
        }
        if self.0.launcher.program(request.binding).is_none() {
            return Err(LiveLocalError::NoAgent);
        }
        let sources = request
            .sources
            .iter()
            .map(&resolve)
            .collect::<Option<Vec<_>>>()
            .ok_or(LiveLocalError::Invalid)?;
        let mut sessions = self.0.sessions.lock().map_err(|_| LiveLocalError::Io)?;
        if let Some(existing) = sessions.get(&request.request_id) {
            // A repeated create is answered with the session it made.
            return Ok(existing
                .lock()
                .map_err(|_| LiveLocalError::Io)?
                .session
                .clone());
        }
        let now = timestamp();
        let session = Session {
            id: request.request_id.clone(),
            project: request.sources[0].clone(),
            binding: request.binding,
            agent: ArtifactSelection {
                source: "local".into(),
                project_id: None,
                instance_id: None,
                project_kind: None,
                artifact_type: "agent".into(),
                id: "graphit-live".into(),
                version: "1".into(),
            },
            artifacts: sources
                .iter()
                .map(|source| ArtifactSelection {
                    source: "local".into(),
                    project_id: Some(source.id.clone()),
                    instance_id: None,
                    project_kind: None,
                    artifact_type: "project".into(),
                    id: source.name.clone(),
                    version: source.version.clone(),
                })
                .collect(),
            title: request.title.clone(),
            model: request.model.clone(),
            state: SessionState::Ready,
            cursor: ReplayCursor {
                generation: generation().map_err(|_| LiveLocalError::Io)?,
                sequence: 0,
            },
            created_at: now.clone(),
            updated_at: now,
        };
        let (changed, _) = watch::channel(());
        let entry = Arc::new(Mutex::new(LocalSession {
            session,
            sources,
            events: Vec::new(),
            native: None,
            active: None,
            changed,
        }));
        sessions.insert(request.request_id.clone(), Arc::clone(&entry));
        drop(sessions);
        self.start_turn(
            &entry,
            SendRequest {
                turn_id: request.request_id,
                text: request.prompt,
            },
        )
    }
    /// Ask a follow-up question in the same agent conversation.
    pub fn send(&self, id: &str, input: SendRequest) -> Result<Session, LiveLocalError> {
        if input.turn_id.is_empty()
            || input.turn_id.len() > 128
            || input.text.trim().is_empty()
            || input.text.len() > 64 * 1024
        {
            return Err(LiveLocalError::Invalid);
        }
        let entry = self.session(id)?;
        self.start_turn(&entry, input)
    }
    fn start_turn(
        &self,
        entry: &Arc<Mutex<LocalSession>>,
        input: SendRequest,
    ) -> Result<Session, LiveLocalError> {
        let cancellation = Cancellation::default();
        let (session, sources, native) = {
            let mut state = lock(entry)?;
            if state.session.state == SessionState::Closed {
                return Err(LiveLocalError::Closed);
            }
            if state
                .events
                .iter()
                .any(|e| e.turn_id.as_deref() == Some(input.turn_id.as_str()))
            {
                // The same turn again (a retried request) changes nothing.
                return Ok(state.session.clone());
            }
            if state.active.is_some() {
                return Err(LiveLocalError::Busy);
            }
            state.active = Some(cancellation.clone());
            state.push(
                Some(&input.turn_id),
                EventData::State {
                    state: SessionState::Running,
                },
            );
            state.push(
                Some(&input.turn_id),
                EventData::Prompt {
                    text: input.text.clone(),
                },
            );
            (
                state.session.clone(),
                state.sources.clone(),
                state.native.clone(),
            )
        };
        let launcher = self.0.launcher.clone();
        let task = Arc::clone(entry);
        let turn = input.turn_id.clone();
        let work = async move {
            let (outcome, error, native) = run_turn(
                &launcher,
                &task,
                &session,
                &sources,
                native,
                &input,
                cancellation.clone(),
            )
            .await;
            if let Ok(mut state) = task.lock() {
                if native.is_some() {
                    state.native = native;
                }
                if let Some(code) = error {
                    state.push(Some(&turn), EventData::Error { code });
                }
                state.push(
                    Some(&turn),
                    EventData::TurnDone {
                        outcome,
                        joined: true,
                        clean: true,
                    },
                );
                state.active = None;
                let next = if state.session.state == SessionState::Closed {
                    SessionState::Closed
                } else {
                    SessionState::Ready
                };
                state.push(Some(&turn), EventData::State { state: next });
            }
        };
        let mut jobs = self.0.jobs.lock().map_err(|_| LiveLocalError::Io)?;
        while jobs.try_join_next().is_some() {}
        jobs.spawn(work);
        Ok(lock(entry)?.session.clone())
    }
    pub fn list(&self) -> Vec<Session> {
        let sessions = match self.0.sessions.lock() {
            Ok(sessions) => sessions.values().cloned().collect::<Vec<_>>(),
            Err(_) => return Vec::new(),
        };
        let mut list: Vec<Session> = sessions
            .iter()
            .filter_map(|s| s.lock().ok().map(|s| s.session.clone()))
            .collect();
        list.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        list
    }
    /// The session and its events after `after` (all when absent), with a change signal.
    pub fn observe(
        &self,
        id: &str,
        after: u64,
    ) -> Result<(Replay, watch::Receiver<()>), LiveLocalError> {
        let entry = self.session(id)?;
        let state = entry.lock().map_err(|_| LiveLocalError::Io)?;
        let events = state
            .events
            .iter()
            .filter(|e| e.sequence > after)
            .cloned()
            .collect();
        Ok((
            Replay {
                session: state.session.clone(),
                events,
            },
            state.changed.subscribe(),
        ))
    }
    /// Stop the running turn, if any. The agent process is ended; the session stays open.
    pub fn cancel(&self, id: &str) -> Result<Session, LiveLocalError> {
        let entry = self.session(id)?;
        let state = entry.lock().map_err(|_| LiveLocalError::Io)?;
        if let Some(active) = &state.active {
            active.cancel();
        }
        Ok(state.session.clone())
    }
    /// End the session: a running turn is cancelled and no more questions are accepted.
    pub fn close(&self, id: &str) -> Result<Session, LiveLocalError> {
        let entry = self.session(id)?;
        let mut state = entry.lock().map_err(|_| LiveLocalError::Io)?;
        if let Some(active) = &state.active {
            active.cancel();
        }
        if state.session.state != SessionState::Closed {
            state.push(
                None,
                EventData::State {
                    state: SessionState::Closed,
                },
            );
        }
        Ok(state.session.clone())
    }
}

/// The read-only catalogue tools the agent may call, as the agent CLI names them.
fn allowed_tools() -> Vec<String> {
    let brand = graphit_core::brand::Brand::default();
    crate::agent_catalog::surface(crate::agent_catalog::Surface::Root)
        .filter(|entry| entry.read_only)
        .map(|entry| format!("mcp__graphit__{}", entry.tool(&brand).name))
        .collect()
}

/// What the agent is told: the systems it may read, how the modules fit together, and how to
/// cite sources so the UI can link them.
pub(crate) fn instructions(sources: &[Source], semantic: bool) -> String {
    let mut text = String::from(
        "You answer questions about one or more software systems the user works on. Use only the \
         graphit tools; they are read-only. Each system is a project; pass its project id as the \
         `project` argument of every call. The systems you may read:\n",
    );
    for source in sources {
        text.push_str(&format!(
            "- {} (project id {}, version {})\n",
            source.name, source.id, source.version
        ));
    }
    text.push_str(
        "\nEvery system has the same modules, and good answers combine them:\n\
         - Code (ast_*): search symbols, read source, follow callers and callees, run graph queries.\n\
         - Knowledge (knowledge_*): the project's documentation pages.\n\
         - Memory (memory_*): decisions, conventions and corrections agents and people saved; \
           `scope: user` reads the user's personal memories.\n\
         - Tasks and sessions (task_*): the work that changed the code, with progress, notes and \
           next steps; references link records to each other.\n\
         For example: find the code, then the decision in Memory or Knowledge that explains it, \
         then the task or session that changed it. Compare systems when the question spans them.\n\n\
         Cite every source as a markdown link with these targets, so the reader can open it:\n\
         - a symbol: [name](graphit:symbol/<project id>/<entity_key>)\n\
         - a file line: [path:line](graphit:file/<project id>/<path>#L<line>)\n\
         - a doc page: [title](graphit:doc/<project id>/<slug>)\n\
         - a memory: [title](graphit:memory/<project id>/<memory id>), or graphit:memory/user/<id>\n\
         - a task or session: [title](graphit:task/<project id>/<id>) or graphit:session/<project id>/<id>\n\
         Answer concisely; say so when the systems do not contain the answer.",
    );
    if !semantic {
        text.push_str(
            "\nNo embedding model is installed: search with `mode: fts` (names and words);              meaning search (semantic or hybrid) is unavailable.",
        );
    }
    text
}

fn request(
    launcher: &Launcher,
    program: PathBuf,
    session: &Session,
    sources: &[Source],
    native: Option<&str>,
    prompt: &str,
) -> io::Result<Request> {
    let server = json!({"mcpServers":{"graphit":{
        "command": launcher.graphit,
        "args": ["mcp"],
        "env": launcher.server_environment.iter().cloned().collect::<BTreeMap<_,_>>(),
    }}});
    let mut args: Vec<OsString> = [
        "--print",
        "--output-format",
        "stream-json",
        "--verbose",
        "--strict-mcp-config",
        "--mcp-config",
    ]
    .map(OsString::from)
    .to_vec();
    args.push(server.to_string().into());
    // No built-in tools (files, shell, web): the catalogue is the only source.
    args.extend(["--tools", ""].map(OsString::from));
    args.push("--allowedTools".into());
    args.push(allowed_tools().join(",").into());
    args.extend(["--model".into(), session.model.clone().into()]);
    args.extend([
        "--append-system-prompt".into(),
        OsString::from(instructions(sources, (launcher.semantic)())),
    ]);
    if let Some(native) = native {
        args.extend(["--resume".into(), native.into()]);
    }
    let policy = CliLaunchPolicy::capture();
    Ok(Request {
        program,
        args,
        cwd: sources
            .first()
            .map(|s| s.dir.clone())
            .ok_or(io::ErrorKind::InvalidInput)?,
        environment: std::env::vars_os().collect(),
        stdin: Some(zeroize::Zeroizing::new(prompt.as_bytes().to_vec())),
        limits: policy.process,
    })
}

async fn run_turn(
    launcher: &Launcher,
    entry: &Arc<Mutex<LocalSession>>,
    session: &Session,
    sources: &[Source],
    native: Option<String>,
    input: &SendRequest,
    cancellation: Cancellation,
) -> (TurnOutcome, Option<FailureCode>, Option<String>) {
    let failed = |code| (TurnOutcome::Failed, Some(code), None);
    let Some(program) = launcher.program(session.binding) else {
        return failed(FailureCode::Unavailable);
    };
    let request = match request(
        launcher,
        program,
        session,
        sources,
        native.as_deref(),
        &input.text,
    ) {
        Ok(request) => request,
        Err(_) => return failed(FailureCode::InvalidContext),
    };
    let original = Arc::new(SnapshotContext::new(
        Instant::now() + launcher.turn_timeout,
        cancellation.clone(),
    ));
    let policy = CliLaunchPolicy::capture();
    let limits = StreamLimits {
        wire: policy.wire,
        stdout_bytes: policy.process.stdout_bytes,
        stderr_bytes: policy.process.stderr_bytes,
        frames: 65536,
        response_bytes: policy.completion.max_response_bytes,
    };
    let mut sink = Transcript {
        entry: Arc::clone(entry),
        turn: input.turn_id.clone(),
    };
    let result = run_stream::<Claude, _>(&original, request, limits, &mut sink).await;
    let (receipt, reason) = match &result {
        Ok(receipt) => (receipt, None),
        Err(failure) => (failure.receipt(), Some(failure.reason())),
    };
    let native = receipt.observed_init().map(|init| init.session_id.clone());
    if cancellation.is_cancelled() {
        return (TurnOutcome::Cancelled, None, native);
    }
    let error = reason.map(|reason| match reason {
        StreamReason::Context(io::ErrorKind::TimedOut) => FailureCode::Deadline,
        StreamReason::Context(io::ErrorKind::Interrupted) => FailureCode::Cancelled,
        StreamReason::StdoutLimit
        | StreamReason::StderrLimit
        | StreamReason::FrameLimit
        | StreamReason::ResponseLimit => FailureCode::Limit,
        _ => FailureCode::Native,
    });
    let outcome = if error.is_some() {
        TurnOutcome::Failed
    } else {
        TurnOutcome::Completed
    };
    (outcome, error, native)
}

/// Copies the agent's messages into the session as they arrive.
struct Transcript {
    entry: Arc<Mutex<LocalSession>>,
    turn: String,
}
impl Transcript {
    fn record(&self, data: Vec<EventData>) -> Result<(), SinkFailure> {
        let mut state = self.entry.lock().map_err(|_| SinkFailure::ConsumerFailed)?;
        for item in data {
            state.push(Some(&self.turn), item);
        }
        Ok(())
    }
}
impl StreamSink<Claude> for Transcript {
    async fn push<'a, 'e>(
        &'a mut self,
        event: &'a StreamEvent<'e, ClaudeEventData<'e>>,
        original: &'a SnapshotContext,
    ) -> Result<(), SinkFailure> {
        original.check().map_err(|_| SinkFailure::ConsumerFailed)?;
        let message = match &event.data {
            ClaudeEventData::Assistant(m) | ClaudeEventData::User(m)
                if m.parent_tool_use_id.is_none() =>
            {
                m.message.get()
            }
            _ => return Ok(()),
        };
        let message: Value =
            serde_json::from_str(message).map_err(|_| SinkFailure::ConsumerFailed)?;
        self.record(transcript_events(&message))
    }
}

/// Live events for one agent message: text, thinking, tool calls and their results.
fn transcript_events(message: &Value) -> Vec<EventData> {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    message["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|block| match block["type"].as_str()? {
            "text" if !text(&block["text"]).trim().is_empty() => Some(EventData::Text {
                text: text(&block["text"]),
            }),
            "thinking" if !text(&block["thinking"]).trim().is_empty() => {
                Some(EventData::Thinking {
                    text: text(&block["thinking"]),
                })
            }
            "tool_use" => {
                let name = text(&block["name"]);
                Some(EventData::ToolUse {
                    tool_call_id: text(&block["id"]),
                    title: name
                        .strip_prefix("mcp__graphit__")
                        .unwrap_or(&name)
                        .to_owned(),
                    name: Some(name),
                    input: block["input"].clone(),
                })
            }
            "tool_result" => Some(EventData::ToolResult {
                tool_call_id: text(&block["tool_use_id"]),
                output: block["content"].clone(),
                is_error: block["is_error"].as_bool().unwrap_or(false),
            }),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests;
