//! Live selection metadata. A catalogue entry never grants access to its source.
#![cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
use crate::{
    agent_service::{AgentAvailability, AgentInfo, Unavailable},
    knowledge_live::{ArtifactSelection, ProjectSelection},
    reference_explorer::{self, Failure},
    task_server::TaskServer,
};
use axum::{
    Json,
    response::{IntoResponse, Response},
};
use graphit_auth::{
    AuthError, Permission, Principal, ProjectSelection as AuthProjectSelection,
    broker::project_access::{BrokerProjectAccess, BrokerProjectError},
};
use graphit_core::{
    artifact_store::{PublicationScope, StoreOwner},
    module_settings::Module,
    project_identity::ProjectIdentityStore,
};
use graphit_hub::{
    ArtifactType, InstallationTarget, NativeBinding, SourceOrigin, SourceRef,
    policy::RequestContext,
    registry::{HubScope, InstalledBackend, InstalledPayload},
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize)]
struct Catalog {
    entries: Vec<Entry>,
    errors: Vec<String>,
    projects: Vec<ProjectSelection>,
    bindings: Vec<Binding>,
}

#[derive(Serialize)]
struct Entry {
    id: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    project_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tags: Option<Vec<String>>,
    #[serde(rename = "type")]
    artifact_type: String,
    #[serde(rename = "ref")]
    reference: ArtifactSelection,
    #[serde(rename = "sourceLabel")]
    source_label: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    unavailable: Option<&'static str>,
}

/// The default agent Live runs on, with the models it lists.
#[derive(Serialize)]
struct Binding {
    #[serde(flatten)]
    agent: AgentInfo,
    models: Vec<graphit_ai::agent::Model>,
}

/// Registry namespace and complete provenance tuple; this is not a PROJECT grant.
pub(crate) fn selection(source: &SourceRef) -> ArtifactSelection {
    ArtifactSelection {
        source: "hub".into(),
        project_id: Some(source.producer().to_string()),
        instance_id: None,
        project_kind: None,
        artifact_type: source.artifact_type().as_str().into(),
        id: source.id().as_str().into(),
        version: source.version().as_str().into(),
    }
}

/// Whether `selected` names `source`: installed here, or published by its producer (the
/// provider was checked when the release was resolved with that provider's HubRead).
pub(crate) fn names(selected: &ArtifactSelection, source: &SourceRef) -> bool {
    let installed = selection(source);
    if selected.source == "published" {
        *selected
            == ArtifactSelection {
                source: selected.source.clone(),
                instance_id: selected.instance_id.clone(),
                ..installed
            }
    } else {
        *selected == installed
    }
}

pub(crate) fn failure(error: Failure) -> Box<Response> {
    let (status, code) = error.response();
    Box::new((status, Json(serde_json::json!({"error":{"code":code}}))).into_response())
}

/// The configured agent, whether Live can drive it, and its models (listed once per daemon).
async fn binding(
    binding: NativeBinding,
    available: Option<&AgentAvailability>,
    cwd: &std::path::Path,
    person: Option<&crate::ai_keys::Person>,
) -> Binding {
    let agent = match available {
        Some(available) if available.info().binding == binding => available.info(),
        Some(_) | None => AgentAvailability::Unavailable(Unavailable::NotInstalled(binding)).info(),
    };
    let models = match available.and_then(AgentAvailability::service) {
        Some(service) if agent.available => service.models(cwd, person).await.unwrap_or_default(),
        _ => Vec::new(),
    };
    Binding { agent, models }
}

/// Read registry metadata and the PROJECT selections the Broker grants a Web user.
pub(crate) async fn read(
    tasks: &TaskServer,
    source: Option<&crate::source_server::SourceServer>,
    principal: &Principal,
    backend: &std::sync::Arc<BrokerProjectAccess>,
    original: &RequestContext<'_>,
) -> Result<Vec<u8>, Box<Response>> {
    let snapshot = tasks
        .record_snapshot()
        .map_err(|error| Box::new(error.into_response()))?;
    let resources = tasks.record_resources(&snapshot);
    resources.check(original).map_err(failure)?;
    principal
        .authorize_imported(Module::Hub)
        .map_err(|error| failure(error.into()))?;
    let imported = |module| match principal.authorize_imported(module) {
        Ok(()) => Ok(true),
        Err(AuthError::Denied) => Ok(false),
        Err(error) => Err(failure(error.into())),
    };
    let knowledge = imported(Module::Knowledge)?;
    let imported_ast = source.is_some() && imported(Module::Ast)?;
    let ast_composed = source.is_some();
    let ast_server = source.map(crate::source_server::SourceServer::graph_server);
    let mut captures = Vec::with_capacity(resources.projects.len());
    for (index, selected) in resources.projects.iter().enumerate() {
        resources.check(original).map_err(failure)?;
        if !resources.is_active(selected).map_err(failure)? {
            continue;
        }
        let scope = PublicationScope::project(&selected.0, selected.1)
            .map_err(|error| failure(Failure::Physical(error)))?;
        captures.push((index, scope));
    }
    let mut admissions = Vec::new();
    let mut heads = BTreeMap::new();
    let mut metadata = BTreeMap::new();
    let mut hub_projects = BTreeSet::new();
    let mut knowledge_projects = BTreeSet::new();
    let mut ast_projects = BTreeSet::new();
    let mut ast_heads = BTreeMap::new();
    let mut choices = BTreeMap::new();
    for (index, scope) in &captures {
        let selected = &resources.projects[*index];
        resources.require_active(selected).map_err(failure)?;
        for module in [Module::Hub, Module::Knowledge, Module::Ast] {
            if module == Module::Ast && ast_server.is_none() {
                continue;
            }
            let admission = match resources
                .auth
                .issuer()
                .broker_project(
                    principal,
                    backend,
                    AuthProjectSelection {
                        scope,
                        version: &selected.2,
                    },
                    Permission::Read(module),
                    original,
                )
                .await
            {
                Ok(admission) => admission,
                Err(
                    BrokerProjectError::Denied | BrokerProjectError::Authority(AuthError::Denied),
                ) => continue,
                Err(error) => return Err(failure(error.into())),
            };
            let knowledge = module == Module::Knowledge;
            if knowledge {
                let head = graphit_data::knowledge_embeddings::capture_native_knowledge_context(
                    original.snapshot(),
                    &admission,
                )
                .await
                .map_err(|error| failure(Failure::Physical(std::io::Error::other(error))))?;
                heads.insert(*index, head);
                knowledge_projects.insert(*index);
            } else if module == Module::Ast {
                let server = ast_server.as_ref().expect("composed AST service");
                let observed = match server
                    .open_project_search(selected, &admission, original)
                    .await
                {
                    Ok(Some((capture, pin))) => (capture, Some(pin)),
                    Ok(None) => (
                        server
                            .capture_project_read(selected, &admission, original)
                            .map_err(|error| failure(Failure::Physical(error)))?,
                        None,
                    ),
                    Err(error) => {
                        original
                            .check()
                            .map_err(|cause| failure(Failure::Physical(cause)))?;
                        if error.kind() == std::io::ErrorKind::NotConnected
                            || matches!(
                                error
                                    .get_ref()
                                    .and_then(|cause| cause
                                        .downcast_ref::<crate::project_graph::ReadError>()),
                                Some(crate::project_graph::ReadError::Disabled)
                            )
                        {
                            continue;
                        }
                        return Err(failure(Failure::Physical(error)));
                    }
                };
                ast_heads.insert(*index, observed);
                ast_projects.insert(*index);
            } else {
                hub_projects.insert(*index);
            }
            if !metadata.contains_key(index) {
                let identity = ProjectIdentityStore::at(&selected.0)
                    .load()
                    .map_err(|error| failure(Failure::Physical(error)))?
                    .ok_or_else(|| failure(Failure::Invalid("project_identity_unavailable")))?;
                if identity.id() != selected.1 {
                    return Err(failure(Failure::Invalid("project_identity_changed")));
                }
                let display = identity.metadata();
                for value in [display.name.as_str(), display.description.as_str()] {
                    if !value.is_empty() {
                        reference_explorer::text(value, resources.policy.content)
                            .map_err(|code| failure(Failure::Invalid(code)))?;
                    }
                }
                metadata.insert(*index, (display.name.clone(), display.description.clone()));
            }
            choices
                .entry((selected.1.to_string(), selected.2.version().to_owned()))
                .and_modify(|admitted: &mut bool| *admitted |= knowledge)
                .or_insert(knowledge);
            admissions.push((*index, module, admission));
        }
    }
    if choices.len() > resources.policy.content.max_collection_entries {
        return Err(failure(Failure::Invalid("response_limit")));
    }
    let agent = tasks
        .agent()
        .map_err(|error| failure(Failure::Physical(error)))?;
    // Without the person's credentials their models are unknown; the server's would mislead.
    // So would they when the agent cannot use the person's credentials.
    let (person, errors) = match tasks.person(principal, backend, original).await {
        Ok(person) if person.refused(resources.policy.binding).is_some() => {
            (None, vec![crate::ai_keys::Unusable::CODE.to_owned()])
        }
        Ok(person) => (Some(person), Vec::new()),
        Err(error) => (None, vec![error.code().to_owned()]),
    };
    let mut capability = binding(
        resources.policy.binding,
        agent.as_deref(),
        &std::env::temp_dir(),
        person.as_ref(),
    )
    .await;
    if person.is_none() {
        capability.models.clear();
    }
    let mut catalog = Catalog {
        entries: Vec::new(),
        errors,
        projects: Vec::new(),
        bindings: vec![capability],
    };
    for ((project_id, project_version), knowledge) in choices {
        for value in [project_id.as_str(), project_version.as_str()] {
            reference_explorer::text(value, resources.policy.content)
                .map_err(|code| failure(Failure::Invalid(code)))?;
        }
        if knowledge {
            let selected = knowledge_projects
                .iter()
                .find(|index| {
                    let selected = &resources.projects[**index];
                    selected.1.to_string() == project_id && selected.2.version() == project_version
                })
                .expect("admitted Knowledge selection");
            let display = metadata.get(selected).expect("admitted project metadata");
            let published = heads.get(selected).and_then(Option::as_ref).is_some();
            let name = format!("Knowledge · {} ({project_version})", display.0);
            reference_explorer::text(&name, resources.policy.content)
                .map_err(|code| failure(Failure::Invalid(code)))?;
            catalog.entries.push(Entry {
                id: format!("project:knowledge:{project_id}@{project_version}"),
                name,
                description: (!display.1.is_empty()).then(|| display.1.clone()),
                project_name: Some(display.0.clone()),
                tags: None,
                artifact_type: "knowledge".into(),
                reference: ArtifactSelection {
                    source: "project".into(),
                    project_id: Some(project_id.clone()),
                    instance_id: None,
                    project_kind: None,
                    artifact_type: "knowledge".into(),
                    id: project_id.clone(),
                    version: project_version.clone(),
                },
                source_label: "Project",
                unavailable: (!published).then_some("project_knowledge_source_unavailable"),
            });
        }
        if let Some(index) = ast_projects.iter().find(|index| {
            let selected = &resources.projects[**index];
            selected.1.to_string() == project_id && selected.2.version() == project_version
        }) {
            let display = metadata.get(index).expect("admitted AST project metadata");
            let name = format!("AST · {} ({project_version})", display.0);
            reference_explorer::text(&name, resources.policy.content)
                .map_err(|code| failure(Failure::Invalid(code)))?;
            catalog.entries.push(Entry {
                id: format!("project:ast:{project_id}@{project_version}"),
                name,
                description: (!display.1.is_empty()).then(|| display.1.clone()),
                project_name: Some(display.0.clone()),
                tags: None,
                artifact_type: "ast".into(),
                reference: ArtifactSelection {
                    source: "project".into(),
                    project_id: Some(project_id.clone()),
                    instance_id: None,
                    project_kind: None,
                    artifact_type: "ast".into(),
                    id: project_id.clone(),
                    version: project_version.clone(),
                },
                source_label: "Project",
                unavailable: None,
            });
        }
        catalog.projects.push(ProjectSelection {
            project_id,
            project_version,
        });
    }
    if let Some(policy) = &resources.policy.imported_knowledge {
        let owner = principal.installation();
        let StoreOwner::Installation { installation_id } = owner.owner() else {
            return Err(failure(AuthError::Denied.into()));
        };
        if !matches!(policy.scope(), HubScope::Global { installation_id: id } if id == installation_id.as_str())
        {
            return Err(failure(AuthError::Denied.into()));
        }
        resources.check(original).map_err(failure)?;
        let document = policy
            .load()
            .map_err(|error| failure(Failure::Physical(error)))?;
        for (kind, _, entry) in document.entries() {
            let text = matches!(
                kind,
                ArtifactType::Agent | ArtifactType::Skill | ArtifactType::Rule
            );
            if !text && !matches!(kind, ArtifactType::Knowledge | ArtifactType::Ast) {
                continue;
            }
            let ambiguous = text
                && entry
                    .installations
                    .iter()
                    .filter(|installed| installed.target.includes(resources.policy.binding))
                    .take(2)
                    .count()
                    > 1;
            for (index, installed) in entry.installations.iter().enumerate() {
                resources.check(original).map_err(failure)?;
                if text {
                    if !installed.target.includes(resources.policy.binding) {
                        continue;
                    }
                } else if installed.target != InstallationTarget::GlobalNative
                    || !matches!(
                        installed.backend,
                        InstalledBackend::Native | InstalledBackend::RemoteNative(_)
                    )
                {
                    continue;
                }
                let source = &installed.original_source;
                if source.artifact_type() != kind || source.id() != &entry.id {
                    return Err(failure(Failure::Invalid("invalid_hub_registry")));
                }
                let unavailable = if text {
                    if ambiguous {
                        Some("ambiguous_installed_binding")
                    } else if source.origin() == SourceOrigin::Resources
                        && !hub_projects
                            .iter()
                            .any(|index| resources.projects[*index].1 == source.producer())
                    {
                        Some("project_hub_access_unavailable")
                    } else if !catalog.bindings[0].agent.available {
                        Some("live_binding_unavailable")
                    } else {
                        None
                    }
                } else if installed.alias.is_some()
                    || installed.entry_name.is_some()
                    || !matches!(installed.payload, InstalledPayload::Original)
                {
                    Some("unsupported_import_binding")
                } else if kind == ArtifactType::Ast {
                    if !ast_composed {
                        Some("live_ast_service_unavailable")
                    } else if !imported_ast {
                        Some("ast_read_not_admitted")
                    } else {
                        None
                    }
                } else if !knowledge {
                    Some("knowledge_read_not_admitted")
                } else {
                    None
                };
                let selected = selection(source);
                let display = installed.display.as_ref();
                let description = display.and_then(|display| display.description());
                let tags = display.map(|display| display.tags());
                if let Some(tags) = tags {
                    if tags.len() > resources.policy.content.max_collection_entries {
                        return Err(failure(Failure::Invalid("response_limit")));
                    }
                    for tag in tags {
                        reference_explorer::text(tag, resources.policy.content)
                            .map_err(|code| failure(Failure::Invalid(code)))?;
                    }
                }
                if let Some(description) = description.filter(|value| !value.is_empty()) {
                    reference_explorer::text(description, resources.policy.content)
                        .map_err(|code| failure(Failure::Invalid(code)))?;
                }
                let name = installed
                    .alias
                    .as_deref()
                    .or(installed.entry_name.as_deref())
                    .or_else(|| display.map(|display| display.name()))
                    .unwrap_or_else(|| source.id().basename());
                let id = format!(
                    "{}:{}@{}:{index}",
                    kind.as_str(),
                    entry.id.as_str(),
                    source.version().as_str()
                );
                for value in [
                    id.as_str(),
                    name,
                    selected.id.as_str(),
                    selected.version.as_str(),
                ] {
                    reference_explorer::text(value, resources.policy.content)
                        .map_err(|code| failure(Failure::Invalid(code)))?;
                }
                if catalog.entries.len() == resources.policy.content.max_collection_entries {
                    return Err(failure(Failure::Invalid("response_limit")));
                }
                catalog.entries.push(Entry {
                    id,
                    name: name.to_owned(),
                    description: description.map(str::to_owned),
                    tags: tags.map(<[String]>::to_vec),
                    project_name: hub_projects.iter().find_map(|index| {
                        let selected = &resources.projects[*index];
                        (selected.1 == source.producer()).then(|| metadata[index].0.clone())
                    }),
                    artifact_type: kind.as_str().to_owned(),
                    reference: selected,
                    source_label: "Installed Hub",
                    unavailable,
                });
            }
        }
    } else {
        catalog.errors.push("hub_registry_unavailable".into());
    }
    for (index, module, admission) in &admissions {
        resources
            .require_active(&resources.projects[*index])
            .map_err(failure)?;
        if *module == Module::Ast
            && let Some((capture, _)) = ast_heads.get(index)
        {
            ast_server
                .as_ref()
                .expect("composed AST service")
                .recheck_project_search(capture, original)
                .map_err(|error| failure(Failure::Physical(error)))?;
        }
        if *module == Module::Knowledge
            && let Some(head) = heads.get(index).and_then(Option::as_ref)
        {
            head.recheck(original.snapshot(), admission)
                .map_err(|error| failure(Failure::Physical(std::io::Error::other(error))))?;
        }
    }
    resources.check(original).map_err(failure)?;
    let bytes = reference_explorer::encode(
        &catalog,
        original.snapshot(),
        resources.stop,
        resources.policy.content.max_output_bytes,
    )
    .map_err(failure)?;
    resources.check(original).map_err(failure)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_default_agent_is_live_capable_when_installed() {
        let directory = tempfile::tempdir().unwrap();
        // Discovery only checks the file and execute permissions.
        let program = directory
            .path()
            .join(format!("kiro-cli{}", std::env::consts::EXE_SUFFIX));
        std::fs::File::create(&program).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let path = vec![("PATH".into(), directory.path().as_os_str().to_owned())];
        let available =
            AgentAvailability::capture(NativeBinding::KiroV3, None, path.clone(), directory.path())
                .unwrap();
        let empty = tempfile::tempdir().unwrap();
        assert!(
            binding(NativeBinding::KiroV3, Some(&available), empty.path(), None)
                .await
                .agent
                .available
        );
        let other = binding(NativeBinding::Codex, Some(&available), empty.path(), None).await;
        assert!(!other.agent.available);
        assert_eq!(other.agent.unavailable, Some("agent_not_installed"));
        assert!(
            !binding(NativeBinding::KiroV3, None, empty.path(), None)
                .await
                .agent
                .available
        );
        let zed =
            AgentAvailability::capture(NativeBinding::Zed, None, path, directory.path()).unwrap();
        let info = zed.info();
        assert_eq!(info.unavailable, Some("agent_has_no_driver"));
        assert!(info.message.unwrap().contains("Claude Code (claude)"));
    }
}
