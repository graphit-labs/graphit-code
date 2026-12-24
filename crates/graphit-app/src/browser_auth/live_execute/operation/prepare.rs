//! Live run preparation: authorized sources stay borrowed until native completion.
use super::*;
use crate::{
    knowledge_live::{
        CapturedArtifact, EventData, LiveError, LiveSessionService, Preparation, PreparedSelection,
    },
    live_agent_ast as ast, live_agent_contexts as contexts,
    live_agent_preparation::{self as text, CapturedHubText},
    reference_explorer::Resources,
};
use graphit_auth::{Permission, Principal, ProjectSelection};
use graphit_core::{artifact_store::PublicationScope, module_settings::Module};
use graphit_hub::{
    native::{
        RenderedContent,
        mcp_config::{NativeServerSpec, NativeServerTransport},
    },
    policy::HubResourcePolicy,
};
use graphit_runtime::instructions::{InstructionValue, InstructionVariable};
use std::collections::BTreeSet;

fn live_error(cause: LiveError) -> Error {
    Error::Live(cause.into())
}
#[derive(Clone, Copy, Eq, PartialEq)]
enum ContextKind {
    Knowledge,
    Ast,
}

fn denied() -> Error {
    io_failure(io::ErrorKind::PermissionDenied.into())
}

pub(super) fn replayed_turn(
    live: &LiveSessionService,
    access: &Access<'_>,
    id: &str,
    turn: Option<&SendRequest>,
) -> Result<Option<LiveSession>, Error> {
    let observation = live.observe(access, id, None).map_err(live_error)?;
    if let Some(turn) = turn
        && let Some(previous) = observation.replay.events.iter().find(|event| {
            event.turn_id.as_deref() == Some(&turn.turn_id)
                && matches!(event.data, EventData::Prompt { .. })
        })
    {
        if !matches!(&previous.data, EventData::Prompt { text } if text == &turn.text) {
            return Err(live_error(LiveError::Conflict));
        }
        return Ok(Some(observation.replay.session));
    }
    Ok(None)
}

#[expect(
    clippy::too_many_arguments,
    reason = "Preparation borrows the HTTP job, source resources, and reply owner for the same lifetime"
)]
pub(super) async fn execute<'a>(
    routes: &'a Routes,
    web_id: &'a str,
    entry: &'a Arc<Session>,
    resources: &'a Resources<'a>,
    principal: &'a Principal,
    original: &'a RequestContext<'a>,
    access: &'a Access<'a>,
    live: &'a LiveSessionService,
    session: LiveSession,
    turn: Option<SendRequest>,
    reply: &mut Option<Reply>,
) -> Result<LiveSession, Error> {
    access.write().map_err(io_failure)?;
    if let Some(replayed) = replayed_turn(live, access, &session.id, turn.as_ref())? {
        return Ok(replayed);
    }
    let selected = resources
        .projects
        .iter()
        .enumerate()
        .filter(|(_, (_, id, version))| {
            id.to_string() == session.project.project_id
                && version.version() == session.project.project_version
        })
        .collect::<Vec<_>>();
    if selected.len() != 1 {
        return Err(denied());
    }
    let selected_index = selected[0].0;
    resources
        .require_active(&resources.projects[selected_index])
        .map_err(|_| denied())?;
    let agent = routes
        .tasks
        .agent()
        .map_err(io_failure)?
        .ok_or_else(|| io_failure(io::ErrorKind::Unsupported.into()))?;
    let service = agent
        .service()
        .ok_or_else(|| io_failure(io::ErrorKind::Unsupported.into()))?;
    // Live runs on the default agent; a session made for another agent cannot continue.
    if session.binding != resources.policy.binding || session.binding != service.binding() {
        return Err(io_failure(io::ErrorKind::Unsupported.into()));
    }
    principal
        .authorize_imported(Module::Hub)
        .map_err(|_| denied())?;
    let hub = principal;
    let registry = resources
        .policy
        .imported_knowledge
        .as_ref()
        .ok_or_else(|| io_failure(io::ErrorKind::Unsupported.into()))?;
    let (_, config, instructions) = routes
        .tasks
        .live_configuration(None, original.snapshot())
        .map_err(io_failure)?;
    let policy = HubResourcePolicy::resolve(&config)
        .map_err(|cause| io_failure(io::Error::new(io::ErrorKind::InvalidData, cause)))?;
    let selections = std::iter::once(&session.agent)
        .chain(
            session
                .artifacts
                .iter()
                .filter(|item| matches!(item.artifact_type.as_str(), "agent" | "skill" | "rule")),
        )
        .collect::<Vec<_>>();
    let knowledge_selections = contexts::select_contexts(
        resources,
        hub,
        session
            .artifacts
            .iter()
            .filter(|item| item.artifact_type == "knowledge"),
    )
    .map_err(io_failure)?;
    let ast_source = routes.source.as_ref();
    let ast_selections = if session
        .artifacts
        .iter()
        .any(|item| item.artifact_type == "ast")
    {
        ast::select_contexts(
            resources,
            hub,
            ast_source.ok_or_else(|| io_failure(io::ErrorKind::Unsupported.into()))?,
            session
                .artifacts
                .iter()
                .filter(|item| item.artifact_type == "ast"),
        )
        .map_err(io_failure)?
    } else {
        Vec::new()
    };
    let ast_graph = ast_source
        .filter(|_| !ast_selections.is_empty())
        .map(crate::source_server::SourceServer::graph_server);
    let imported = |selected: bool, module| -> Result<Option<&Principal>, Error> {
        if !selected {
            return Ok(None);
        }
        principal.authorize_imported(module).map_err(|_| denied())?;
        Ok(Some(principal))
    };
    let ast_read = imported(
        ast_selections
            .iter()
            .any(|selected| selected.imported.is_some()),
        Module::Ast,
    )?;
    let knowledge_read = imported(
        knowledge_selections
            .iter()
            .any(|selected| selected.imported.is_some()),
        Module::Knowledge,
    )?;
    let mut project_indices = BTreeSet::new();
    let mut project_requests = vec![(selected_index, Module::Knowledge)];
    project_indices.insert(selected_index);
    let mut text_projects = Vec::with_capacity(selections.len());
    for selection in &selections {
        let metadata = text::installed_metadata(
            hub,
            registry,
            selection,
            session.binding,
            original.snapshot(),
        )
        .map_err(io_failure)?;
        let source = &metadata.original_source;
        let index = if source
            .directory()
            .as_path()
            .starts_with(hub.installation().owner_root())
        {
            None
        } else {
            let matching = resources
                .projects
                .iter()
                .enumerate()
                .filter(|(_, (paths, id, _))| {
                    *id == source.producer()
                        && source.root().as_path().starts_with(paths.root())
                        && source.directory().as_path().starts_with(paths.root())
                })
                .collect::<Vec<_>>();
            if matching.len() != 1 {
                return Err(denied());
            }
            let index = matching[0].0;
            resources
                .require_active(&resources.projects[index])
                .map_err(|_| denied())?;
            project_indices.insert(index);
            if !project_requests.contains(&(index, Module::Hub)) {
                project_requests.push((index, Module::Hub));
            }
            Some(index)
        };
        text_projects.push(index);
    }
    for selection in &knowledge_selections {
        if let Some(index) = selection.project_index {
            project_indices.insert(index);
            if !project_requests.contains(&(index, Module::Knowledge)) {
                project_requests.push((index, Module::Knowledge));
            }
        }
    }
    for selection in &ast_selections {
        if let Some(index) = selection.project_index {
            project_indices.insert(index);
            if !project_requests.contains(&(index, Module::Ast)) {
                project_requests.push((index, Module::Ast));
            }
        }
    }
    let mut scopes = Vec::with_capacity(project_indices.len());
    for index in project_indices {
        let (paths, id, _) = &resources.projects[index];
        resources
            .require_active(&resources.projects[index])
            .map_err(|_| denied())?;
        let scope = PublicationScope::project(paths, *id).map_err(io_failure)?;
        scopes.push((index, scope));
    }
    let mut admissions = Vec::with_capacity(project_requests.len());
    for (index, module) in &project_requests {
        let (_, scope) = scopes
            .iter()
            .find(|(actual, _)| actual == index)
            .ok_or_else(|| io_failure(io::ErrorKind::InvalidData.into()))?;
        let admission = resources
            .auth
            .issuer()
            .broker_project(
                principal,
                &routes.backend,
                ProjectSelection {
                    scope,
                    version: &resources.projects[*index].2,
                },
                Permission::Read(*module),
                original,
            )
            .await
            .map_err(|_| denied())?;
        admissions.push((*index, *module, admission));
    }
    let texts = selections
        .iter()
        .zip(&text_projects)
        .map(|(selection, index)| {
            let admission = index.and_then(|index| {
                admissions
                    .iter()
                    .find(|(actual, module, _)| *actual == index && *module == Module::Hub)
                    .map(|(_, _, grant)| grant)
            });
            text::capture_text(
                hub,
                registry,
                &policy,
                selection,
                session.binding,
                admission,
                original.snapshot(),
            )
            .map_err(io_failure)
        })
        .collect::<Result<Vec<CapturedHubText>, Error>>()?;
    // Each vector is owned before values that borrow it: no self-referential lease object.
    let mut remote_selections = Vec::new();
    if let Some(read) = knowledge_read {
        for (index, selected) in knowledge_selections.iter().enumerate() {
            let Some((id, version)) = &selected.imported else {
                continue;
            };
            if let Some(selection) = crate::remote_native_mount::Selection::select(
                read,
                graphit_hub::ArtifactType::Knowledge,
                original,
                registry,
                id,
                version,
                selected.published.as_ref(),
                resources.auth.issuer(),
                resources.native_http,
                resources.native_allow_loopback_http,
                crate::native_publication::metadata_limits(
                    resources.policy.content,
                    registry.limits().projection(),
                ),
            )
            .await
            .map_err(|cause| io_failure(io::Error::other(cause)))?
            {
                remote_selections.push((ContextKind::Knowledge, index, selection));
            }
        }
    }
    if let Some(read) = ast_read {
        let source = ast_source.ok_or_else(denied)?;
        let registry = &source.policy().registry;
        for (index, selected) in ast_selections.iter().enumerate() {
            let Some((id, version)) = &selected.imported else {
                continue;
            };
            if let Some(selection) = crate::remote_native_mount::Selection::select(
                read,
                graphit_hub::ArtifactType::Ast,
                original,
                registry,
                id,
                version,
                selected.published.as_ref(),
                resources.auth.issuer(),
                resources.native_http,
                resources.native_allow_loopback_http,
                crate::native_publication::metadata_limits(
                    source.policy().content,
                    registry.limits().projection(),
                ),
            )
            .await
            .map_err(|cause| io_failure(io::Error::other(cause)))?
            {
                remote_selections.push((ContextKind::Ast, index, selection));
            }
        }
    }
    let mut remote_leases = Vec::with_capacity(remote_selections.len());
    for (_, _, selection) in &remote_selections {
        let service = resources
            .auth
            .issuer()
            .provider_service(
                principal,
                graphit_auth::ServicePurpose::HubRead,
                selection.record().provider_name(),
            )
            .map_err(|cause| io_failure(io::Error::other(cause)))?;
        remote_leases.push(service);
    }
    let mut remote_opened = Vec::with_capacity(remote_selections.len());
    let metadata_limits = crate::native_publication::metadata_limits(
        resources.policy.content,
        registry.limits().projection(),
    );
    for ((kind, index, selection), lease) in remote_selections.into_iter().zip(&remote_leases) {
        let metadata_limits = if kind == ContextKind::Ast {
            let policy = ast_source.ok_or_else(denied)?.policy();
            crate::native_publication::metadata_limits(
                policy.content,
                policy.registry.limits().projection(),
            )
        } else {
            metadata_limits
        };
        let opened = crate::source_server::remote_native::open(
            selection,
            lease,
            resources.native_http,
            resources.native_allow_loopback_http,
            metadata_limits,
        )
        .await
        .map_err(|cause| io_failure(io::Error::other(cause)))?;
        remote_opened.push((kind, index, opened));
    }
    let mut remote_pins = Vec::new();
    for (remote, ((kind, _, opened), lease)) in remote_opened.iter().zip(&remote_leases).enumerate()
    {
        if *kind == ContextKind::Knowledge {
            remote_pins.push((
                remote,
                opened
                    .mount
                    .wiki(&opened.selection, lease)
                    .await
                    .map_err(|cause| io_failure(io::Error::other(cause)))?,
            ));
        }
    }
    let mut knowledge_contexts = Vec::with_capacity(knowledge_selections.len());
    for (index, selected) in knowledge_selections.iter().enumerate() {
        let context = if let Some(project) = selected.project_index {
            let read = admissions
                .iter()
                .find(|(actual, module, _)| *actual == project && *module == Module::Knowledge)
                .map(|(_, _, read)| read)
                .ok_or_else(denied)?;
            contexts::capture_project(selected, original.snapshot(), read).await
        } else if let Some(remote) = remote_opened
            .iter()
            .position(|(kind, actual, _)| *kind == ContextKind::Knowledge && *actual == index)
        {
            contexts::capture_remote_imported(
                selected,
                &remote_opened[remote].2,
                &remote_pins
                    .iter()
                    .find(|(actual, _)| *actual == remote)
                    .ok_or_else(denied)?
                    .1,
                &remote_leases[remote],
            )
            .await
        } else {
            contexts::capture_local_imported(
                selected,
                resources,
                knowledge_read.ok_or_else(denied)?,
                original.snapshot(),
            )
            .await
        }
        .map_err(io_failure)?;
        knowledge_contexts.push(context);
    }
    let mut ast_contexts = Vec::with_capacity(ast_selections.len());
    for (index, selected) in ast_selections.iter().enumerate() {
        let source = ast_source.ok_or_else(denied)?;
        let graph = ast_graph.as_ref().ok_or_else(denied)?;
        let context = if let Some(project) = selected.project_index {
            let read = admissions
                .iter()
                .find(|(actual, module, _)| *actual == project && *module == Module::Ast)
                .map(|(_, _, read)| read)
                .ok_or_else(denied)?;
            ast::capture_project(
                selected,
                &resources.projects[project],
                graph,
                source,
                read,
                resources.auth.installation(),
                original,
            )
            .await
        } else if let Some(remote) = remote_opened
            .iter()
            .position(|(kind, actual, _)| *kind == ContextKind::Ast && *actual == index)
        {
            ast::capture_remote_imported(
                selected,
                graph,
                source,
                &remote_opened[remote].2,
                &remote_leases[remote],
                ast_read.ok_or_else(denied)?,
            )
            .await
        } else {
            ast::capture_local_imported(
                selected,
                graph,
                source,
                ast_read.ok_or_else(denied)?,
                original,
            )
            .await
        }
        .map_err(io_failure)?;
        ast_contexts.push(context);
    }
    let (installation, _, _) = routes
        .tasks
        .live_configuration(None, original.snapshot())
        .map_err(io_failure)?;
    // Only Kiro runs a read-only profile with exact MCP grants; the other agents get the Hub
    // agent as the run's instructions, and their driver enforces read-only.
    let profile = if session.binding == graphit_hub::NativeBinding::KiroV3 {
        let plan = NativeServerSpec {
            name: installation.brand().key().into(),
            transport: NativeServerTransport::Stdio {
                command: installation.brand().binary_name().into(),
                args: vec!["mcp".into(), "--stdio".into(), "--live-user".into()],
                env: Default::default(),
                env_vars: crate::project_hook_install::client::mcp_environment_variables(
                    installation.brand(),
                    session.binding,
                )
                .map_err(io_failure)?,
                cwd: None,
            },
        }
        .plan(session.binding)
        .map_err(|cause| io_failure(io::Error::new(io::ErrorKind::InvalidInput, cause)))?;
        Some(plan)
    } else {
        None
    };
    let brand = installation.brand().key();
    let knowledge_tools = [
        crate::live_agent_tools::PROJECTS,
        crate::live_agent_tools::LIST,
        crate::live_agent_tools::GET,
        crate::live_agent_tools::SEARCH,
    ];
    let ast_tools = if ast_contexts.is_empty() {
        &[][..]
    } else {
        &[
            "graphit_ast_source",
            "graphit_ast_schema",
            "graphit_ast_query",
            "graphit_ast_search",
            "graphit_ast_reach",
        ][..]
    };
    let variables = [
        InstructionVariable {
            name: "brand",
            value: InstructionValue::Text(brand),
        },
        InstructionVariable {
            name: "brand_display",
            value: InstructionValue::Text(brand),
        },
        InstructionVariable {
            name: "mcp_server_name",
            value: InstructionValue::Text(brand),
        },
        InstructionVariable {
            name: "mcp_tool_projects",
            value: InstructionValue::Text(crate::live_agent_tools::PROJECTS),
        },
        InstructionVariable {
            name: "mcp_tool_knowledge_list",
            value: InstructionValue::Text(crate::live_agent_tools::LIST),
        },
        InstructionVariable {
            name: "mcp_tool_knowledge_get",
            value: InstructionValue::Text(crate::live_agent_tools::GET),
        },
        InstructionVariable {
            name: "mcp_tool_knowledge_search",
            value: InstructionValue::Text(crate::live_agent_tools::SEARCH),
        },
        InstructionVariable {
            name: "live_knowledge_tools",
            value: InstructionValue::TextList(&knowledge_tools),
        },
        InstructionVariable {
            name: "live_search_tool",
            value: InstructionValue::Text(crate::live_agent_tools::SEARCH_ALL),
        },
        InstructionVariable {
            name: "mcp_tool_search",
            value: InstructionValue::Text(crate::live_agent_tools::SEARCH_ALL),
        },
        InstructionVariable {
            name: "live_answer_tools",
            value: InstructionValue::TextList(&crate::live_agent_tools::ANSWERS),
        },
        InstructionVariable {
            name: "live_ast_tools",
            value: InstructionValue::TextList(ast_tools),
        },
    ];
    let markdown = texts
        .iter()
        .map(|captured| {
            let source = captured
                .markdown(policy.content().max_input_bytes)
                .map_err(io_failure)?;
            text::render_markdown(&source, &variables, instructions, original.snapshot())
                .map_err(io_failure)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let rules = texts
        .iter()
        .zip(&markdown)
        .filter(|(captured, _)| captured.selection.artifact_type == "rule")
        .map(|(_, body)| body.as_str())
        .collect::<Vec<_>>();
    let instruction_sources = crate::instruction_overrides::InstructionSources::capture_project(
        resources.auth.issuer(),
        &resources.projects[selected_index].0,
        original,
    )
    .map_err(io_failure)?;
    let rendered = texts
        .iter()
        .zip(&markdown)
        .map(|(captured, body)| {
            match captured.selection.artifact_type.as_str() {
                "agent" => captured
                    .render_agent(
                        body,
                        &rules,
                        session.binding,
                        profile.as_ref(),
                        !ast_contexts.is_empty(),
                        &policy,
                        instructions,
                        original,
                        &instruction_sources,
                    )
                    .map(Some),
                "skill" => captured
                    .render_skill(body, session.binding, &policy, original.snapshot())
                    .map(Some),
                "rule" => Ok(None),
                _ => Err(io::ErrorKind::InvalidInput.into()),
            }
            .map_err(io_failure)
        })
        .collect::<Result<Vec<Option<RenderedContent>>, _>>()?;
    // Run eligibility is independent of data-source permissions. Each MCP read
    // authorizes itself and compares its actual captured stamp.
    let allowed = || {
        !entry.cancelled.is_cancelled()
            && !routes.sessions.0.stop.is_cancelled()
            && resources.check(original).is_ok()
            && resources
                .require_active(&resources.projects[selected_index])
                .is_ok()
            && admissions
                .iter()
                .filter(|(_, module, _)| *module == Module::Hub)
                .all(|(index, _, _)| {
                    resources
                        .require_active(&resources.projects[*index])
                        .is_ok()
                })
    };
    // These sources really participated in preparation. Check them at Ready
    // and before spawning, without turning them into a gate for unrelated reads.
    let prepared_sources = || {
        allowed()
            && admissions.iter().all(|(index, _, _)| {
                resources
                    .require_active(&resources.projects[*index])
                    .is_ok()
            })
            && knowledge_contexts
                .iter()
                .all(|context| context.recheck().is_ok())
            && ast_contexts.iter().all(|context| context.recheck().is_ok())
    };
    let artifacts = session
        .artifacts
        .iter()
        .map(|selection| {
            if selection.artifact_type == "knowledge" {
                return knowledge_contexts
                    .iter()
                    .find(|context| context.selected().selection == selection)
                    .map(|context| context.prepared())
                    .ok_or_else(|| io_failure(io::ErrorKind::InvalidData.into()));
            }
            if selection.artifact_type == "ast" {
                return ast_contexts
                    .iter()
                    .find(|context| context.selection() == selection)
                    .map(|context| context.prepared())
                    .ok_or_else(|| io_failure(io::ErrorKind::InvalidData.into()));
            }
            let index = texts
                .iter()
                .position(|text| &text.selection == selection)
                .ok_or_else(|| io_failure(io::ErrorKind::Unsupported.into()))?;
            let captured = &texts[index];
            let artifact = CapturedArtifact {
                selection,
                reader: &captured.reader,
            };
            match selection.artifact_type.as_str() {
                "rule" => Ok(PreparedSelection::InlineRule(artifact)),
                "agent" | "skill" => Ok(PreparedSelection::NativeText {
                    artifact,
                    source_entry: captured.source_entry(),
                    rendered: rendered[index]
                        .as_ref()
                        .ok_or_else(|| io_failure(io::ErrorKind::InvalidData.into()))?,
                }),
                _ => Err(io_failure(io::ErrorKind::InvalidInput.into())),
            }
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let session = live
        .prepare(
            access,
            &session.id,
            Preparation {
                agent: CapturedArtifact {
                    selection: &texts[0].selection,
                    reader: &texts[0].reader,
                },
                agent_source_entry: texts[0].source_entry(),
                rendered: rendered[0]
                    .as_ref()
                    .ok_or_else(|| io_failure(io::ErrorKind::InvalidData.into()))?,
                artifacts: &artifacts,
                allowed: &prepared_sources,
            },
        )
        .map_err(live_error)?;
    for captured in &texts {
        captured
            .recheck(registry, session.binding)
            .map_err(io_failure)?;
    }
    let instructions_text = match (&profile, &rendered[0]) {
        (None, Some(agent)) => Some(
            String::from_utf8(agent.bytes.clone())
                .map_err(|cause| io_failure(io::Error::new(io::ErrorKind::InvalidData, cause)))?,
        ),
        _ => None,
    };
    // Native files now own the rendered bytes; keep authority and pins, release text buffers.
    drop(artifacts);
    drop(rendered);
    drop(rules);
    drop(markdown);
    access.read().map_err(io_failure)?;
    if !prepared_sources() {
        return Err(denied());
    }
    let Some(turn) = turn else {
        if let Some(reply) = reply.take() {
            let _ = reply.send(Ok(session.clone()));
        }
        return Ok(session);
    };
    let mut route = {
        let snapshot = live
            .read_contexts(access, &session.id, &session.cursor.generation)
            .map_err(live_error)?;
        if snapshot.session != session {
            return Err(live_error(crate::knowledge_live::LiveError::Conflict));
        }
        routes
            .mcp
            .begin_run(super::super::super::live_mcp::Registration {
                sessions: &routes.sessions,
                web_session: web_id,
                entry: Arc::clone(entry),
                session: &snapshot.session,
                read_contexts: &snapshot.contexts,
                turn: &turn,
                principal,
                original,
            })
            .await
            .map_err(io_failure)?
    };
    let person = routes
        .tasks
        .person(principal, &routes.backend, original)
        .await
        .map_err(Error::Keys)?;
    if let Some(refused) = person.refused(session.binding) {
        return Err(Error::Unusable(refused));
    }
    let launch = route
        .launch(
            principal,
            original,
            routes.address,
            &installation,
            &routes.executable,
        )
        .map_err(io_failure)?
        .with_person(person)
        .with_instructions(instructions_text);
    let model = routes.tasks.memory_model().map_err(io_failure)?;
    if !prepared_sources() {
        return Err(denied());
    }
    if let Some(reply) = reply.take() {
        let _ = reply.send(Ok(session.clone()));
    }
    let selected_contexts = knowledge_contexts
        .iter()
        .map(|context| context.selected())
        .collect::<Vec<_>>();
    let finish = route.stop_handle();
    let serving = route.serve(super::super::super::live_mcp::RunContext {
        resources,
        backend: &routes.backend,
        original,
        access,
        served: super::super::super::live_mcp::Served::Live {
            live,
            session: &session,
            turn: &turn,
        },
        selected: &selected_contexts,
        source: ast_source,
        ast: &ast_selections,
        model: model.as_ref(),
        allowed: &allowed,
    });
    let answers =
        routes
            .tasks
            .answer_write_limits()
            .ok()
            .map(|limits| crate::live_answers::LiveAnswers {
                limits,
                embeddings: Some(routes.tasks.clone()),
            });
    let running = live.run_turn(
        access,
        &session.id,
        &turn,
        service,
        &allowed,
        Some(&launch),
        answers.as_ref(),
    );
    tokio::pin!(serving, running);
    let receipt = tokio::select! {
        result = &mut running => {
            finish.stop();
            let closed = serving.await;
            let receipt = result.map_err(live_error)?;
            closed.map_err(io_failure)?;
            receipt
        },
        result = &mut serving => {
            original.cancellation().cancel();
            let native = running.await;
            result.map_err(io_failure)?;
            native.map_err(live_error)?
        }
    };
    if let Some(cause) = receipt.persistence_error {
        return Err(live_error(cause));
    }
    Ok(live
        .observe(access, &session.id, None)
        .map_err(live_error)?
        .replay
        .session)
}
