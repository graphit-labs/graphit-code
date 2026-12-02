//! Authenticated Ask: the default agent answers from the selected Knowledge pages, read-only.
use super::*;
use crate::{
    agent_service::{AgentService, Run},
    knowledge_question::{
        DocumentaryQuestionContent, KnowledgeQuestionResult, PreparedDocumentaryQuestion,
        check_read, prepare_documentary_question,
    },
};
use graphit_ai::agent::{self, Event, Outcome, Sink};
use graphit_auth::{Permission, Principal, authorize};
use graphit_core::file_io::SnapshotContext;
use graphit_process::SinkFailure;
use rmcp::{
    model::{ProgressNotificationParam, ProgressToken},
    service::Peer,
};
use serde::Serialize;

pub(super) const TOOL: &str = "graphit_knowledge_ask";
#[derive(Deserialize)]
#[serde(try_from = "AskWire")]
pub(crate) struct AskArguments {
    input: crate::foreground_knowledge::ask::Input,
    project_dir: Option<String>,
    project_version: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AskWire {
    query: String,
    #[serde(default, deserialize_with = "present")]
    selected_slugs: Option<Vec<String>>,
    #[serde(default)]
    model: String,
    #[serde(default, deserialize_with = "present")]
    retrieval: Option<crate::foreground_knowledge::ask::Retrieval>,
    #[serde(default, deserialize_with = "present")]
    project_dir: Option<String>,
    #[serde(default, deserialize_with = "present")]
    project_version: Option<String>,
}
impl TryFrom<AskWire> for AskArguments {
    type Error = &'static str;
    fn try_from(wire: AskWire) -> Result<Self, Self::Error> {
        let input = crate::foreground_knowledge::ask::Input {
            query: wire.query,
            selected_slugs: wire.selected_slugs,
            model: wire.model,
            retrieval: wire.retrieval,
        };
        input.validate_selection()?;
        Ok(Self {
            input,
            project_dir: wire.project_dir,
            project_version: wire.project_version,
        })
    }
}
impl AskArguments {
    fn select(
        &self,
        snapshot: &crate::live_project_selections::LiveProjectSnapshot,
    ) -> Result<usize, &'static str> {
        let current = snapshot.current.ok_or("PROJECT selection unavailable")?;
        if self
            .project_dir
            .as_deref()
            .is_some_and(|value| value.is_empty() || value.contains('\0'))
            || self
                .project_version
                .as_deref()
                .is_some_and(|value| value.is_empty() || value.contains('\0'))
        {
            return Err("Knowledge Ask project selection invalid");
        }
        let root = self
            .project_dir
            .as_deref()
            .map(Path::new)
            .unwrap_or(snapshot.projects[current].0.root());
        if self.project_version.is_none() && root == snapshot.projects[current].0.root() {
            return Ok(current);
        }
        select_project(&snapshot.projects, root, self.project_version.as_deref())
    }
}
pub(super) async fn call(
    server: &SourceServer,
    call: CallToolRequestParams,
    context: McpRequestContext<RoleServer>,
) -> CallToolResult {
    let input: AskArguments =
        match serde_json::from_value(Value::Object(call.arguments.unwrap_or_default())) {
            Ok(input) => input,
            Err(_) => return failure("Knowledge Ask arguments invalid"),
        };
    let snapshot = match server.0.live_projects.snapshot() {
        Ok(snapshot) => snapshot,
        Err(_) => return failure("PROJECT selection unavailable"),
    };
    let selected = match input.select(&snapshot) {
        Ok(index) => index,
        Err(message) => return failure(message),
    };
    let (paths, id, version) = &snapshot.projects[selected];
    if !matches!(
        server.0.live_projects.is_active(paths, *id, version),
        Ok(true)
    ) {
        return failure("Knowledge PROJECT selection unavailable");
    }
    let Some(parts) = context.extensions.get::<Parts>() else {
        return failure("Knowledge Ask incoming HTTP credentials required");
    };
    let local = match parts
        .headers
        .get("x-graphit-auth-origin")
        .and_then(|value| value.to_str().ok())
    {
        Some("runtime") => false,
        Some("local") => true,
        _ => return failure("Knowledge Ask credential origin missing or unsupported"),
    };
    let Some(raw) = parts
        .headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|value| !value.is_empty())
    else {
        return failure("Knowledge Ask bearer credential required");
    };
    let credential = Zeroizing::new(raw.to_owned());
    let cancel = Cancellation::default();
    let _guard = CancelOnDrop(cancel.clone());
    let original_cancel = cancel.clone();
    let state = Arc::clone(&server.0);
    let deadline = Instant::now() + state.policy.timeout;
    let (send, receive) = oneshot::channel();
    let mut sink = ProgressSink::mcp(context.peer, context.meta.get_progress_token());
    let handle = Handle::current();
    {
        let mut jobs = tokio::select! {
            jobs = state.jobs.lock() => jobs,
            () = context.ct.cancelled() => return cancelled("Knowledge Ask request cancelled"),
            () = state.stop.cancelled() => return cancelled("Knowledge Ask service stopped"),
            () = tokio::time::sleep_until(deadline.into()) => return cancelled("Knowledge Ask request deadline expired"),
        };
        jobs.reap();
        if state.stop.is_cancelled() {
            return cancelled("Knowledge Ask service stopped");
        }
        let owner = Arc::clone(&state);
        // Native captures and Data reads run on the blocking executor; dropping the
        // HTTP waiter cancels the work through the guard above.
        jobs.tasks.spawn_blocking(move || {
            let result = handle.block_on(execute(
                &owner,
                &snapshot.projects[selected],
                input,
                &credential,
                local,
                &original_cancel,
                deadline,
                &mut sink,
            ));
            let _ = send.send(result);
        });
    }
    tokio::select! {
        result = receive => result.unwrap_or_else(|_| failure("Knowledge Ask native operation failed")),
        () = context.ct.cancelled() => cancelled("Knowledge Ask request cancelled"),
        () = state.stop.cancelled() => cancelled("Knowledge Ask service stopped"),
        () = tokio::time::sleep_until(deadline.into()) => cancelled("Knowledge Ask request deadline expired"),
    }
}

#[allow(clippy::too_many_arguments)] // Distinct admitted request, credential and transport owners.
async fn execute(
    state: &State,
    selection: &(
        graphit_core::project_paths::ProjectPaths,
        graphit_core::project_identity::ProjectId,
        graphit_core::version_context::VersionContext,
    ),
    input: AskArguments,
    credential: &str,
    local: bool,
    cancel: &Cancellation,
    deadline: Instant,
    sink: &mut ProgressSink<'_>,
) -> CallToolResult {
    let original = match RequestContext::new(state.policy.content, cancel, deadline) {
        Ok(original) => original,
        Err(_) => return failure("Knowledge Ask request context invalid"),
    };
    let caller = if local {
        state.auth.issuer().authenticate_local(credential)
    } else {
        state.auth.issuer().authenticate_runtime(credential)
    };
    let caller = match caller {
        Ok(caller) => caller,
        Err(_) => return failure("Knowledge Ask authentication or permission denied"),
    };
    let (paths, id, version) = selection;
    let live = match PublicationScope::project(paths, *id) {
        Ok(live) => live,
        Err(error) => {
            return failure(&format!(
                "Knowledge Ask project capture: {:?}",
                error.kind()
            ));
        }
    };

    // Optional startup failure is returned only after authentication and project admission.
    let admission = match caller
        .with_project(ProjectSelection {
            scope: &live,
            version,
        })
        .and_then(|admission| {
            authorize(
                &admission,
                Permission::Read(graphit_core::module_settings::Module::Knowledge),
            )
            .map(|()| admission)
        }) {
        Ok(admission) => admission,
        Err(error) => return failure(&format!("Knowledge Ask authorization: {error}")),
    };
    let Some(availability) = state.ask.as_ref() else {
        return failure(
            "Knowledge Ask completion provider was not captured; configure a supported ai.cli and restart the service",
        );
    };
    let Some(service) = availability.service() else {
        return failure(&availability.unavailable_message());
    };
    let needs_model =
        input.input.retrieval.as_ref().is_some_and(|retrieval| {
            retrieval.mode != crate::foreground_knowledge::search::Mode::Fts
        });
    let mut resources = if needs_model {
        match state.semantic_model() {
            Ok(resources) => resources,
            Err(error) => return failure(&error.to_string()),
        }
    } else {
        None
    };
    if resources.is_some() {
        let Some(hook) = state.hook.as_ref() else {
            return failure("Knowledge Ask project configuration unavailable");
        };
        let modules =
            match hook.selected_modules(&state.policy.installation, paths, original.snapshot()) {
                Ok(modules) => modules,
                Err(error) => return failure(&error.to_string()),
            };
        if !modules.enabled(graphit_core::module_settings::Module::Embedding) {
            resources = None;
        }
    }
    let embedding_service = match resources.as_ref() {
        Some(_) => {
            match crate::embedding_service::search_service(state.auth.issuer(), &admission) {
                Ok(service) => service,
                Err(error) => return failure(&error.to_string()),
            }
        }
        None => None,
    };
    let instruction = match crate::knowledge_question::capture_question_instruction(
        state.auth.issuer(),
        paths,
        &original,
    ) {
        Ok(instruction) => instruction,
        Err(_) => return failure("Knowledge Ask instruction unavailable"),
    };
    execute_admitted(
        service,
        &original,
        &admission,
        paths.root(),
        &input.input,
        QuestionRetrieval {
            content: state.policy.content,
            instruction: &instruction,
            model: resources.as_deref().zip(embedding_service.as_ref()).map(
                |(resources, service)| crate::foreground_knowledge::search::QuestionModel {
                    resources,
                    service,
                    rpc_timeout: state.policy.timeout,
                },
            ),
        },
        sink,
    )
    .await
}

pub(crate) struct QuestionRetrieval<'a, 'lease> {
    pub(crate) instruction: &'a str,
    pub(crate) content: graphit_hub::native::ContentLimits,
    pub(crate) model: Option<crate::foreground_knowledge::search::QuestionModel<'a, 'lease>>,
}

/// Execute one question with the caller's actual read grant; authentication stays at ingress.
pub(crate) async fn execute_admitted(
    service: &crate::agent_service::AgentService,
    original: &RequestContext<'_>,
    admission: &Principal,
    cwd: &Path,
    input: &crate::foreground_knowledge::ask::Input,
    retrieval: QuestionRetrieval<'_, '_>,
    sink: &mut ProgressSink<'_>,
) -> CallToolResult {
    if let Err(error) = input.validate(retrieval.content) {
        return failure(error);
    }
    if input.model.len() > retrieval.content.max_scalar_bytes.min(4096) {
        return failure("Knowledge Ask model id limit");
    }
    let question = crate::knowledge_question::question_limits();
    let prepared = if let Some(selection) = &input.retrieval {
        if selection.top_k.get() > question.max_selected_pages.get() {
            return failure("Knowledge Ask selected pages limit");
        }
        let limits = graphit_data::knowledge_search::KnowledgeSearchLimits {
            read: question.read,
            max_query_bytes: question.max_query_bytes,
            max_output_bytes: match std::num::NonZeroUsize::new(retrieval.content.max_output_bytes)
            {
                Some(limit) => limit,
                None => return failure("Knowledge Ask response policy invalid"),
            },
        };
        let preview = match crate::foreground_knowledge::search::preview_limits(retrieval.content) {
            Ok(preview) => preview,
            Err(error) => return failure(&error.to_string()),
        };
        let result = match crate::foreground_knowledge::search::retrieve_question(
            original,
            admission,
            &input.query,
            selection,
            limits,
            preview,
            retrieval.model,
        )
        .await
        {
            Ok(result) => result,
            Err(error) => return failure(&format!("Knowledge Ask retrieval: {error}")),
        };
        let Some(documents) = result.selected else {
            let state = result
                .observation
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("unavailable");
            return crate::mcp_output::error(
                "no_sources",
                format!("Knowledge retrieval found no pages ({state})"),
            );
        };
        match crate::knowledge_question::prepare_selected_documentary_question(
            original.snapshot(),
            admission,
            &input.query,
            documents,
            question,
            retrieval.instruction,
        ) {
            Ok(prepared) => prepared,
            Err(error) => return failure(&error.to_string()),
        }
    } else {
        let slugs: Vec<_> = input
            .selected_slugs
            .as_deref()
            .expect("validated explicit selection")
            .iter()
            .map(String::as_str)
            .collect();
        match prepare_documentary_question(
            original.snapshot(),
            admission,
            &input.query,
            &slugs,
            question,
            retrieval.instruction,
        )
        .await
        {
            Ok(prepared) => prepared,
            Err(error) => return failure(&error.to_string()),
        }
    };
    execute_prepared(service, original, admission, cwd, input, prepared, sink).await
}

async fn execute_prepared(
    service: &AgentService,
    original: &RequestContext<'_>,
    admission: &Principal,
    cwd: &Path,
    input: &crate::foreground_knowledge::ask::Input,
    prepared: PreparedDocumentaryQuestion<'_, '_>,
    sink: &mut ProgressSink<'_>,
) -> CallToolResult {
    let (documents, prompt) = match prepared.into_execution() {
        Ok(DocumentaryQuestionContent::Ready { documents, prompt }) => (documents, prompt),
        Ok(DocumentaryQuestionContent::Empty(empty)) => return terminal(empty),
        Err(error) => return failure(&error.to_string()),
    };
    match ask(
        service,
        original,
        admission,
        cwd,
        &input.model,
        None,
        &prompt,
        sink,
    )
    .await
    {
        Ok(outcome) => answered(&outcome.answer, &documents),
        Err(response) => *response,
    }
}

/// Run a prepared question on the default agent, read-only. Progress carries the agent's
/// events; the caller's Knowledge read is checked again before the answer is returned.
#[expect(
    clippy::too_many_arguments,
    reason = "Ask and conversation turns share this run with their own resume"
)]
pub(super) async fn ask(
    service: &AgentService,
    original: &RequestContext<'_>,
    admission: &Principal,
    cwd: &Path,
    model: &str,
    resume: Option<&str>,
    prompt: &str,
    sink: &mut ProgressSink<'_>,
) -> Result<Outcome, Box<CallToolResult>> {
    if let Err(error) = check_read(original.snapshot(), admission) {
        return Err(Box::new(failure(&error.to_string())));
    }
    let mut run = Run::read_only(cwd);
    run.model = Some(model);
    run.resume = resume;
    let mut progress = AskProgress {
        progress: sink,
        original: original.snapshot(),
        admission,
        agent: service.binding(),
    };
    let result = service
        .run(run, prompt, original.snapshot(), &mut progress)
        .await;
    if check_read(original.snapshot(), admission).is_err() {
        return Err(Box::new(denied()));
    }
    match result {
        Ok(outcome) => Ok(outcome),
        Err(agent::Error::Cancelled | agent::Error::TimedOut) => Err(Box::new(cancelled(
            "Knowledge Ask request cancelled or expired",
        ))),
        Err(error) => Err(Box::new(failure(&format!(
            "{} failed: {error}",
            service.binding().spec().name
        )))),
    }
}

/// Forwards agent events as progress while the caller keeps its Knowledge read.
struct AskProgress<'a, 's> {
    progress: &'a mut ProgressSink<'s>,
    original: &'a Arc<SnapshotContext>,
    admission: &'a Principal,
    agent: graphit_hub::NativeBinding,
}
impl Sink for AskProgress<'_, '_> {
    async fn event(&mut self, event: Event) -> io::Result<()> {
        check_read(self.original, self.admission).map_err(|_| io::ErrorKind::PermissionDenied)?;
        // The agent's native session stays private to Graphit.
        if matches!(event, Event::Session { .. }) {
            return Ok(());
        }
        self.progress
            .emit(&json!({"agent": self.agent, "event": event}), self.original)
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))
    }
}

fn failure(message: &str) -> CallToolResult {
    crate::mcp_output::error("ask_failed", message)
}
pub(crate) fn cancelled(message: &str) -> CallToolResult {
    crate::mcp_output::error("cancelled", message)
}
/// The caller lost Knowledge read access while the provider ran.
pub(crate) fn denied() -> CallToolResult {
    crate::mcp_output::error(
        "permission_denied",
        "Knowledge read access changed during Ask",
    )
}
/// The Ask result: `{answer, sources}` with the slugs given to the agent.
pub(super) fn answered(
    answer: &str,
    sources: &[graphit_data::knowledge_index::KnowledgeHead],
) -> CallToolResult {
    crate::mcp_output::typed(json!({
        "answer": answer,
        "sources": sources.iter().map(|page| page.slug.as_str()).collect::<Vec<_>>(),
    }))
}
pub(super) fn terminal(result: KnowledgeQuestionResult) -> CallToolResult {
    match result {
        KnowledgeQuestionResult::NoCorpus | KnowledgeQuestionResult::PublishedEmpty { .. } => {
            crate::mcp_output::error("no_corpus", "no published Knowledge")
        }
        KnowledgeQuestionResult::EmptySelection { .. } => {
            crate::mcp_output::error("no_sources", "no Knowledge pages selected")
        }
    }
}

enum ProgressTarget {
    Mcp {
        peer: Peer<RoleServer>,
        token: Option<ProgressToken>,
    },
    Browser(tokio::sync::mpsc::Sender<axum::response::sse::Event>),
}
pub(crate) struct ProgressSink<'a> {
    target: ProgressTarget,
    ordinal: u64,
    allowed: Option<&'a (dyn Fn() -> bool + Sync)>,
}
impl ProgressSink<'_> {
    pub(super) fn mcp(peer: Peer<RoleServer>, token: Option<ProgressToken>) -> Self {
        Self {
            target: ProgressTarget::Mcp { peer, token },
            ordinal: 0,
            allowed: None,
        }
    }
    pub(crate) fn browser<'a>(
        send: tokio::sync::mpsc::Sender<axum::response::sse::Event>,
        allowed: &'a (dyn Fn() -> bool + Sync),
    ) -> ProgressSink<'a> {
        ProgressSink {
            target: ProgressTarget::Browser(send),
            ordinal: 0,
            allowed: Some(allowed),
        }
    }
    fn check(&self, original: &SnapshotContext) -> Result<(), SinkFailure> {
        original.check().map_err(|_| SinkFailure::Closed)?;
        if self.allowed.is_some_and(|allowed| !allowed()) {
            return Err(SinkFailure::Closed);
        }
        Ok(())
    }
    pub(super) async fn emit(
        &mut self,
        event: &(impl Serialize + Sync),
        original: &SnapshotContext,
    ) -> Result<(), SinkFailure> {
        self.check(original)?;
        self.ordinal = self
            .ordinal
            .checked_add(1)
            .ok_or(SinkFailure::ConsumerFailed)?;
        if matches!(self.target, ProgressTarget::Mcp { token: None, .. }) {
            return Ok(());
        }
        let message = serde_json::to_string(event).map_err(|_| SinkFailure::ConsumerFailed)?;
        self.check(original)?;
        let deadline = original
            .required_deadline()
            .map_err(|_| SinkFailure::Closed)?;
        let delivery = async {
            match &self.target {
                ProgressTarget::Mcp {
                    peer,
                    token: Some(token),
                } => peer
                    .notify_progress(
                        ProgressNotificationParam::new(token.clone(), self.ordinal as f64)
                            .with_message(message),
                    )
                    .await
                    .map_err(|_| SinkFailure::Closed),
                ProgressTarget::Mcp { token: None, .. } => Ok(()),
                ProgressTarget::Browser(send) => send
                    .send(
                        axum::response::sse::Event::default()
                            .event("progress")
                            .data(message),
                    )
                    .await
                    .map_err(|_| SinkFailure::Closed),
            }
        };
        tokio::select! {
            result = delivery => result?,
            () = original.cancellation().cancelled() => return Err(SinkFailure::Closed),
            () = tokio::time::sleep_until(deadline.into()) => return Err(SinkFailure::Closed),
        }
        self.check(original)
    }
}
// The tests launch shell-script stand-ins for the native child.
#[cfg(all(test, unix))]
mod tests;
