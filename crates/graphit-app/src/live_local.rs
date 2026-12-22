//! Live search over the daemon's own projects, for local (non-Broker) daemons.
//!
//! A session runs the user's default agent once per question, read-only. The agent reaches
//! the Graphit catalogue through `graphit mcp` with this installation's runtime key and may
//! call only its read-only entries (AST, Knowledge, Memory, Task reads); the job text is the
//! `live-search` template it shares with the MCP prompt of that name. Transcripts use the
//! Live wire shapes (`knowledge_live::wire`) and live in daemon memory: a restart ends every
//! session.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]

use crate::agent_service::{AgentAvailability, AgentInfo, Run, Unavailable};
use crate::knowledge_live::{
    ArtifactSelection, Event, EventData, FailureCode, ProjectSelection, Replay, ReplayCursor,
    SendRequest, Session, SessionState, TurnOutcome, generation, timestamp,
};
use graphit_ai::agent::{self, McpServer, Model};
use graphit_core::{file_io::SnapshotContext, file_lock::Cancellation};
use graphit_hub::NativeBinding;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{sync::watch, task::JoinSet};

/// The default agent as Live offers it: whether it can run, and its models.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Agent {
    #[serde(flatten)]
    pub info: AgentInfo,
    pub models: Vec<Model>,
}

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
    /// Hub contexts to read too: installed here (`source: "hub"`), or published on a Broker
    /// provider and read without installing (`source: "published"`, `instance_id` the provider,
    /// `project_id` the producing project).
    #[serde(default)]
    pub contexts: Vec<ArtifactSelection>,
    pub binding: NativeBinding,
    pub model: String,
    pub title: Option<String>,
    pub prompt: String,
}

/// How a turn starts the agent and reaches the catalogue.
#[derive(Clone)]
pub(crate) struct Launcher {
    /// The configured default agent.
    pub binding: NativeBinding,
    /// Its driver, when the daemon captured one.
    pub agent: Option<Arc<AgentAvailability>>,
    /// `graphit mcp` for this installation, run by the agent as its MCP server.
    pub mcp: McpServer,
    pub turn_timeout: Duration,
    /// Whether meaning (semantic) search works on this machine; the agent is told when not.
    pub semantic: Arc<dyn Fn() -> bool + Send + Sync>,
    /// Saves each completed turn as the owner's USER Answer; `None` keeps none.
    pub answers: Option<LocalAnswers>,
}

/// How a local daemon keeps completed turns: as its owner's USER Answers.
#[derive(Clone)]
pub(crate) struct LocalAnswers {
    /// The installation owner, admitted afresh for each save, and the record service's
    /// write limits; `None` when either is unavailable.
    pub caller: Arc<
        dyn Fn(
                &SnapshotContext,
            ) -> Option<(graphit_auth::Principal, crate::live_answers::LiveAnswers)>
            + Send
            + Sync,
    >,
}
impl LocalAnswers {
    async fn save(
        &self,
        session: &Session,
        sources: &[Source],
        input: &SendRequest,
        answer: &str,
    ) -> crate::knowledge_live::AnswerLink {
        let original = Arc::new(SnapshotContext::new(
            Instant::now() + Duration::from_secs(60),
            Cancellation::default(),
        ));
        let Some((caller, recorder)) = (self.caller)(&original) else {
            return crate::knowledge_live::AnswerLink {
                answer_id: None,
                revision: None,
                saved: false,
            };
        };
        let (project_id, project_version) = sources
            .first()
            .map(|source| (source.id.as_str(), source.version.as_str()))
            .unwrap_or_default();
        recorder
            .capture(
                &original,
                &caller,
                crate::live_answers::LiveTurn {
                    session_id: &session.id,
                    turn_id: &input.turn_id,
                    question: &input.text,
                    answer,
                    project_id,
                    project_version,
                    binding: session.binding.as_str(),
                    model: &session.model,
                    artifacts: &session.artifacts,
                },
            )
            .await
    }
}
impl Launcher {
    fn info(&self) -> AgentInfo {
        match &self.agent {
            Some(agent) => agent.info(),
            None => AgentAvailability::Unavailable(Unavailable::NotInstalled(self.binding)).info(),
        }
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
    /// The default agent; `available` says whether Live can run it here.
    pub fn agent(&self) -> AgentInfo {
        self.0.launcher.info()
    }
    /// The default agent with the models it lists (none when it cannot run).
    pub async fn agents(&self) -> Vec<Agent> {
        let info = self.agent();
        let models = match self.0.launcher.agent.as_ref().and_then(|a| a.service()) {
            Some(service) if info.available => {
                let cwd = std::env::temp_dir();
                service.models(&cwd, None).await.unwrap_or_default()
            }
            _ => Vec::new(),
        };
        vec![Agent { info, models }]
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
        // Live runs on the default agent only; nothing switches to another one.
        if request.binding != self.0.launcher.binding || !self.agent().available {
            return Err(LiveLocalError::NoAgent);
        }
        if !valid(&request.request_id, 128)
            || !valid(&request.prompt, 64 * 1024)
            || request.sources.is_empty()
            || request.sources.len() > 16
            || request.model.len() > 256
            || request.contexts.len() > 16
            || !request.contexts.iter().all(valid_context)
            || request.title.as_deref().is_some_and(|t| !valid(t, 512))
        {
            return Err(LiveLocalError::Invalid);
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
                .chain(request.contexts.iter().cloned())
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
            let (outcome, error, native, answer) = run_turn(
                &launcher,
                &task,
                &session,
                &sources,
                native,
                &input,
                cancellation.clone(),
            )
            .await;
            // A completed turn is kept as an Answer before it is reported done.
            let saved = match (&launcher.answers, outcome, answer) {
                (Some(answers), TurnOutcome::Completed, Some(answer)) => {
                    Some(answers.save(&session, &sources, &input, &answer).await)
                }
                _ => None,
            };
            if let Ok(mut state) = task.lock() {
                if native.is_some() {
                    state.native = native;
                }
                if let Some(code) = error {
                    state.push(Some(&turn), EventData::Error { code });
                }
                if let Some(link) = saved {
                    state.push(Some(&turn), link.into());
                }
                crate::usage::record(
                    crate::usage::Category::Web,
                    "live_turn",
                    session.binding.as_str(),
                    crate::usage::Outcome::of_turn(&outcome),
                    Some((
                        session.project.project_id.as_str(),
                        session.project.project_version.as_str(),
                    )),
                    None,
                );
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

/// A Hub context a session may read: a code index or docs set, installed here or published.
fn valid_context(context: &ArtifactSelection) -> bool {
    let text = |value: &str| !value.trim().is_empty() && value.len() <= 512 && !value.contains('@');
    matches!(context.artifact_type.as_str(), "ast" | "knowledge")
        && text(&context.id)
        && !context.version.trim().is_empty()
        && context.version.len() <= 256
        && context.project_kind.is_none()
        && match context.source.as_str() {
            "hub" => context.instance_id.is_none(),
            "published" => {
                context.instance_id.as_deref().is_some_and(text)
                    && context.project_id.as_deref().is_some_and(text)
            }
            _ => false,
        }
}

/// How the agent reads one Hub context through the Graphit tools.
fn context_line(context: &ArtifactSelection) -> String {
    let kind = if context.artifact_type == "ast" {
        "code index"
    } else {
        "docs set"
    };
    let selector = format!("{}@{}", context.id, context.version);
    match (&context.instance_id, &context.project_id) {
        (Some(provider), Some(producer)) if context.source == "published" => format!(
            "{kind} {selector}, published on {provider} (read without installing): pass `project: \"{selector}\"` and `published: {{\"provider\": \"{provider}\", \"producer\": \"{producer}\"}}`"
        ),
        _ => format!("{kind} {selector}, installed here: pass `project: \"{selector}\"`"),
    }
}

/// The `live-search` job text for the CLI agent: the systems it may read, how the modules fit
/// together and how to cite sources so the UI can link them.
pub(crate) fn instructions(
    sources: &[Source],
    contexts: &[ArtifactSelection],
    semantic: bool,
) -> io::Result<String> {
    use graphit_runtime::{
        instructions::{InstructionValue, InstructionVariable},
        policy_instructions::{FeatureJob, FeatureTransport},
    };
    let listed: Vec<String> = sources
        .iter()
        .map(|s| format!("{} (project id {}, version {})", s.name, s.id, s.version))
        .chain(contexts.iter().map(context_line))
        .collect();
    let listed: Vec<&str> = listed.iter().map(String::as_str).collect();
    crate::agent_service::feature_text(
        FeatureTransport::Cli,
        FeatureJob::LiveSearch,
        &[
            InstructionVariable {
                name: "sources",
                value: InstructionValue::TextList(&listed),
            },
            InstructionVariable {
                name: "semantic",
                value: InstructionValue::Bool(semantic),
            },
        ],
    )
}

async fn run_turn(
    launcher: &Launcher,
    entry: &Arc<Mutex<LocalSession>>,
    session: &Session,
    sources: &[Source],
    native: Option<String>,
    input: &SendRequest,
    cancellation: Cancellation,
) -> (
    TurnOutcome,
    Option<FailureCode>,
    Option<String>,
    Option<String>,
) {
    let failed = |code| (TurnOutcome::Failed, Some(code), None, None);
    let Some(service) = launcher.agent.as_ref().and_then(|agent| agent.service()) else {
        return failed(FailureCode::Unavailable);
    };
    let Some(cwd) = sources.first().map(|s| s.dir.clone()) else {
        return failed(FailureCode::InvalidContext);
    };
    let contexts: Vec<ArtifactSelection> = session
        .artifacts
        .iter()
        .filter(|artifact| matches!(artifact.artifact_type.as_str(), "ast" | "knowledge"))
        .cloned()
        .collect();
    let instructions = match instructions(sources, &contexts, (launcher.semantic)()) {
        Ok(text) => text,
        Err(_) => return failed(FailureCode::InvalidContext),
    };
    let original =
        SnapshotContext::new(Instant::now() + launcher.turn_timeout, cancellation.clone());
    let mut run = Run::read_only(&cwd);
    run.model = Some(&session.model);
    run.resume = native.as_deref();
    run.instructions = Some(instructions);
    run.mcp = Some(launcher.mcp.clone());
    run.tools = Some(crate::agent_service::read_only_tools());
    let mut sink = Transcript {
        entry: Arc::clone(entry),
        turn: input.turn_id.clone(),
        session: None,
    };
    let result = service.run(run, &input.text, &original, &mut sink).await;
    let native = sink.session.or(native);
    if cancellation.is_cancelled() {
        return (TurnOutcome::Cancelled, None, native, None);
    }
    match result {
        Ok(outcome) => (TurnOutcome::Completed, None, native, Some(outcome.answer)),
        Err(error) => {
            tracing::warn!(agent = session.binding.as_str(), %error, "Live turn failed");
            let code = match error {
                agent::Error::TimedOut => FailureCode::Deadline,
                agent::Error::Cancelled => FailureCode::Cancelled,
                agent::Error::Limit => FailureCode::Limit,
                agent::Error::Spawn(_) | agent::Error::Unsupported(_) => FailureCode::Unavailable,
                agent::Error::Sink(_) | agent::Error::Agent(_) => FailureCode::Native,
            };
            (TurnOutcome::Failed, Some(code), native, None)
        }
    }
}

/// Copies the agent's messages into the session as they arrive.
struct Transcript {
    entry: Arc<Mutex<LocalSession>>,
    turn: String,
    session: Option<String>,
}
impl Transcript {
    fn record(&self, data: EventData) -> io::Result<()> {
        let mut state = self
            .entry
            .lock()
            .map_err(|_| io::Error::other("Live session lock"))?;
        state.push(Some(&self.turn), data);
        Ok(())
    }
}
impl agent::Sink for Transcript {
    async fn event(&mut self, event: agent::Event) -> io::Result<()> {
        let data = match event {
            agent::Event::Session { id } => {
                self.session = Some(id);
                return Ok(());
            }
            agent::Event::Text { text } if !text.trim().is_empty() => EventData::Text { text },
            agent::Event::Thinking { text } if !text.trim().is_empty() => {
                EventData::Thinking { text }
            }
            agent::Event::Text { .. } | agent::Event::Thinking { .. } => return Ok(()),
            agent::Event::ToolCall { id, title, input } => EventData::ToolUse {
                tool_call_id: id,
                name: Some(title.clone()),
                title: title.trim_start_matches("mcp__graphit__").to_owned(),
                input,
            },
            agent::Event::ToolResult {
                id,
                output,
                is_error,
            } => EventData::ToolResult {
                tool_call_id: id,
                output,
                is_error,
            },
        };
        self.record(data)
    }
}

#[cfg(test)]
mod tests;
