//! Incoming MCP-only USER conversations: Ask turns on the default agent that continue the
//! agent's own session.
use super::*;
use graphit_ai::knowledge_conversation::{
    ConversationBinding, ConversationSource, KnowledgeConversationStore,
};
use graphit_auth::{Permission, authorize, broker::BrokerRequestContext};
use graphit_core::module_settings::Module;

pub(super) const TOOL: &str = "graphit_knowledge_conversation";
#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum Arguments {
    Create {
        provider: String,
        conversation_id: String,
        query: String,
        selected_slugs: Vec<String>,
        #[serde(default)]
        model: String,
        #[serde(default, deserialize_with = "present")]
        project_dir: Option<String>,
        #[serde(default, deserialize_with = "present")]
        project_version: Option<String>,
    },
    Continue {
        provider: String,
        conversation_id: String,
        query: String,
        selected_slugs: Vec<String>,
        #[serde(default)]
        model: String,
        #[serde(default, deserialize_with = "present")]
        project_dir: Option<String>,
        #[serde(default, deserialize_with = "present")]
        project_version: Option<String>,
    },
    List {
        provider: String,
    },
    Delete {
        provider: String,
        conversation_id: String,
    },
}
impl Arguments {
    fn provider(&self) -> &str {
        match self {
            Self::Create { provider, .. }
            | Self::Continue { provider, .. }
            | Self::List { provider }
            | Self::Delete { provider, .. } => provider,
        }
    }
}
pub(super) async fn call(
    server: &SourceServer,
    call: CallToolRequestParams,
    context: McpRequestContext<RoleServer>,
) -> CallToolResult {
    let input = match serde_json::from_value(Value::Object(call.arguments.unwrap_or_default())) {
        Ok(input) => input,
        Err(_) => return failure("Knowledge conversation arguments invalid"),
    };
    let Some(parts) = context.extensions.get::<Parts>() else {
        return failure("Knowledge conversation Incoming MCP credentials required");
    };
    if parts.headers.contains_key("x-graphit-auth-origin") {
        return failure("Knowledge conversation requires Incoming MCP authentication");
    }
    let Some(raw) = parts
        .headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|v| !v.is_empty())
    else {
        return failure("Knowledge conversation bearer required");
    };
    let credential = Zeroizing::new(raw.to_owned());
    let cancel = Cancellation::default();
    let _guard = CancelOnDrop(cancel.clone());
    let original_cancel = cancel.clone();
    let state = Arc::clone(&server.0);
    let deadline = Instant::now() + state.policy.timeout;
    let (send, receive) = oneshot::channel();
    let progress =
        knowledge_ask::ProgressSink::mcp(context.peer, context.meta.get_progress_token());
    let handle = Handle::current();
    {
        let mut jobs = tokio::select! { jobs = state.jobs.lock() => jobs,
        () = context.ct.cancelled() => return failure("Knowledge conversation cancelled"),
        () = state.stop.cancelled() => return failure("Knowledge conversation stopped"),
        () = tokio::time::sleep_until(deadline.into()) => return failure("Knowledge conversation deadline") };
        jobs.reap();
        if state.stop.is_cancelled() {
            return failure("Knowledge conversation stopped");
        }
        let owner = Arc::clone(&state);
        jobs.tasks.spawn_blocking(move || {
            let result = handle.block_on(execute(
                &owner,
                input,
                &credential,
                &original_cancel,
                deadline,
                progress,
            ));
            let _ = send.send(result);
        });
    }
    tokio::select! {
    result = receive => match result {
        Ok(_) if context.ct.is_cancelled() || cancel.is_cancelled() || state.stop.is_cancelled() || Instant::now() >= deadline => knowledge_ask::cancelled("Knowledge conversation cancelled or expired"),
        Ok(result) => result, Err(_) => failure("Knowledge conversation native worker failed") },
    () = context.ct.cancelled() => failure("Knowledge conversation cancelled"),
    () = state.stop.cancelled() => failure("Knowledge conversation stopped"),
    () = tokio::time::sleep_until(deadline.into()) => failure("Knowledge conversation deadline") }
}
async fn execute(
    state: &State,
    input: Arguments,
    credential: &str,
    cancel: &Cancellation,
    deadline: Instant,
    progress: knowledge_ask::ProgressSink<'static>,
) -> CallToolResult {
    let Some(access) = state.web.current().conversations else {
        return failure("Knowledge conversations are not configured");
    };
    let Some((_, verifier)) = access
        .providers
        .iter()
        .find(|(name, _)| name == input.provider())
    else {
        return failure("Knowledge conversation provider unavailable");
    };
    let original = match RequestContext::new(state.policy.content, cancel, deadline) {
        Ok(v) => v,
        Err(_) => return failure("Knowledge conversation request invalid"),
    };
    let identity = match verifier
        .verify(credential, BrokerRequestContext::new(original.snapshot()))
        .await
    {
        Ok(v) => v,
        Err(_) => return failure("Knowledge conversation authentication denied"),
    };
    let issuer = state.auth.issuer();
    let caller = match issuer.incoming_principal(identity, verifier, input.provider()) {
        Ok(v) => v,
        Err(_) => return failure("Knowledge conversation identity denied"),
    };
    let live = match caller.user() {
        Ok(v) => v.clone(),
        Err(_) => return failure("Knowledge conversation identity denied"),
    };
    if authorize(&caller, Permission::ReadUser)
        .and_then(|()| authorize(&caller, Permission::Read(Module::Knowledge)))
        .is_err()
    {
        return failure("Knowledge conversation USER read denied");
    }
    if !matches!(input, Arguments::List { .. })
        && authorize(&caller, Permission::MutateUser)
            .and_then(|()| authorize(&caller, Permission::MutateModule(Module::Knowledge)))
            .is_err()
    {
        return failure("Knowledge conversation USER mutation denied");
    }
    if matches!(input, Arguments::Create { .. } | Arguments::Continue { .. })
        && state.ask.as_ref().and_then(|ask| ask.service()).is_none()
    {
        return failure(
            "Knowledge conversation requires a configured captured completion provider",
        );
    }
    let store = match KnowledgeConversationStore::new(
        live.clone(),
        Arc::clone(original.snapshot()),
        access.limits,
    ) {
        Ok(v) => v,
        Err(e) => return failure(&e.to_string()),
    };
    let user_allowed = || original.snapshot().check().is_ok() && !state.stop.is_cancelled();
    if !user_allowed() {
        return failure("Knowledge conversation USER authorization changed");
    }
    match &input {
        Arguments::List { .. } => {
            let result = store.list(original.snapshot());
            if !user_allowed() {
                return failure("Knowledge conversation delivery denied");
            }
            return match result {
                Ok(records) => {
                    crate::mcp_output::typed(json!({"status":"listed","conversations":records}))
                }
                Err(e) => failure(&e.to_string()),
            };
        }
        Arguments::Delete {
            conversation_id, ..
        } => {
            let result = store.delete(conversation_id, original.snapshot());
            if !user_allowed() {
                return failure("Knowledge conversation delivery denied");
            }
            return match result {
                Ok(()) => crate::mcp_output::typed(
                    json!({"status":"deleted","conversation_id":conversation_id}),
                ),
                Err(e) => failure(&e.to_string()),
            };
        }
        _ => (),
    }
    let creating = matches!(input, Arguments::Create { .. });
    let (conversation_id, model, project_dir, project_version) = match &input {
        Arguments::Create {
            conversation_id,
            model,
            project_dir,
            project_version,
            ..
        }
        | Arguments::Continue {
            conversation_id,
            model,
            project_dir,
            project_version,
            ..
        } => (conversation_id, model, project_dir, project_version),
        _ => unreachable!(),
    };
    if project_dir
        .as_deref()
        .is_some_and(|v| v.is_empty() || v.contains('\0'))
        || project_version
            .as_deref()
            .is_some_and(|v| v.is_empty() || v.contains('\0'))
    {
        return failure("Knowledge conversation project invalid");
    }
    let snapshot = match state.live_projects.snapshot() {
        Ok(snapshot) => snapshot,
        Err(_) => return failure("Knowledge conversation PROJECT selection unavailable"),
    };
    let projects = &snapshot.projects;
    let Some(current) = snapshot.current else {
        return failure("Knowledge conversation PROJECT selection unavailable");
    };
    let root = project_dir
        .as_deref()
        .map(Path::new)
        .unwrap_or(projects[current].0.root());
    let selected = if project_version.is_none() && root == projects[current].0.root() {
        current
    } else {
        match select_project(projects, root, project_version.as_deref()) {
            Ok(v) => v,
            Err(e) => return failure(e),
        }
    };
    let (paths, id, version) = &projects[selected];
    if !matches!(state.live_projects.is_active(paths, *id, version), Ok(true)) {
        return failure("Knowledge conversation PROJECT selection unavailable");
    }
    let project = match PublicationScope::project(paths, *id) {
        Ok(v) => v,
        Err(e) => {
            return failure(&format!(
                "Knowledge conversation PROJECT capture: {:?}",
                e.kind()
            ));
        }
    };

    let project_read = match issuer
        .broker_project(
            &caller,
            &access.backend,
            ProjectSelection {
                scope: &project,
                version,
            },
            Permission::Read(Module::Knowledge),
            &original,
        )
        .await
    {
        Ok(v) => v,
        Err(_) => return failure("Knowledge conversation PROJECT read denied"),
    };
    let Some(service) = state.ask.as_ref().and_then(|a| a.service()) else {
        return failure("Knowledge conversation requires a supported startup native binding");
    };
    let (query, selected_slugs) = match &input {
        Arguments::Create {
            query,
            selected_slugs,
            ..
        }
        | Arguments::Continue {
            query,
            selected_slugs,
            ..
        } => (query, selected_slugs),
        _ => unreachable!(),
    };
    let instruction =
        match crate::knowledge_question::capture_question_instruction(issuer, paths, &original) {
            Ok(instruction) => instruction,
            Err(_) => return failure("Knowledge conversation instruction unavailable"),
        };
    let slugs: Vec<_> = selected_slugs.iter().map(String::as_str).collect();
    let prepared = match crate::knowledge_question::prepare_documentary_question(
        original.snapshot(),
        &project_read,
        query,
        &slugs,
        crate::knowledge_question::question_limits(),
        &instruction,
    )
    .await
    {
        Ok(v) => v,
        Err(e) => return failure(&e.to_string()),
    };
    let Some(documents) = prepared.documents() else {
        let response = match prepared.into_execution() {
            Ok(crate::knowledge_question::DocumentaryQuestionContent::Empty(empty)) => {
                knowledge_ask::terminal(empty)
            }
            Ok(_) => failure("Knowledge conversation pages unavailable"),
            Err(e) => failure(&e.to_string()),
        };
        return if user_allowed() {
            response
        } else {
            knowledge_ask::denied()
        };
    };
    let binding = service.binding();
    let metadata = ConversationBinding {
        provider: binding.as_str().into(),
        engine: binding,
        model: model.clone(),
        program: service.program().to_owned(),
        project_id: id.to_string(),
        project_version: version.version().to_owned(),
        sources: documents
            .iter()
            .map(|d| ConversationSource {
                slug: d.slug.clone(),
                source_path: d.source_path.clone(),
                physical_digest: d.physical_digest.map(|d| *d.as_bytes()),
                compilation_digest: *d.compilation_digest.as_bytes(),
                recipe: d.recipe.clone(),
                fallback_title: d.recipe_parameters.fallback_title.clone(),
                kind_on_absent: d.recipe_parameters.kind_on_absent.clone(),
                max_summary_bytes: d.recipe_parameters.max_summary_bytes,
            })
            .collect(),
    };
    if !user_allowed() {
        return failure("Knowledge conversation authorization changed before execution");
    }
    // The turn holds the conversation's writer until the record is saved.
    let mut turn = match if creating {
        store.begin_create(conversation_id, metadata, original.snapshot())
    } else {
        store.begin_turn(conversation_id, &metadata, original.snapshot())
    } {
        Ok(v) => v,
        Err(e) => return failure(&e.to_string()),
    };
    let resume = match turn.resume(binding, service.program(), model, original.snapshot()) {
        Ok(resume) => resume.map(str::to_owned),
        Err(e) => return failure(&e.to_string()),
    };
    let (documents, prompt) = match prepared.into_execution() {
        Ok(crate::knowledge_question::DocumentaryQuestionContent::Ready { documents, prompt }) => {
            (documents, prompt)
        }
        Ok(crate::knowledge_question::DocumentaryQuestionContent::Empty(empty)) => {
            return knowledge_ask::terminal(empty);
        }
        Err(e) => return failure(&e.to_string()),
    };
    let mut progress = progress;
    let outcome = match knowledge_ask::ask(
        service,
        &original,
        &project_read,
        paths.root(),
        model,
        resume.as_deref(),
        &prompt,
        &mut progress,
    )
    .await
    {
        Ok(outcome) => outcome,
        Err(response) => return *response,
    };
    let Some(session) = outcome.session.as_deref() else {
        return failure("the agent did not report its session; the conversation cannot continue");
    };
    let saved = turn
        .observe_engine_session(binding, session, original.snapshot())
        .and_then(|()| turn.commit(original.snapshot()));
    if !user_allowed() {
        return knowledge_ask::denied();
    }
    match saved {
        Ok(record) => crate::mcp_output::typed(json!({
            "answer": outcome.answer,
            "sources": documents.iter().map(|page| page.slug.as_str()).collect::<Vec<_>>(),
            "conversation": record,
        })),
        Err(error) => crate::mcp_output::error("conversation_not_saved", error.to_string()),
    }
}
