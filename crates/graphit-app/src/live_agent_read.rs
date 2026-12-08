//! Request-owned Knowledge reads shared by Live MCP and the historical viewer.
//! Source tuples and persisted observations never substitute for authorization.
#![cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
mod reference;
use crate::{
    foreground_knowledge,
    knowledge_live::{
        Access, ArtifactSelection, LiveSessionService, ProjectSelection as LiveProject,
        ReadContextsSnapshot,
    },
    live_agent_contexts::{self as contexts, CapturedKnowledgeContext, EvidenceDocument},
    live_agent_tools::Error,
    reference_explorer::{self, Resources, SourceKey},
    task_server::browser::codec::AdmittedSelection,
};
use graphit_auth::{
    Permission, Principal, ProjectSelection, broker::project_access::BrokerProjectAccess,
};
use graphit_core::{
    artifact_store::PublicationScope, module_settings::Module, native_path::NativePath,
};
use graphit_hub::policy::RequestContext;
pub(crate) use reference::ReferenceLookup;
use serde_json::json;
use std::{io, num::NonZeroUsize, sync::Arc};

pub(crate) enum Command {
    Viewer,
    Heads,
    Page(String),
    Search(foreground_knowledge::search::Input),
    Evidence(String),
}
pub(crate) enum Output {
    Bytes(Vec<u8>),
    Evidence(Option<Box<EvidenceDocument>>),
}
pub(crate) struct ReadContext<'a> {
    pub(crate) resources: &'a Resources<'a>,
    pub(crate) backend: &'a BrokerProjectAccess,
    /// The signed-in Web user.
    pub(crate) principal: &'a Principal,
    pub(crate) original: &'a RequestContext<'a>,
    pub(crate) access: &'a Access<'a>,
    /// The project whose own Knowledge the run reads.
    pub(crate) project: &'a LiveProject,
    /// A Live run's session and its stored contexts; an Answer refinement has none.
    pub(crate) live: Option<(&'a LiveSessionService, &'a ReadContextsSnapshot)>,
    pub(crate) model: Option<&'a Arc<crate::foreground_memory_jobs::MemoryJobResources>>,
}
impl ReadContext<'_> {
    pub(crate) fn check(&self) -> Result<(), Error> {
        self.resources.check(self.original)?;
        self.access.read()?;
        Ok(())
    }
    pub(crate) fn check_current(&self) -> Result<(), Error> {
        self.check()?;
        let Some((live, stored)) = self.live else {
            return Ok(());
        };
        let current = live
            .read_contexts(
                self.access,
                &stored.session.id,
                &stored.session.cursor.generation,
            )
            .map_err(Error::Live)?;
        if current.session.project != stored.session.project
            || current.session.artifacts != stored.session.artifacts
            || current.contexts != stored.contexts
        {
            return Err(Error::ContextChanged);
        }
        Ok(())
    }
    fn require_selection(&self, selection: &ArtifactSelection) -> Result<(), Error> {
        if selection == &contexts::project_selection(self.project) {
            return Ok(());
        }
        let Some((_, stored)) = self.live else {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied).into());
        };
        if !stored.session.artifacts.contains(selection)
            || stored
                .contexts
                .selected
                .iter()
                .filter(|context| &context.selection == selection)
                .count()
                != 1
        {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied).into());
        }
        Ok(())
    }
}
pub(crate) fn resources<'a>(r: &Resources<'a>) -> Resources<'a> {
    Resources {
        server: r.server,
        native_http: r.native_http,
        native_allow_loopback_http: r.native_allow_loopback_http,
        native_verifiers: r.native_verifiers,
        live_projects: r.live_projects,
        auth: r.auth,
        policy: r.policy,
        stop: r.stop,
        projects: r.projects,
        current: r.current,
    }
}
fn invalid(code: &'static str) -> Error {
    reference_explorer::Failure::Invalid(code).into()
}

async fn evidence(
    context: &ReadContext<'_>,
    capture: Option<&CapturedKnowledgeContext<'_>>,
    slug: &str,
) -> Result<Output, Error> {
    let page = if let Some(capture) = capture {
        capture
            .page(
                slug,
                foreground_knowledge::limits(context.resources.policy)
                    .map_err(foreground_knowledge::Failure::from)
                    .map_err(Error::Knowledge)?,
                NonZeroUsize::new(20).expect("positive page size"),
            )
            .await?
    } else {
        None
    };
    Ok(Output::Evidence(page.map(Box::new)))
}

pub(crate) async fn read(
    context: &ReadContext<'_>,
    selection: &ArtifactSelection,
    command: Command,
) -> Result<Output, Error> {
    context.check()?;
    context.require_selection(selection)?;
    // The project and imported readers contain independent native query state.
    // Box the selected branch instead of carrying both states in this dispatcher.
    let output = if selection.source == "project" {
        Box::pin(project(context, selection, command)).await
    } else if matches!(selection.source.as_str(), "hub" | "published") {
        Box::pin(imported(context, selection, command)).await
    } else {
        return Err(invalid("unsupported_live_context"));
    };
    context.check()?;
    output
}
async fn project(
    context: &ReadContext<'_>,
    selection: &ArtifactSelection,
    command: Command,
) -> Result<Output, Error> {
    let r = context.resources;
    if selection.artifact_type != "knowledge"
        || selection.project_id.as_deref() != Some(selection.id.as_str())
        || selection.instance_id.is_some()
        || selection.project_kind.is_some()
    {
        return Err(invalid("selected_context_changed"));
    }
    let mut matches = r
        .projects
        .iter()
        .enumerate()
        .filter(|(_, (_, id, version))| {
            id.to_string() == selection.id && version.version() == selection.version
        });
    let (index, selected) = matches
        .next()
        .ok_or_else(|| invalid("selection_unavailable"))?;
    if matches.next().is_some() {
        return Err(invalid("selection_ambiguous"));
    }
    r.require_active(selected)?;
    let (paths, id, version) = selected;
    let scope = PublicationScope::project(paths, *id)?;

    let read = r
        .auth
        .issuer()
        .broker_project(
            context.principal,
            context.backend,
            ProjectSelection {
                scope: &scope,
                version,
            },
            Permission::Read(Module::Knowledge),
            context.original,
        )
        .await
        .map_err(reference_explorer::Failure::from)?;
    let admitted = AdmittedSelection {
        project_dir: NativePath::new(paths.root().to_owned())?,
        project_id: *id,
        project_version: version.version().to_owned(),
    };
    let query = match command {
        command @ (Command::Evidence(_) | Command::Viewer) => {
            let selector = contexts::ContextSelection {
                selection,
                source: SourceKey::ProjectKnowledge,
                imported: None,
                published: None,
                project_index: Some(index),
            };
            let capture =
                contexts::capture_project_optional(&selector, context.original.snapshot(), &read)
                    .await?;
            context.require_selection(selection)?;
            let output = match command {
                Command::Evidence(slug) => evidence(context, capture.as_ref(), &slug).await?,
                Command::Viewer => Output::Bytes(serde_json::to_vec(&admitted)?),
                _ => return Err(invalid("invalid_live_read")),
            };
            r.require_active(selected)?;
            return Ok(output);
        }
        Command::Heads => foreground_knowledge::Query::Heads,
        Command::Page(slug) => {
            foreground_knowledge::Query::Page(serde_json::from_value(json!({"slug":slug}))?)
        }
        Command::Search(input) => foreground_knowledge::Query::Search(input),
    };
    let bytes = foreground_knowledge::read(
        context.original,
        &read,
        r.policy,
        &admitted,
        query,
        context.model.map(Arc::as_ref),
        &foreground_knowledge::search::BrowserSearchContext {
            server: r.server,
            auth: r.auth,
            project: paths,
            verifiers: r.native_verifiers,
        },
    )
    .await
    .map_err(Error::Knowledge)?;
    context.require_selection(selection)?;
    r.require_active(selected)?;
    Ok(Output::Bytes(bytes))
}
async fn imported(
    context: &ReadContext<'_>,
    selection: &ArtifactSelection,
    command: Command,
) -> Result<Output, Error> {
    let r = context.resources;
    let read = context.principal;
    read.authorize_imported(Module::Hub)
        .map_err(reference_explorer::Failure::from)?;
    let selectors = contexts::select_contexts(r, read, std::iter::once(selection))?;
    let selected = selectors
        .first()
        .ok_or_else(|| invalid("selected_context_unavailable"))?;
    if !matches!(command, Command::Evidence(_) | Command::Viewer) {
        return imported_query(context, selected, command).await;
    }
    read.authorize_imported(Module::Knowledge)
        .map_err(reference_explorer::Failure::from)?;
    let imported_policy = r
        .policy
        .imported_knowledge
        .as_ref()
        .ok_or_else(|| invalid("selected_context_unavailable"))?;
    let registry = &imported_policy;
    let (id, version) = selected
        .imported
        .as_ref()
        .ok_or_else(|| invalid("selected_context_changed"))?;
    let remote = crate::remote_native_mount::Selection::select(
        read,
        graphit_hub::ArtifactType::Knowledge,
        context.original,
        registry,
        id,
        version,
        selected.published.as_ref(),
        r.auth.issuer(),
        r.native_http,
        r.native_allow_loopback_http,
        crate::native_publication::metadata_limits(
            r.policy.content,
            registry.limits().projection(),
        ),
    )
    .await
    .map_err(io::Error::other)?;
    let output = if let Some(selection_remote) = remote {
        let lease = r
            .auth
            .issuer()
            .provider_service(
                read,
                graphit_auth::ServicePurpose::HubRead,
                selection_remote.record().provider_name(),
            )
            .map_err(io::Error::other)?;
        let opened = crate::source_server::remote_native::open(
            selection_remote,
            &lease,
            r.native_http,
            r.native_allow_loopback_http,
            crate::native_publication::metadata_limits(
                r.policy.content,
                registry.limits().projection(),
            ),
        )
        .await
        .map_err(io::Error::other)?;
        let pin = opened
            .mount
            .wiki(&opened.selection, &lease)
            .await
            .map_err(io::Error::other)?;
        let capture = contexts::capture_remote_imported(selected, &opened, &pin, &lease).await?;
        captured_imported_query(context, selected, &capture, command).await?
    } else {
        let capture =
            contexts::capture_local_imported(selected, r, read, context.original.snapshot())
                .await?;
        captured_imported_query(context, selected, &capture, command).await?
    };
    Ok(output)
}
async fn captured_imported_query(
    context: &ReadContext<'_>,
    selected: &contexts::ContextSelection<'_>,
    capture: &CapturedKnowledgeContext<'_>,
    command: Command,
) -> Result<Output, Error> {
    context.require_selection(selected.selection)?;
    match command {
        Command::Evidence(slug) => evidence(context, Some(capture), &slug).await,
        Command::Viewer => Ok(Output::Bytes(serde_json::to_vec(
            &json!({"context":selected.selection,"source":selected.source}),
        )?)),
        _ => Err(invalid("invalid_live_read")),
    }
}
async fn imported_query(
    context: &ReadContext<'_>,
    selected: &contexts::ContextSelection<'_>,
    command: Command,
) -> Result<Output, Error> {
    let (operation, mut input) = match command {
        Command::Evidence(_) | Command::Viewer => return Err(invalid("invalid_live_read")),
        Command::Heads => (
            "imported_knowledge_heads",
            json!({"source":selected.source}),
        ),
        Command::Page(slug) => (
            "imported_knowledge_page",
            json!({"source":selected.source,"slug":slug}),
        ),
        Command::Search(search) => (
            "imported_knowledge_search",
            json!({"source":selected.source,"search":search}),
        ),
    };
    if let Some(published) = &selected.published {
        input["published"] = json!(published);
    }
    let args = reference_explorer::parse(
        &serde_json::to_vec(&json!({"input":input}))?,
        context.resources.policy.content,
        operation,
    )
    .map_err(invalid)?;
    let bytes = reference_explorer::read(
        resources(context.resources),
        args,
        context.principal,
        context.original,
        || Ok(context.model.cloned()),
    )
    .await?;
    context.require_selection(selected.selection)?;
    Ok(Output::Bytes(bytes))
}

#[derive(serde::Serialize)]
struct LiveEvidencePage {
    title: String,
    path: String,
    content: String,
    context: ArtifactSelection,
    generation: String,
    refs: contexts::EvidenceReferences,
}
#[derive(serde::Serialize)]
struct Candidate {
    title: String,
    path: String,
    context: ArtifactSelection,
}

/// Read a persisted context outside Running for the signed-in Web user.
#[expect(
    clippy::too_many_arguments,
    reason = "The viewer borrows the caller and the explicit persisted page selection without retaining another request object"
)]
pub(crate) async fn page<'a>(
    tasks: &'a crate::task_server::TaskServer,
    principal: &'a Principal,
    backend: &'a BrokerProjectAccess,
    original: &'a RequestContext<'a>,
    id: &str,
    generation: &str,
    slug: &str,
    wanted: Option<&ArtifactSelection>,
    reference: Option<&ReferenceLookup>,
) -> Result<Vec<u8>, Error> {
    let snapshot = tasks
        .record_snapshot()
        .map_err(|_| io::Error::from(io::ErrorKind::NotConnected))?;
    let resources = tasks.record_resources(&snapshot);
    resources.check(original)?;
    reference_explorer::text(slug, resources.policy.content).map_err(invalid)?;
    graphit_data::knowledge_index::validate_slug(slug).map_err(|_| invalid("invalid_arguments"))?;
    let denied = |cause| {
        original
            .check()
            .err()
            .unwrap_or_else(|| io::Error::new(io::ErrorKind::PermissionDenied, cause))
    };
    principal.user().map_err(denied)?;
    graphit_auth::authorize(principal, Permission::ReadUser).map_err(denied)?;
    graphit_auth::authorize(principal, Permission::Read(Module::Knowledge)).map_err(denied)?;
    let access = Access::user(principal, original)?;
    let live = tasks
        .live_sessions()
        .ok_or_else(|| io::Error::from(io::ErrorKind::Unsupported))?;
    let stored = live
        .read_contexts(&access, id, generation)
        .map_err(Error::Live)?;
    let context = ReadContext {
        resources: &resources,
        backend,
        principal,
        original,
        access: &access,
        project: &stored.session.project,
        live: Some((live, &stored)),
        model: None,
    };
    let default = contexts::project_selection(&stored.session.project);
    let selections = if let Some(wanted) = wanted {
        if wanted.artifact_type != "knowledge" {
            return Err(invalid("selected_context_changed"));
        }
        context.require_selection(wanted)?;
        vec![wanted]
    } else {
        let mut selections = vec![&default];
        for selected in stored
            .contexts
            .selected
            .iter()
            .filter(|selected| selected.selection.artifact_type == "knowledge")
        {
            if !selections.contains(&&selected.selection) {
                selections.push(&selected.selection);
            }
        }
        selections
    };
    if let Some(reference) = reference {
        return reference::resolve(&context, selections, slug, generation, reference).await;
    }
    let mut candidates = Vec::new();
    let mut only = None;
    for selection in selections {
        let Output::Evidence(found) =
            read(&context, selection, Command::Evidence(slug.to_owned())).await?
        else {
            return Err(invalid("invalid_live_read"));
        };
        if let Some(found) = found {
            candidates.push(Candidate {
                title: found.document.title.clone(),
                path: found.document.slug.clone(),
                context: selection.clone(),
            });
            if candidates.len() == 1 {
                only = Some((selection.clone(), found));
            } else {
                only = None;
            }
        }
    }
    context.check_current()?;
    let maximum = resources.policy.content.max_output_bytes;
    if candidates.is_empty() {
        return Err(io::Error::from(io::ErrorKind::NotFound).into());
    }
    if candidates.len() > 1 {
        return crate::task_server::browser::codec::encode_response(
            &json!({"generation":generation,"candidates":candidates}),
            maximum,
        )
        .map_err(Error::from);
    }
    let (selection, found) = only.ok_or_else(|| invalid("invalid_live_read"))?;
    let document = found.document;
    crate::task_server::browser::codec::encode_response(
        &LiveEvidencePage {
            title: document.title,
            path: document.slug,
            content: document.body,
            context: selection,
            generation: generation.to_owned(),
            refs: found.refs,
        },
        maximum,
    )
    .map_err(Error::from)
}
