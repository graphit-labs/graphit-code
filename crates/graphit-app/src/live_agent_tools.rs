//! Readonly Live tools. Selectors and renderer declarations never grant access.
#![cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]

mod ast;
pub(crate) mod stdio;
pub(crate) use crate::browser_auth::live_mcp::LiveMcpLaunch;
pub(crate) use ast::is_tool as is_ast_tool;

use crate::{
    foreground_knowledge,
    knowledge_live::{
        Access, ArtifactSelection, LiveError, LiveSessionService, ProjectSelection, ReadContexts,
        ReadContextsSnapshot, SendRequest, Session, SessionState,
    },
    live_agent_read::{self, Command, Output, ReadContext},
    reference_explorer::{self, Resources, SourceKey},
};
use graphit_hub::policy::RequestContext;
use rmcp::model::{CallToolRequestParams, CallToolResult, Tool};

use serde_json::{Value, json};
use std::io;

pub(crate) const PROJECTS: &str = "graphit_projects";
pub(crate) const LIST: &str = "graphit_knowledge_list";
pub(crate) const GET: &str = "graphit_knowledge_get";
pub(crate) const SEARCH: &str = "graphit_knowledge_search";
/// The one search over every source the run may read.
pub(crate) const SEARCH_ALL: &str = "graphit_search";
/// The service mesh as the asker may read it, read-only.
pub(crate) const MESH: &str = "graphit_mesh";
/// The asker's saved Answers, read-only.
pub(crate) const ANSWERS: [&str; 2] = ["graphit_answer_search", "graphit_answer_get"];

/// The Source resolver supplies this association from the selected installation.
/// Both fields are data; every call authorizes its own reads.
pub(crate) struct SelectedContext<'a> {
    pub selection: &'a ArtifactSelection,
    pub source: &'a SourceKey,
}

/// The agent run the tools serve.
#[derive(Clone, Copy)]
pub(crate) enum Run<'a> {
    /// A Live turn: served while its session runs this turn with the same selections.
    Live {
        live: &'a LiveSessionService,
        session: &'a Session,
        read_contexts: &'a ReadContexts,
        turn: &'a SendRequest,
    },
    /// An Answer refinement: the project's own Knowledge and the user's Answers, without
    /// selected contexts; served while the refinement runs.
    Refine { project: &'a ProjectSelection },
}
impl<'a> Run<'a> {
    pub(crate) const fn project(&self) -> &'a ProjectSelection {
        match self {
            Self::Live { session, .. } => &session.project,
            Self::Refine { project } => project,
        }
    }
    pub(crate) fn artifacts(&self) -> &'a [ArtifactSelection] {
        match self {
            Self::Live { session, .. } => &session.artifacts,
            Self::Refine { .. } => &[],
        }
    }
    pub(crate) const fn live(&self) -> Option<&'a LiveSessionService> {
        match self {
            Self::Live { live, .. } => Some(live),
            Self::Refine { .. } => None,
        }
    }
}

pub(crate) struct CallContext<'a> {
    pub resources: &'a Resources<'a>,
    pub backend: &'a graphit_auth::broker::project_access::BrokerProjectAccess,
    /// The signed-in Web user who owns the run.
    pub principal: &'a graphit_auth::Principal,
    pub original: &'a RequestContext<'a>,
    pub access: &'a Access<'a>,
    pub run: Run<'a>,
    pub selected: &'a [SelectedContext<'a>],
    pub source: Option<&'a crate::source_server::SourceServer>,
    pub ast: &'a [crate::live_agent_ast::AstSelection<'a>],
    pub incoming: &'a tokio_util::sync::CancellationToken,
    pub model: Option<&'a std::sync::Arc<crate::foreground_memory_jobs::MemoryJobResources>>,
    pub allowed: &'a (dyn Fn() -> bool + Sync),
}

#[derive(Debug)]
pub(crate) enum Error {
    Read(reference_explorer::Failure),
    Knowledge(foreground_knowledge::Failure),
    Live(LiveError),
    Answer(crate::foreground_answers::Failure),
    ContextChanged,
}
impl Error {
    pub(crate) fn response(&self) -> CallToolResult {
        let code = match self {
            Self::ContextChanged => "context_changed",
            Self::Answer(failure) => {
                return crate::mcp_output::typed_error(failure.body());
            }
            Self::Read(error) => error.response().1,
            Self::Knowledge(error) => match error {
                foreground_knowledge::Failure::Semantic(error) => {
                    foreground_knowledge::search::semantic_response(error).1
                }
                foreground_knowledge::Failure::Search(error) => {
                    foreground_knowledge::search::response(error).1
                }
                foreground_knowledge::Failure::Rerank(error) => error.code(),
                foreground_knowledge::Failure::Native(error) => {
                    reference_explorer::Failure::knowledge_response(error).1
                }
                foreground_knowledge::Failure::CatalogueInput(code) => code,
                foreground_knowledge::Failure::Lint(_) => "published_lint_failed",
                foreground_knowledge::Failure::References(_) => "knowledge_reference_failure",
                foreground_knowledge::Failure::Encoding(_) => "response_encoding_failed",
            },
            Self::Live(error) => match error.kind() {
                io::ErrorKind::Interrupted => "cancelled",
                io::ErrorKind::TimedOut => "deadline",
                io::ErrorKind::PermissionDenied => "permission_denied",
                io::ErrorKind::NotFound => "not_found",
                _ => "live_context_unavailable",
            },
        };
        crate::mcp_output::typed_error(json!({"error":{"code":code}}))
    }
}
impl From<reference_explorer::Failure> for Error {
    fn from(error: reference_explorer::Failure) -> Self {
        Self::Read(error)
    }
}
impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Read(reference_explorer::Failure::Physical(error))
    }
}
impl From<graphit_auth::AuthError> for Error {
    fn from(error: graphit_auth::AuthError) -> Self {
        Self::Read(error.into())
    }
}
impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::Read(error.into())
    }
}
fn invalid(code: &'static str) -> Error {
    reference_explorer::Failure::Invalid(code).into()
}

fn tools(ast: bool) -> Vec<Tool> {
    let brand = graphit_core::brand::Brand::default();
    crate::agent_catalog::surface(crate::agent_catalog::Surface::Live)
        .filter(|entry| ast || !entry.name.starts_with("ast_"))
        .map(|entry| entry.tool(&brand))
        .collect()
}
/// The Knowledge and projects tools every Live run has.
pub(crate) fn catalog() -> Vec<Tool> {
    tools(false)
}
/// Potential names are closed even before a particular run has selected AST.
pub(crate) fn potential_catalog() -> Vec<Tool> {
    tools(true)
}

/// Accept only the exact base names or the base plus all AST names.
pub(crate) fn catalog_from_names<'a>(
    names: impl IntoIterator<Item = &'a str>,
) -> Option<Vec<Tool>> {
    let mut actual: Vec<_> = names.into_iter().collect();
    actual.sort_unstable();
    for tools in [catalog(), potential_catalog()] {
        let mut expected: Vec<_> = tools.iter().map(|tool| tool.name.as_ref()).collect();
        expected.sort_unstable();
        if actual == expected {
            return Some(tools);
        }
    }
    None
}

/// Normalize a remote listing to the canonical schemas of its exact name set.
pub(crate) fn catalog_from_tools(tools: &[Tool]) -> Option<Vec<Tool>> {
    catalog_from_names(tools.iter().map(|tool| tool.name.as_ref()))
}

pub(crate) fn list(context: CallContext<'_>) -> Result<CallToolResult, Error> {
    let stored = context.check()?;
    let tools = tools(context.has_ast(stored.as_ref())?);
    let bytes = crate::task_server::browser::codec::encode_response(
        &json!({"tools":tools}),
        context.resources.policy.content.max_output_bytes,
    )?;
    Ok(crate::mcp_output::typed(serde_json::from_slice::<Value>(
        &bytes,
    )?))
}

type Args = serde_json::Map<String, Value>;
fn take(args: &mut Args, key: &str) -> Option<Value> {
    args.remove(key).filter(|value| !value.is_null())
}
fn text(args: &mut Args, key: &str) -> Result<Option<String>, Error> {
    match take(args, key) {
        None => Ok(None),
        Some(Value::String(value)) => Ok(Some(value)),
        Some(_) => Err(invalid("invalid_arguments")),
    }
}

impl CallContext<'_> {
    fn check_io(&self) -> Result<(), Error> {
        if self.incoming.is_cancelled() {
            return Err(io::Error::from(io::ErrorKind::Interrupted).into());
        }
        self.resources.check(self.original)?;
        self.access.read()?;
        if !(self.allowed)() {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied).into());
        }
        Ok(())
    }
    /// The Live session's stored contexts, still those of this turn (`None` for a refinement).
    fn check(&self) -> Result<Option<ReadContextsSnapshot>, Error> {
        self.check_io()?;
        let Run::Live {
            live,
            session,
            read_contexts,
            turn,
        } = self.run
        else {
            return Ok(None);
        };
        let stored = live
            .read_contexts(self.access, &session.id, &session.cursor.generation)
            .map_err(Error::Live)?;
        let actual = &stored.session;
        if stored.last_prompt.as_deref() != Some(turn.turn_id.as_str())
            || actual.cursor.generation != session.cursor.generation
            || actual.state != SessionState::Running
            || actual.project != session.project
            || actual.binding != session.binding
            || actual.agent != session.agent
            || actual.artifacts != session.artifacts
            || actual.model != session.model
            || &stored.contexts != read_contexts
        {
            return Err(invalid("live_run_context_changed"));
        }
        Ok(Some(stored))
    }
    /// Check again after a read: the run still holds and its contexts did not change.
    fn recheck(&self, stored: Option<&ReadContextsSnapshot>) -> Result<(), Error> {
        let current = self.check()?;
        if current.as_ref().map(|current| &current.contexts)
            != stored.map(|stored| &stored.contexts)
        {
            return Err(Error::ContextChanged);
        }
        Ok(())
    }
    fn has_ast(&self, stored: Option<&ReadContextsSnapshot>) -> Result<bool, Error> {
        if self.ast.is_empty() {
            return Ok(false);
        }
        let Some(stored) = stored else {
            return Err(invalid("selected_context_unavailable"));
        };
        if self.source.is_none() {
            return Err(invalid("selected_context_unavailable"));
        }
        let mut seen = Vec::with_capacity(self.ast.len());
        for entry in self.ast {
            let selection = entry.selection;
            if selection.artifact_type != "ast"
                || !self.run.artifacts().contains(selection)
                || seen.contains(&selection)
            {
                return Err(invalid("selected_context_changed"));
            }
            let mut stamps = stored
                .contexts
                .selected
                .iter()
                .filter(|v| &v.selection == selection);
            stamps.next().ok_or(Error::ContextChanged)?;
            if stamps.next().is_some() {
                return Err(Error::ContextChanged);
            }
            seen.push(selection);
        }
        if self
            .run
            .artifacts()
            .iter()
            .filter(|v| v.artifact_type == "ast")
            .count()
            != seen.len()
        {
            return Err(Error::ContextChanged);
        }
        Ok(true)
    }
    /// Resolve `project` (`id` or `id@version`) to one selected context of `kind`.
    fn project(&self, project: &str, kind: &str) -> Result<ArtifactSelection, Error> {
        let mut matches = self.run.artifacts().iter().filter(|selection| {
            selection.artifact_type == kind
                && (selection.id == project
                    || format!("{}@{}", selection.id, selection.version) == project)
        });
        let selected = matches
            .next()
            .ok_or_else(|| invalid("context_not_selected"))?;
        if matches.next().is_some() {
            return Err(invalid("selected_context_ambiguous"));
        }
        Ok(selected.clone())
    }
    fn selected_source(&self, wanted: &ArtifactSelection) -> Result<&SourceKey, Error> {
        if !self.run.artifacts().contains(wanted) {
            return Err(invalid("context_not_selected"));
        }
        let mut matches = self
            .selected
            .iter()
            .filter(|entry| entry.selection == wanted);
        let selected = matches
            .next()
            .ok_or_else(|| invalid("selected_context_unavailable"))?;
        if matches.next().is_some() {
            return Err(invalid("selected_context_ambiguous"));
        }
        if wanted.artifact_type != "knowledge" {
            return Err(invalid("selected_context_changed"));
        }
        match selected.source {
            SourceKey::ImportedKnowledge { artifact }
                if wanted.id == artifact.id && wanted.version == artifact.version => {}
            SourceKey::ProjectKnowledge
                if wanted.source == "project"
                    && wanted.project_id.as_deref() == Some(wanted.id.as_str())
                    && wanted.instance_id.is_none()
                    && wanted.project_kind.is_none()
                    && !wanted.version.is_empty() => {}
            SourceKey::ImportedKnowledge { .. } | SourceKey::ProjectKnowledge => {
                return Err(invalid("selected_context_changed"));
            }
            _ => return Err(invalid("unsupported_live_context")),
        }
        Ok(selected.source)
    }
}

pub(crate) async fn call(
    context: CallContext<'_>,
    call: CallToolRequestParams,
) -> Result<CallToolResult, Error> {
    let stored = context.check()?;
    let input = Value::Object(call.arguments.unwrap_or_default());
    if serde_json::to_vec(&input)?.len() > context.resources.policy.content.max_input_bytes {
        return Err(invalid("invalid_arguments"));
    }
    let Value::Object(args) = input else {
        return Err(invalid("invalid_arguments"));
    };
    let brand = graphit_core::brand::Brand::default();
    let entry = crate::agent_catalog::find(&brand, crate::agent_catalog::Surface::Live, &call.name)
        .ok_or_else(|| invalid("unknown_live_tool"))?;
    entry.check(&args).map_err(invalid)?;
    if entry.name == crate::agent_catalog::SEARCH {
        return Box::pin(search(&context, stored.as_ref(), args)).await;
    }
    call_entry(&context, stored.as_ref(), entry, args).await
}

/// One catalogue call other than `search`, with arguments the entry accepted.
async fn call_entry(
    context: &CallContext<'_>,
    stored: Option<&ReadContextsSnapshot>,
    entry: &'static crate::agent_catalog::Entry,
    mut args: Args,
) -> Result<CallToolResult, Error> {
    let brand = graphit_core::brand::Brand::default();
    let name = brand
        .mcp_tool_name(&[entry.name])
        .map_err(|_| invalid("unknown_live_tool"))?;
    let project = text(&mut args, "project")?;
    // The session's selection already says where a context is published.
    args.remove("published");
    if matches!(
        entry.name,
        crate::agent_catalog::ANSWER_SEARCH | crate::agent_catalog::ANSWER_GET
    ) {
        return answer(context, stored, entry.name, args).await;
    }
    if entry.name == crate::agent_catalog::MESH {
        return mesh(context, stored, args).await;
    }
    if is_ast_tool(&name) {
        let selection = match project {
            Some(project) => context.project(&project, "ast")?,
            None => match context.ast {
                [only] => only.selection.clone(),
                _ => return Err(invalid("project_required")),
            },
        };
        let input = ast::legacy_input(&name, selection, args)?;
        let value = Box::pin(ast::read(context, stored, &name, input)).await?;
        context.recheck(stored)?;
        let bytes = crate::task_server::browser::codec::encode_response(
            &value,
            context.resources.policy.content.max_output_bytes,
        )?;
        return Ok(crate::mcp_output::typed(serde_json::from_slice::<Value>(
            &bytes,
        )?));
    }
    let wanted = project
        .map(|project| context.project(&project, "knowledge"))
        .transpose()?;
    let command = match name.as_str() {
        PROJECTS => Command::Viewer,
        LIST => match text(&mut args, "view")?.as_deref() {
            None | Some("heads") => Command::Heads,
            Some(_) => return Err(invalid("view_unavailable")),
        },
        GET => {
            let slug = match (text(&mut args, "slug")?, take(&mut args, "path")) {
                (Some(slug), None) => slug,
                (None, Some(path)) => crate::knowledge_id::calculate(
                    Some(json!({"path":path})),
                    context.resources.policy.content,
                )
                .ok()
                .and_then(|value| value["id"].as_str().map(str::to_owned))
                .ok_or_else(|| invalid("invalid_arguments"))?,
                _ => return Err(invalid("invalid_arguments")),
            };
            if slug.len() > context.resources.policy.content.max_scalar_bytes {
                return Err(invalid("invalid_arguments"));
            }
            graphit_data::knowledge_index::validate_slug(&slug)
                .map_err(|_| invalid("invalid_arguments"))?;
            Command::Page(slug)
        }
        SEARCH => {
            let mut search = Args::new();
            search.insert(
                "query".into(),
                take(&mut args, "query").unwrap_or(Value::Null),
            );
            search.insert(
                "mode".into(),
                take(&mut args, "mode").unwrap_or_else(|| json!("fts")),
            );
            if let Some(limit) = take(&mut args, "limit") {
                search.insert("page_size".into(), limit);
            }
            if let Some(cursor) = text(&mut args, "cursor")? {
                let cursor = graphit_core::opaque_cursor::decode::<Value>(&cursor)
                    .map_err(|_| invalid("invalid_cursor"))?;
                search.insert("cursor".into(), cursor);
            }
            let search: foreground_knowledge::search::Input =
                serde_json::from_value(Value::Object(search))
                    .map_err(|_| invalid("invalid_arguments"))?;
            search
                .validate(context.resources.policy.content)
                .map_err(invalid)?;
            Command::Search(search)
        }
        _ => return Err(invalid("unknown_live_tool")),
    };
    let reader = ReadContext {
        resources: context.resources,
        backend: context.backend,
        principal: context.principal,
        original: context.original,
        access: context.access,
        project: context.run.project(),
        live: context.run.live().zip(stored),
        model: context.model,
    };
    let default = crate::live_agent_contexts::project_selection(context.run.project());
    let bytes = if matches!(command, Command::Viewer) {
        let project = Box::pin(live_agent_read::read(&reader, &default, Command::Viewer)).await?;
        let Output::Bytes(project) = project else {
            return Err(invalid("invalid_live_read"));
        };
        let admitted_project: Value = serde_json::from_slice(&project)?;
        let mut contexts = Vec::with_capacity(context.selected.len());
        for selected in context.selected {
            let source = context.selected_source(selected.selection)?;
            Box::pin(live_agent_read::read(
                &reader,
                selected.selection,
                Command::Viewer,
            ))
            .await?;
            contexts.push(json!({"context":selected.selection,"source":source}));
        }
        crate::task_server::browser::codec::encode_response(
            &json!({"project":admitted_project,"contexts":contexts}),
            context.resources.policy.content.max_output_bytes,
        )?
    } else {
        let selection = wanted.as_ref().unwrap_or(&default);
        if selection != &default {
            context.selected_source(selection)?;
        }
        let output = Box::pin(live_agent_read::read(&reader, selection, command)).await?;
        let Output::Bytes(bytes) = output else {
            return Err(invalid("invalid_live_read"));
        };
        bytes
    };
    context.recheck(stored)?;
    let mut value = serde_json::from_slice::<Value>(&bytes)?;
    crate::agent_catalog::encode_cursors(&mut value);
    Ok(crate::mcp_output::typed(value))
}

/// Answer reads for the signed-in user: private ones by default, or the session project's
/// shared ones (`scope: project`), each admitted by the Broker per call.
async fn answer(
    context: &CallContext<'_>,
    stored: Option<&ReadContextsSnapshot>,
    name: &str,
    args: Args,
) -> Result<CallToolResult, Error> {
    let (operation, scope, input) =
        crate::agent_catalog::answer_input(name, args, "user").map_err(invalid)?;
    let scope = if scope == "project" {
        crate::foreground_answers::Scope::Project
    } else {
        crate::foreground_answers::Scope::User
    };
    let project = context.run.project();
    let selection = crate::task_server::request::Selection {
        project_dir: None,
        project_id: Some(
            project
                .project_id
                .parse()
                .map_err(|_| invalid("invalid_project"))?,
        ),
        project_version: Some(project.project_version.clone()),
    };
    let arguments = crate::task_server::request::Arguments {
        selection,
        input: Some(input),
    };
    let mut value = Box::pin(context.resources.server.broker_answer(
        arguments,
        operation,
        scope,
        context.principal,
        context.backend,
        context.original,
    ))
    .await
    .map_err(Error::Answer)?;
    context.recheck(stored)?;
    crate::task_server::browser::codec::check_response(
        &value,
        context.resources.policy.content.max_output_bytes,
    )?;
    crate::agent_catalog::encode_cursors(&mut value);
    Ok(crate::mcp_output::typed(value))
}

/// The Broker's service mesh as the signed-in user may see it, with their own grants
/// (`mesh:read`), the same read the Mesh page makes; the past too (`at`, `revision`, history,
/// compare and search). The checkout's file is not a Live read.
async fn mesh(
    context: &CallContext<'_>,
    stored: Option<&ReadContextsSnapshot>,
    args: Args,
) -> Result<CallToolResult, Error> {
    let mut value = Box::pin(context.resources.server.broker_mesh(
        Some(Value::Object(args)),
        context.principal,
        context.backend,
        context.original,
    ))
    .await
    .map_err(|failure| invalid(failure.task_code().unwrap_or("mesh_unavailable")))?;
    context.recheck(stored)?;
    crate::task_server::browser::codec::check_response(
        &value,
        context.resources.policy.content.max_output_bytes,
    )?;
    crate::agent_catalog::encode_cursors(&mut value);
    Ok(crate::mcp_output::typed(value))
}

/// `search` for the Live run: the session project's Knowledge and selected code, and the
/// asker's own and the project's shared Answers. Memory and Task are not Live tools, so those
/// legs are reported as skipped.
async fn search(
    context: &CallContext<'_>,
    stored: Option<&ReadContextsSnapshot>,
    args: Args,
) -> Result<CallToolResult, Error> {
    use crate::unified_search::{self as unified, Caller, Leg};
    use futures_util::future::BoxFuture;
    struct LiveLegs<'a, 'b> {
        context: &'a CallContext<'b>,
        stored: Option<&'a ReadContextsSnapshot>,
        ast: bool,
    }
    impl Caller for LiveLegs<'_, '_> {
        fn skip(&self, leg: Leg) -> Option<&'static str> {
            let entry = leg.entry();
            let code = leg.kind == crate::agent_catalog::input::SearchKind::Ast;
            (!entry.on(crate::agent_catalog::Surface::Live) || (code && !self.ast))
                .then_some("unavailable")
        }
        fn version(&self) -> Option<String> {
            Some(self.context.run.project().project_version.clone())
        }
        fn call(
            &self,
            entry: &'static crate::agent_catalog::Entry,
            args: Args,
        ) -> BoxFuture<'_, Result<Value, Value>> {
            Box::pin(async move {
                let result = match call_entry(self.context, self.stored, entry, args).await {
                    Ok(result) => result,
                    Err(error) => error.response(),
                };
                let value = result.structured_content.unwrap_or(Value::Null);
                if result.is_error == Some(true) {
                    Err(value)
                } else {
                    Ok(value)
                }
            })
        }
    }
    let request = unified::Request::parse(&args, jiff::Timestamp::now()).map_err(invalid)?;
    let legs = LiveLegs {
        context,
        stored,
        ast: context.has_ast(stored)?,
    };
    let deadline = context
        .original
        .snapshot()
        .required_deadline()
        .map_err(|_| invalid("deadline"))?;
    let value = unified::run(&legs, &request, deadline).await;
    context.recheck(stored)?;
    let bytes = crate::task_server::browser::codec::encode_response(
        &value,
        context.resources.policy.content.max_output_bytes,
    )?;
    Ok(crate::mcp_output::typed(serde_json::from_slice::<Value>(
        &bytes,
    )?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_catalog_requires_exact_known_sets() {
        let base = catalog();
        let complete = potential_catalog();
        assert_eq!(base.len(), 8);
        assert_eq!(complete.len(), 13);
        let names = |tools: &[Tool]| tools.iter().map(|t| t.name.to_string()).collect::<Vec<_>>();
        let complete_names = names(&complete);
        assert!(catalog_from_names(complete_names.iter().rev().map(String::as_str)).is_some());
        assert!(catalog_from_names(complete_names.iter().take(12).map(String::as_str)).is_none());
        let mut duplicate = names(&base);
        duplicate[3] = duplicate[0].clone();
        assert!(catalog_from_names(duplicate.iter().map(String::as_str)).is_none());
        assert!(catalog_from_names([PROJECTS, LIST, GET, "graphit_ast_write"]).is_none());
    }
}
