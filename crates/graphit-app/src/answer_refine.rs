//! Answer refinement: the user selects a passage of an Answer (or none) and asks to correct,
//! clarify or expand it, or asks a question about it. The default agent runs once, read-only,
//! with the `answer-refine` job text; it returns its reply and either the new text of the
//! passage or the whole new document between sentinel tags. A well-formed result becomes the
//! Answer's next revision, annotated with the turn; anything else writes nothing.
//!
//! Each refinement is a job owned by the record service, keyed by its caller and turn id: a
//! repeated request rejoins it, and one Answer has at most one running refinement. Progress is
//! reported with the Live wire events (`knowledge_live::wire::Event`) and streamed over SSE.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]

use crate::{
    agent_service::AgentAvailability,
    foreground_answers::{self as answers, Admission, Env, Failure, Quote, Scope},
    knowledge_live::{Event, EventData, FailureCode, SessionState, TurnOutcome},
};
use axum::{
    http::StatusCode,
    response::{
        IntoResponse, Response,
        sse::{Event as SseEvent, KeepAlive, Sse},
    },
};
use futures_util::future::BoxFuture;
use graphit_ai::agent::{self, McpServer};
use graphit_auth::Principal;
use graphit_core::{file_io::SnapshotContext, file_lock::Cancellation};
use graphit_hub::NativeBinding;
use graphit_records::{
    answer_store::{
        Answer, AnswerGetOptions, AnswerId, AnswerScope, AnswerStoreError, AnswerThreadEntry,
        NativeAnswerStore, NativeUserAnswerStore,
        model::{AnswerIntent, AnswerQuote, AnswerTurn},
        splice, verify_quote,
    },
    memory_store::{MemoryStoreReadLimits, MemoryStoreWriteLimits},
};
use graphit_runtime::{
    instructions::{InstructionValue, InstructionVariable},
    policy_instructions::{FeatureJob, FeatureTransport},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    ffi::OsString,
    io,
    num::NonZeroU64,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use tokio::sync::watch;

/// How long the agent may work on one refinement.
pub(crate) const TURN_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// Characters of the document shown on each side of the selected passage.
const CONTEXT_CHARS: usize = 400;
/// Earlier refinements the agent sees.
const THREAD_TURNS: usize = 6;
/// Characters of each earlier instruction and reply the agent sees.
const THREAD_CHARS: usize = 300;
const MAX_INSTRUCTION_BYTES: usize = 16 * 1024;
const MAX_TURN_ID_BYTES: usize = 128;
/// Finished jobs stay to answer repeated requests and late event streams for this long, and at
/// most this many are kept.
const KEEP_FINISHED: Duration = Duration::from_secs(30 * 60);
const MAX_JOBS: usize = 256;

const REPLY: &str = "graphit-reply";
const REPLACEMENT: &str = "graphit-replacement";
const DOCUMENT: &str = "graphit-document";

/// What the user asks of the Answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Intent {
    /// Part of it is wrong.
    Correct,
    /// Say it more clearly.
    Clarify,
    /// Add detail.
    Expand,
    /// A question about it; the Answer changes only when the reply shows it must.
    Ask,
}
impl Intent {
    fn name(self) -> &'static str {
        match self {
            Self::Correct => "correct",
            Self::Clarify => "clarify",
            Self::Expand => "expand",
            Self::Ask => "ask",
        }
    }
    fn stored(self) -> AnswerIntent {
        match self {
            Self::Correct => AnswerIntent::Correct,
            Self::Clarify => AnswerIntent::Clarify,
            Self::Expand => AnswerIntent::Expand,
            Self::Ask => AnswerIntent::Ask,
        }
    }
}

/// One refinement request. `revision` is the revision the user read (omitted: the current
/// one); `turn_id` names the refinement (omitted: a new id), and a repeated `turn_id` rejoins
/// the refinement it started.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    pub id: AnswerId,
    #[serde(default)]
    pub scope: Scope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<NonZeroU64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    pub intent: Intent,
    pub instruction: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<Quote>,
}
impl Request {
    /// The request of an operation input.
    pub(crate) fn parse(input: Option<Value>) -> Result<Self, Failure> {
        serde_json::from_value(input.unwrap_or(Value::Null))
            .map_err(|_| Failure::invalid("a refinement needs id, intent and instruction"))
    }
    fn validate(&self) -> Result<(), Failure> {
        let instruction = self.instruction.trim();
        if instruction.is_empty()
            || self.instruction.len() > MAX_INSTRUCTION_BYTES
            || self.instruction.contains('\0')
        {
            return Err(Failure::invalid(
                "the instruction must be non-blank and at most 16 KiB",
            ));
        }
        if let Some(turn) = &self.turn_id
            && (turn.is_empty()
                || turn.len() > MAX_TURN_ID_BYTES
                || !turn
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':')))
        {
            return Err(Failure::invalid(
                "turn_id is 1 to 128 letters, digits, '-', '_', '.' or ':'",
            ));
        }
        Ok(())
    }
}

/// Runs the agent once it has its tools: their MCP server and the agent's environment.
pub(crate) type AgentRun<'a> = Box<
    dyn FnOnce(
            McpServer,
            Vec<(OsString, OsString)>,
        ) -> BoxFuture<'a, Result<agent::Outcome, agent::Error>>
        + Send
        + 'a,
>;
/// Serves a signed-in Web user's read tools to the refining agent, as that user.
pub(crate) trait ToolBridge: Send + Sync {
    /// Publish the tools of the refinement `turn`, run `agent` with them and serve its calls
    /// until it ends, within `deadline` and `cancel`.
    fn run<'a>(
        self: Box<Self>,
        turn: String,
        cancel: Cancellation,
        deadline: Instant,
        agent: AgentRun<'a>,
    ) -> BoxFuture<'a, Result<agent::Outcome, agent::Error>>;
}

/// Where and with which tools the agent runs.
pub(crate) struct Launch {
    cwd: PathBuf,
    mcp: Option<McpServer>,
    tools: Option<Vec<String>>,
    bridge: Option<Box<dyn ToolBridge>>,
    /// The Web user the agent runs for.
    person: Option<crate::ai_keys::Person>,
    /// An empty working directory, removed with the launch.
    _scratch: Option<tempfile::TempDir>,
}
impl Launch {
    /// The launch of local Live: `graphit mcp` for this installation and the read-only
    /// catalogue tools, in the selected project's checkout (an empty directory without one).
    pub(crate) fn local(cwd: Option<PathBuf>, mcp: Option<McpServer>) -> io::Result<Self> {
        let (cwd, scratch) = match cwd {
            Some(cwd) => (cwd, None),
            None => {
                let scratch = tempfile::tempdir()?;
                (scratch.path().to_owned(), Some(scratch))
            }
        };
        Ok(Self {
            cwd,
            mcp,
            tools: Some(crate::agent_service::read_only_tools()),
            bridge: None,
            person: None,
            _scratch: scratch,
        })
    }
    /// The launch of Web Live, in an empty directory: the read tools Web Live has (the
    /// project's Knowledge, the user's Answers and search), each call admitted as the signed-in
    /// user through `bridge`.
    pub(crate) fn bridged(
        bridge: Box<dyn ToolBridge>,
        person: crate::ai_keys::Person,
    ) -> io::Result<Self> {
        let scratch = tempfile::tempdir()?;
        Ok(Self {
            cwd: scratch.path().to_owned(),
            mcp: None,
            tools: Some(
                crate::live_agent_tools::catalog()
                    .into_iter()
                    .map(|tool| tool.name.to_string())
                    .collect(),
            ),
            bridge: Some(bridge),
            person: Some(person),
            _scratch: Some(scratch),
        })
    }
    /// No tools, in an empty directory: the agent works from the Answer in its job text. Web
    /// users refine this way when the daemon serves no Web Live tools.
    pub(crate) fn isolated(person: crate::ai_keys::Person) -> io::Result<Self> {
        let scratch = tempfile::tempdir()?;
        Ok(Self {
            cwd: scratch.path().to_owned(),
            mcp: None,
            tools: Some(Vec::new()),
            bridge: None,
            person: Some(person),
            _scratch: Some(scratch),
        })
    }
    fn tools(&self) -> bool {
        self.mcp.is_some() || self.bridge.is_some()
    }
}

/// A finished refinement: the revision it wrote and the agent's reply.
#[derive(Clone)]
struct Refined {
    answer: Answer,
    reply: String,
}

#[derive(Default)]
struct JobState {
    events: Vec<Event>,
    outcome: Option<Result<Refined, Failure>>,
    finished: Option<Instant>,
}

/// One refinement: its progress events and, once finished, its result.
pub(crate) struct Job {
    owner: String,
    turn_id: String,
    request: Value,
    answer_id: AnswerId,
    scope: Scope,
    busy: String,
    from_revision: u64,
    cancel: Cancellation,
    state: Mutex<JobState>,
    changed: watch::Sender<()>,
}
impl Job {
    fn lock(&self) -> MutexGuard<'_, JobState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }
    fn push(&self, data: EventData) {
        let mut state = self.lock();
        let sequence = state.events.len() as u64 + 1;
        state.events.push(Event {
            sequence,
            turn_id: Some(self.turn_id.clone()),
            data,
        });
        drop(state);
        self.changed.send_replace(());
    }
    fn finish(&self, outcome: Result<Refined, Failure>) {
        let mut state = self.lock();
        state.outcome = Some(outcome);
        state.finished = Some(Instant::now());
        drop(state);
        self.changed.send_replace(());
    }
    fn running(&self) -> bool {
        self.lock().outcome.is_none()
    }
    /// End a job whose work never started.
    pub(crate) fn abandon(&self, failure: Failure) {
        if self.running() {
            self.push(EventData::Error {
                code: event_code(&failure),
            });
            self.finish(Err(failure));
        }
    }
    pub(crate) fn cancellation(&self) -> Cancellation {
        self.cancel.clone()
    }
    /// The revision a finished refinement wrote.
    pub(crate) fn written(&self) -> Option<Answer> {
        match &self.lock().outcome {
            Some(Ok(refined)) => Some(refined.answer.clone()),
            _ => None,
        }
    }
    /// The failure of a finished refinement.
    pub(crate) fn failure(&self) -> Option<Failure> {
        match &self.lock().outcome {
            Some(Err(failure)) => Some(failure.clone()),
            _ => None,
        }
    }
    /// `{turn_id, answer_id, scope, from_revision, state}` with, once finished, the new
    /// `revision` and the agent's `reply`, or the `error`.
    pub(crate) fn status(&self) -> Value {
        let state = self.lock();
        let mut status = json!({
            "turn_id": self.turn_id,
            "answer_id": self.answer_id,
            "scope": self.scope,
            "from_revision": self.from_revision,
            "state": match &state.outcome {
                None => "running",
                Some(Ok(_)) => "completed",
                Some(Err(_)) => "failed",
            },
        });
        match &state.outcome {
            Some(Ok(refined)) => {
                status["revision"] = json!(refined.answer.revision);
                status["reply"] = json!(refined.reply);
            }
            Some(Err(failure)) => status["error"] = failure.body()["error"].clone(),
            None => {}
        }
        status
    }
    /// Wait until the refinement finishes or `until`; whether it finished.
    pub(crate) async fn wait(&self, until: Instant) -> bool {
        let mut changed = self.changed.subscribe();
        loop {
            if !self.running() {
                return true;
            }
            tokio::select! {
                result = changed.changed() => if result.is_err() { return !self.running() },
                () = tokio::time::sleep_until(until.into()) => return !self.running(),
            }
        }
    }
    fn observe(&self, after: u64) -> (Vec<Event>, bool) {
        let state = self.lock();
        let events = state
            .events
            .iter()
            .filter(|event| event.sequence > after)
            .cloned()
            .collect();
        (events, state.outcome.is_some())
    }
}

/// The refinements of one record service.
#[derive(Default)]
pub(crate) struct Refines(Mutex<Vec<Arc<Job>>>);
impl Refines {
    fn lock(&self) -> MutexGuard<'_, Vec<Arc<Job>>> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }
    /// The refinement `owner` started as `turn_id`.
    pub(crate) fn find(&self, owner: &str, turn_id: &str) -> Option<Arc<Job>> {
        self.lock()
            .iter()
            .find(|job| job.owner == owner && job.turn_id == turn_id)
            .cloned()
    }
    /// The job a repeated request rejoins; a turn id reused for another request conflicts.
    fn repeated(
        &self,
        owner: &str,
        turn_id: &str,
        request: &Value,
    ) -> Result<Option<Arc<Job>>, Failure> {
        match self.find(owner, turn_id) {
            Some(job) if job.request == *request => Ok(Some(job)),
            Some(_) => Err(Failure::new(StatusCode::CONFLICT, "refine_conflict")
                .with("this turn id already names another refinement")),
            None => Ok(None),
        }
    }
    fn prune(jobs: &mut Vec<Arc<Job>>) {
        let now = Instant::now();
        jobs.retain(|job| {
            job.lock()
                .finished
                .is_none_or(|finished| now.duration_since(finished) < KEEP_FINISHED)
        });
        while jobs.len() > MAX_JOBS {
            let Some(oldest) = jobs.iter().position(|job| !job.running()) else {
                break;
            };
            jobs.remove(oldest);
        }
    }
}

/// A started refinement, or the one a repeated request rejoined (`work: None`). The caller
/// owns `work` (run it to completion on the service's job set) and its writer, whose corpus
/// changed when the job wrote a revision.
pub(crate) struct Prepared {
    pub job: Arc<Job>,
    pub work: Option<(Principal, BoxFuture<'static, ()>)>,
}

/// Admit the caller to change the Answer, check what it read and start the refinement.
pub(crate) async fn prepare(
    refines: &Refines,
    mut request: Request,
    admission: &Admission<'_>,
    env: &Env<'_>,
    agent: Option<Arc<AgentAvailability>>,
    launch: Launch,
) -> Result<Prepared, Failure> {
    request.validate()?;
    let turn_id = request
        .turn_id
        .get_or_insert_with(|| ulid::Ulid::generate().to_string())
        .clone();
    let normalized = serde_json::to_value(&request)
        .map_err(|_| Failure::invalid("unencodable refinement request"))?;
    let user = request.scope == Scope::User;
    let principal = answers::admit(admission, request.scope, true, env.original).await?;
    let owner = principal.actor().identifier().to_string();
    if let Some(job) = refines.repeated(&owner, &turn_id, &normalized)? {
        return Ok(Prepared { job, work: None });
    }
    let agent = match agent {
        Some(agent) if agent.service().is_some() => agent,
        agent => {
            let message = agent.map_or_else(
                || "no agent is configured".to_owned(),
                |agent| agent.unavailable_message(),
            );
            return Err(
                Failure::new(StatusCode::SERVICE_UNAVAILABLE, "live_agent_unavailable")
                    .with(message),
            );
        }
    };
    let original = env.original.snapshot();
    let read = env.read_limits()?;
    let write = env.write_limits()?;
    let options = AnswerGetOptions {
        history: false,
        thread: true,
    };
    let detail = if user {
        NativeUserAnswerStore::get(original, &principal, request.id, options, read).await?
    } else {
        NativeAnswerStore::get(original, &principal, request.id, options, read).await?
    }
    .ok_or(AnswerStoreError::NotFound)?;
    let answer = detail.answer;
    let current = NonZeroU64::new(answer.revision)
        .ok_or(AnswerStoreError::Invalid("Answer without a revision"))?;
    let expected = request.revision.unwrap_or(current);
    if expected != current {
        return Err(AnswerStoreError::RevisionConflict {
            expected: expected.get(),
            actual: current.get(),
        }
        .into());
    }
    let quote = request
        .quote
        .clone()
        .map(|quote| answers::locate(quote, &answer.document))
        .transpose()?;
    if let Some(quote) = &quote {
        verify_quote(&answer.document, quote)?;
    }
    let thread: Vec<String> = detail
        .thread
        .unwrap_or_default()
        .iter()
        .filter_map(|entry| match entry {
            AnswerThreadEntry::Turn { turn, .. } => Some(thread_line(turn)),
            _ => None,
        })
        .collect();
    let thread = &thread[thread.len().saturating_sub(THREAD_TURNS)..];
    let instructions = instructions(&answer, &request, quote.as_ref(), thread, launch.tools())
        .map_err(|_| {
            Failure::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "refine_instructions_unavailable",
            )
        })?;
    let busy = match &answer.scope {
        AnswerScope::User => format!("user:{owner}:{}", request.id),
        AnswerScope::Project {
            project_id,
            version,
        } => format!("project:{project_id}@{version}:{}", request.id),
    };
    let job = Arc::new(Job {
        owner: owner.clone(),
        turn_id: turn_id.clone(),
        request: normalized.clone(),
        answer_id: request.id,
        scope: request.scope,
        busy,
        from_revision: expected.get(),
        cancel: Cancellation::default(),
        state: Mutex::default(),
        changed: watch::channel(()).0,
    });
    {
        let mut jobs = refines.lock();
        Refines::prune(&mut jobs);
        if let Some(existing) = jobs
            .iter()
            .find(|existing| existing.owner == owner && existing.turn_id == turn_id)
        {
            return if existing.request == normalized {
                Ok(Prepared {
                    job: Arc::clone(existing),
                    work: None,
                })
            } else {
                Err(Failure::new(StatusCode::CONFLICT, "refine_conflict")
                    .with("this turn id already names another refinement"))
            };
        }
        if jobs
            .iter()
            .any(|existing| existing.busy == job.busy && existing.running())
        {
            return Err(Failure::new(StatusCode::CONFLICT, "answer_busy")
                .with("another refinement of this Answer is running"));
        }
        jobs.push(Arc::clone(&job));
    }
    let work = Work {
        principal: principal.clone(),
        user,
        id: request.id,
        expected,
        quote,
        document: answer.document,
        intent: request.intent,
        instruction: request.instruction,
        turn_id,
        read,
        write,
        agent,
        launch,
        instructions,
    };
    let running = Arc::clone(&job);
    Ok(Prepared {
        job,
        work: Some((principal, Box::pin(run(running, work)))),
    })
}

/// One earlier refinement, as the agent sees it.
fn thread_line(turn: &AnswerTurn) -> String {
    let intent = serde_json::to_value(turn.intent)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default();
    let quote = turn
        .quote
        .as_ref()
        .map(|quote| format!(" on \"{}\"", clip(&quote.text)))
        .unwrap_or_default();
    format!(
        "{intent}{quote}: {} — reply: {}",
        clip(&turn.instruction),
        clip(&turn.reply)
    )
}
fn clip(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match collapsed.char_indices().nth(THREAD_CHARS) {
        Some((end, _)) => format!("{}…", &collapsed[..end]),
        None => collapsed,
    }
}
/// Up to [`CONTEXT_CHARS`] characters of `document` before byte `start` and after byte `end`.
fn context(document: &str, start: usize, end: usize) -> (&str, &str) {
    let before = &document[..start];
    let from = before
        .char_indices()
        .rev()
        .nth(CONTEXT_CHARS - 1)
        .map_or(0, |(index, _)| index);
    let after = &document[end..];
    let to = after
        .char_indices()
        .nth(CONTEXT_CHARS)
        .map_or(after.len(), |(index, _)| index);
    (&before[from..], &after[..to])
}

/// The `answer-refine` job text for the agent CLI.
fn instructions(
    answer: &Answer,
    request: &Request,
    quote: Option<&AnswerQuote>,
    thread: &[String],
    tools: bool,
) -> io::Result<String> {
    let (before, after) = quote.map_or(("", ""), |quote| {
        context(&answer.document, quote.start as usize, quote.end as usize)
    });
    let thread: Vec<&str> = thread.iter().map(String::as_str).collect();
    let text = |name, value| InstructionVariable {
        name,
        value: InstructionValue::Text(value),
    };
    crate::agent_service::feature_text(
        FeatureTransport::Cli,
        FeatureJob::AnswerRefine,
        &[
            text("question", &answer.question),
            text("intent", request.intent.name()),
            text("instruction", &request.instruction),
            text("quote", quote.map_or("", |quote| quote.text.as_str())),
            text("before", before),
            text("after", after),
            text("document", &answer.document),
            InstructionVariable {
                name: "thread",
                value: InstructionValue::TextList(&thread),
            },
            InstructionVariable {
                name: "graphit_tools",
                value: InstructionValue::Bool(tools),
            },
        ],
    )
}

/// What the agent's output asks to change.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Edit {
    /// The new text of the selected passage.
    Replacement(String),
    /// The whole new document.
    Document(String),
}
/// The agent's well-formed output.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Parsed {
    pub reply: String,
    pub edit: Option<Edit>,
}

/// The content of the `name` block: from its opening tag to the first (or, with `last`, the
/// last) closing tag, without one newline on each side. A closing tag without an opening one
/// is malformed.
fn block<'a>(text: &'a str, name: &str, last: bool) -> Result<Option<&'a str>, ()> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let Some(start) = text.find(&open) else {
        return if text.contains(&close) {
            Err(())
        } else {
            Ok(None)
        };
    };
    let body = &text[start + open.len()..];
    let end = if last {
        body.rfind(&close)
    } else {
        body.find(&close)
    }
    .ok_or(())?;
    let inner = &body[..end];
    let inner = inner
        .strip_prefix("\r\n")
        .or_else(|| inner.strip_prefix('\n'))
        .unwrap_or(inner);
    let inner = inner
        .strip_suffix("\r\n")
        .or_else(|| inner.strip_suffix('\n'))
        .unwrap_or(inner);
    Ok(Some(inner))
}

/// The agent's reply and change, when its output is well formed: a non-blank reply, and the
/// passage's new text (with a quote) or the whole new document (without one); a question
/// (`ask`) may leave the Answer unchanged.
pub(crate) fn parse(output: &str, quoted: bool, intent: Intent) -> Option<Parsed> {
    let reply = block(output, REPLY, false).ok()??.trim();
    if reply.is_empty() {
        return None;
    }
    let replacement = block(output, REPLACEMENT, true).ok()?;
    let document = block(output, DOCUMENT, true).ok()?;
    let edit = match (quoted, replacement, document) {
        (true, Some(text), None) => Some(Edit::Replacement(text.to_owned())),
        (false, None, Some(text)) if !text.trim().is_empty() => {
            Some(Edit::Document(text.to_owned()))
        }
        (_, None, None) if intent == Intent::Ask => None,
        _ => return None,
    };
    Some(Parsed {
        reply: reply.to_owned(),
        edit,
    })
}

/// The occurrence of `quote`'s text in `document` nearest to where it was.
pub(crate) fn relocate(quote: &AnswerQuote, document: &str) -> Option<AnswerQuote> {
    let was = usize::try_from(quote.start).unwrap_or(usize::MAX);
    let start = document
        .match_indices(quote.text.as_str())
        .map(|(start, _)| start)
        .min_by_key(|start| start.abs_diff(was))?;
    Some(AnswerQuote {
        text: quote.text.clone(),
        start: start as u64,
        end: (start + quote.text.len()) as u64,
    })
}

/// Everything the job needs after the request ended.
struct Work {
    principal: Principal,
    user: bool,
    id: AnswerId,
    expected: NonZeroU64,
    quote: Option<AnswerQuote>,
    document: String,
    intent: Intent,
    instruction: String,
    turn_id: String,
    read: MemoryStoreReadLimits,
    write: MemoryStoreWriteLimits,
    agent: Arc<AgentAvailability>,
    launch: Launch,
    instructions: String,
}

async fn run(job: Arc<Job>, mut work: Work) {
    job.push(EventData::State {
        state: SessionState::Running,
    });
    job.push(EventData::Prompt {
        text: work.instruction.clone(),
    });
    let bridge = work.launch.bridge.take();
    let outcome = refine(&job, &work, bridge).await;
    crate::usage::record(
        crate::usage::Category::Web,
        "answer_refine",
        "",
        match &outcome {
            Ok(_) => crate::usage::Outcome::Ok,
            Err(failure) if event_code(failure) == FailureCode::Cancelled => {
                crate::usage::Outcome::Cancelled
            }
            Err(_) => crate::usage::Outcome::Error,
        },
        None,
        work.principal.identity().map(crate::usage::Person::of),
    );
    match &outcome {
        Ok(refined) => {
            job.push(EventData::Refined {
                answer_id: refined.answer.id.to_string(),
                revision: refined.answer.revision,
                reply: refined.reply.clone(),
            });
            job.push(EventData::TurnDone {
                outcome: TurnOutcome::Completed,
                joined: true,
                clean: true,
            });
        }
        Err(failure) => {
            let code = event_code(failure);
            job.push(EventData::Error { code });
            job.push(EventData::TurnDone {
                outcome: if code == FailureCode::Cancelled {
                    TurnOutcome::Cancelled
                } else {
                    TurnOutcome::Failed
                },
                joined: true,
                clean: true,
            });
        }
    }
    job.push(EventData::State {
        state: SessionState::Ready,
    });
    job.finish(outcome);
}

fn event_code(failure: &Failure) -> FailureCode {
    match failure.code {
        "answer_changed" | "quote_ambiguous" | "answer_not_found" => FailureCode::AnswerChanged,
        "invalid_output" => FailureCode::InvalidOutput,
        "cancelled" | "request_cancelled_or_expired" => FailureCode::Cancelled,
        "deadline" => FailureCode::Deadline,
        "live_agent_unavailable" | "stopped" | "answer_module_unavailable" => {
            FailureCode::Unavailable
        }
        "agent_failed" => FailureCode::Native,
        "agent_limit" | "answer_limit" => FailureCode::Limit,
        "authentication_or_permission_denied" | "project_access_denied" => {
            FailureCode::PermissionDenied
        }
        _ => FailureCode::Storage,
    }
}

fn agent_failure(error: agent::Error) -> Failure {
    match error {
        agent::Error::TimedOut => Failure::new(StatusCode::GATEWAY_TIMEOUT, "deadline")
            .with("the agent did not finish in time; the Answer is unchanged"),
        agent::Error::Cancelled => Failure::new(StatusCode::SERVICE_UNAVAILABLE, "cancelled"),
        agent::Error::Limit => Failure::new(StatusCode::PAYLOAD_TOO_LARGE, "agent_limit"),
        agent::Error::Spawn(_) | agent::Error::Unsupported(_) => {
            Failure::new(StatusCode::SERVICE_UNAVAILABLE, "live_agent_unavailable")
        }
        agent::Error::Sink(_) | agent::Error::Agent(_) => {
            tracing::warn!(%error, "Answer refinement agent failed");
            Failure::new(StatusCode::BAD_GATEWAY, "agent_failed")
        }
    }
}

async fn refine(
    job: &Arc<Job>,
    work: &Work,
    bridge: Option<Box<dyn ToolBridge>>,
) -> Result<Refined, Failure> {
    let service = work
        .agent
        .service()
        .ok_or_else(|| Failure::new(StatusCode::SERVICE_UNAVAILABLE, "live_agent_unavailable"))?;
    let deadline = Instant::now() + TURN_TIMEOUT;
    let original = Arc::new(SnapshotContext::new(deadline, job.cancel.clone()));
    let mut run = crate::agent_service::Run::read_only(&work.launch.cwd);
    run.instructions = Some(work.instructions.clone());
    run.mcp = work.launch.mcp.clone();
    run.tools = work.launch.tools.clone();
    run.person = work.launch.person.as_ref();
    let mut sink = Progress {
        job: Arc::clone(job),
    };
    let outcome = match bridge {
        None => {
            service
                .run(run, &work.instruction, &original, &mut sink)
                .await
        }
        Some(bridge) => {
            let (instruction, original, sink) = (&work.instruction, &original, &mut sink);
            let agent: AgentRun<'_> = Box::new(move |server, environment| {
                run.mcp = Some(server);
                run.environment = environment;
                Box::pin(service.run(run, instruction, original, sink))
            });
            bridge
                .run(work.turn_id.clone(), job.cancel.clone(), deadline, agent)
                .await
        }
    };
    let outcome = outcome.map_err(|error| {
        if job.cancel.is_cancelled() {
            Failure::new(StatusCode::SERVICE_UNAVAILABLE, "cancelled")
        } else {
            agent_failure(error)
        }
    })?;
    let parsed = parse(&outcome.answer, work.quote.is_some(), work.intent).ok_or_else(|| {
        Failure::new(StatusCode::BAD_GATEWAY, "invalid_output").with(
            "the agent did not return its reply and change in the requested blocks; the Answer is unchanged",
        )
    })?;
    let answer = commit(&original, work, &parsed, service.binding()).await?;
    Ok(Refined {
        answer,
        reply: parsed.reply,
    })
}

fn changed() -> Failure {
    Failure::new(StatusCode::CONFLICT, "answer_changed").with(
        "the Answer changed while the agent worked and the change no longer applies: read it again",
    )
}

/// Write the refinement as the revision after `work.expected`. When the Answer changed
/// meanwhile, a passage change is placed once more on the latest revision, where the passage
/// is found again; a whole new document is not merged.
async fn commit(
    original: &Arc<SnapshotContext>,
    work: &Work,
    parsed: &Parsed,
    binding: NativeBinding,
) -> Result<Answer, Failure> {
    let attempt = |expected: NonZeroU64,
                   quote: Option<AnswerQuote>,
                   base: &str|
     -> Result<(AnswerTurn, String), AnswerStoreError> {
        let document = match &parsed.edit {
            Some(Edit::Replacement(text)) => splice(
                base,
                quote
                    .as_ref()
                    .ok_or(AnswerStoreError::Invalid("replacement without a quote"))?,
                text,
            )?,
            Some(Edit::Document(document)) => document.clone(),
            None => base.to_owned(),
        };
        let turn = AnswerTurn {
            turn_id: work.turn_id.clone(),
            intent: work.intent.stored(),
            instruction: work.instruction.clone(),
            quote,
            reply: parsed.reply.clone(),
            binding: Some(binding.as_str().to_owned()),
            model: None,
            from_revision: expected.get(),
            to_revision: expected
                .get()
                .checked_add(1)
                .ok_or(AnswerStoreError::Invalid("Answer revision overflow"))?,
        };
        Ok((turn, document))
    };
    let (turn, document) = attempt(work.expected, work.quote.clone(), &work.document)?;
    match store_refine(original, work, work.expected, turn, document).await {
        Err(AnswerStoreError::RevisionConflict { .. } | AnswerStoreError::QuoteMismatch) => {}
        result => return result.map_err(Failure::from),
    }
    if matches!(parsed.edit, Some(Edit::Document(_))) {
        return Err(changed());
    }
    let options = AnswerGetOptions::default();
    let latest = if work.user {
        NativeUserAnswerStore::get(original, &work.principal, work.id, options, work.read).await?
    } else {
        NativeAnswerStore::get(original, &work.principal, work.id, options, work.read).await?
    }
    .ok_or_else(changed)?
    .answer;
    let expected = NonZeroU64::new(latest.revision).ok_or_else(changed)?;
    let quote = match &work.quote {
        Some(quote) => Some(relocate(quote, &latest.document).ok_or_else(changed)?),
        None => None,
    };
    let (turn, document) = attempt(expected, quote, &latest.document)?;
    store_refine(original, work, expected, turn, document)
        .await
        .map_err(|error| match error {
            AnswerStoreError::RevisionConflict { .. } | AnswerStoreError::QuoteMismatch => {
                changed()
            }
            error => error.into(),
        })
}

async fn store_refine(
    original: &Arc<SnapshotContext>,
    work: &Work,
    expected: NonZeroU64,
    turn: AnswerTurn,
    document: String,
) -> Result<Answer, AnswerStoreError> {
    if work.user {
        NativeUserAnswerStore::refine(
            original,
            &work.principal,
            work.id,
            expected,
            turn,
            document,
            work.write,
        )
        .await
    } else {
        NativeAnswerStore::refine(
            original,
            &work.principal,
            work.id,
            expected,
            turn,
            document,
            work.write,
        )
        .await
    }
}

/// Copies the agent's progress into the job's events.
struct Progress {
    job: Arc<Job>,
}
impl agent::Sink for Progress {
    async fn event(&mut self, event: agent::Event) -> io::Result<()> {
        let data = match event {
            agent::Event::Session { .. } => return Ok(()),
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
        self.job.push(data);
        Ok(())
    }
}

/// Server-sent events of one refinement: `opened` with its status, one `event` per progress
/// event (those after `after` first) and `closed` with its final status. The stream also ends
/// when `until` completes (the caller's session ended).
pub(crate) fn events(job: Arc<Job>, after: u64, until: BoxFuture<'static, ()>) -> Response {
    let Ok(opened) = SseEvent::default().event("opened").json_data(job.status()) else {
        return answers_failure(
            StatusCode::INTERNAL_SERVER_ERROR,
            "response_encoding_failed",
        );
    };
    struct State {
        job: Arc<Job>,
        after: u64,
        changed: watch::Receiver<()>,
        pending: VecDeque<SseEvent>,
        done: bool,
        until: BoxFuture<'static, ()>,
    }
    let state = State {
        changed: job.changed.subscribe(),
        job,
        after,
        pending: VecDeque::from([opened]),
        done: false,
        until,
    };
    let stream = futures_util::stream::unfold(state, |mut state| async move {
        loop {
            if let Some(frame) = state.pending.pop_front() {
                return Some((Ok::<_, std::convert::Infallible>(frame), state));
            }
            if state.done {
                return None;
            }
            let (events, finished) = state.job.observe(state.after);
            for event in events {
                state.after = event.sequence;
                state
                    .pending
                    .push_back(SseEvent::default().event("event").json_data(&event).ok()?);
            }
            if finished {
                state.pending.push_back(
                    SseEvent::default()
                        .event("closed")
                        .json_data(state.job.status())
                        .ok()?,
                );
                state.done = true;
                continue;
            }
            if state.pending.is_empty() {
                tokio::select! {
                    result = state.changed.changed() => if result.is_err() { return None },
                    () = &mut state.until => return None,
                }
            }
        }
    });
    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}

/// `?sequence=N`: stream the events after N (default: all).
pub(crate) fn after(query: Option<&str>) -> Option<u64> {
    match query.and_then(|query| {
        query
            .split('&')
            .find_map(|pair| pair.strip_prefix("sequence="))
    }) {
        None => Some(0),
        Some(value) => value.parse().ok(),
    }
}

fn answers_failure(status: StatusCode, code: &'static str) -> Response {
    Failure::new(status, code).into_response()
}

/// The response to a started (202) or rejoined refinement: its status.
pub(crate) fn accepted(job: &Job) -> Response {
    let status = if job.running() {
        StatusCode::ACCEPTED
    } else {
        StatusCode::OK
    };
    (status, axum::Json(job.status())).into_response()
}

#[cfg(test)]
pub(crate) mod tests;
