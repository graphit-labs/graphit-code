//! Keep the active Broker's required artifacts installed in a project, through the same
//! path as `graphit hub install` and `graphit hub update`.
use super::*;
use crate::{remote_file_install::client::Kind, required_artifacts::Required};
use graphit_core::{artifact_store::PublicationSlot, project_paths::ProjectPaths};
use graphit_hub::{NativeBinding, registry::HubDocument};

/// One sync of the required list. Each artifact is attempted; any failure marks the result
/// `error` without stopping the others.
pub(in crate::source_server) async fn sync(
    state: &State,
    caller: &graphit_auth::Principal,
    credential: &str,
    (paths, project_version, agent): (&ProjectPaths, &str, NativeBinding),
    request: &RequestContext<'_>,
) -> io::Result<Value> {
    let Some(requirements) = crate::required_artifacts::fetch(
        state.auth.issuer(),
        caller,
        &state.policy.installation,
        state.native_allow_loopback_http,
        request,
    )
    .await?
    else {
        return Ok(json!({"status":"local_provider"}));
    };
    let policy = &state.policy.native_install.hub;
    let identity = ProjectIdentityStore::at(paths)
        .load()?
        .ok_or(io::ErrorKind::NotFound)?;
    let registry = HubRegistry::project(paths, &identity, policy.hub())?;
    let slot = PublicationScope::project(paths, identity.id())?.publication_slot();
    let mut items = Vec::new();
    let mut failed = false;
    for required in &requirements.artifacts {
        request.check()?;
        // Agent-specific kinds go to each agent integrated in the project, as `hub install`
        // would for that agent; shared and checkout targets are installed once.
        let document = registry.load()?;
        let mut bindings = document.agents().to_vec();
        if bindings.is_empty() {
            bindings.push(agent);
        }
        let mut targets = Vec::new();
        for binding in bindings {
            let target = InstallationTarget::for_artifact(binding, required.artifact_type);
            if !targets.iter().any(|(selected, _)| *selected == target) {
                targets.push((target, binding));
            }
        }
        for (target, binding) in targets {
            let item = ensure(
                state,
                credential,
                (paths, project_version, &slot),
                (&requirements.provider, required, binding),
                request,
            )
            .await;
            let mut item = match item {
                Ok(item) => item,
                Err(cause) => {
                    let mut item =
                        json!({"state":"failed","code":super::update::error_code(&cause)});
                    if let Some(effect) = cause
                        .get_ref()
                        .and_then(|error| error.downcast_ref::<FileEffectFailure>())
                    {
                        item["outcome"] = effect.outcome.clone();
                    }
                    item
                }
            };
            failed |= item["state"] == "failed";
            item["producer"] = required.producer.to_string().into();
            item["artifact_type"] = required.artifact_type.as_str().into();
            item["id"] = required.id.clone().into();
            item["version"] = required.version.clone().into();
            item["exact"] = required.exact.into();
            item["target"] = serde_json::to_value(target).map_err(io::Error::other)?;
            items.push(item);
        }
    }
    // An artifact the Broker no longer requires stays, unprotected: whatever else installed
    // it still owns it, and one only the Broker owned becomes the engineer's.
    let released = release(&registry, &slot, &requirements.artifacts, request)?;
    Ok(json!({
        "status": if failed { "error" } else { "ok" },
        "provider": requirements.provider,
        "source": requirements.source,
        "artifacts": items,
        "released": released,
    }))
}

fn release(
    registry: &HubRegistry,
    slot: &PublicationSlot,
    required: &[Required],
    request: &RequestContext<'_>,
) -> io::Result<Vec<Value>> {
    let mut writer = registry.writer(
        request
            .snapshot()
            .required_deadline()?
            .saturating_duration_since(Instant::now()),
        request.cancellation(),
    )?;
    let document = writer.snapshot().clone();
    let mut released = Vec::new();
    for (kind, id, artifact) in document.entries() {
        let consumer = graphit_hub::registry::consumer_for_artifact(slot.clone(), kind);
        if artifact.consumer != consumer {
            continue;
        }
        for installed in &artifact.installations {
            let producer = installed.original_source.producer();
            if !installed.owners.contains(&Owner::Broker)
                || required.iter().any(|required| {
                    required.producer == producer
                        && required.artifact_type == kind
                        && required.id == id
                })
            {
                continue;
            }
            request.check()?;
            let owners = unprotected(&installed.owners);
            writer.set_owners(&consumer, kind, id, installed.target, owners)?;
            released.push(json!({"artifact_type":kind,"id":id,"producer":producer,
                "target":installed.target}));
        }
    }
    Ok(released)
}

/// The owners of an artifact the Broker no longer requires: the Broker's protection goes,
/// the installation stays (as the engineer's when nothing else owned it).
pub(super) fn unprotected(owners: &graphit_hub::registry::Owners) -> graphit_hub::registry::Owners {
    owners
        .without(&Owner::Broker)
        .unwrap_or_else(graphit_hub::registry::Owners::direct)
}

/// Install a missing or out-of-spec required artifact for one target; keep one in spec.
async fn ensure(
    state: &State,
    credential: &str,
    (paths, project_version, slot): (&ProjectPaths, &str, &PublicationSlot),
    (provider, required, binding): (&str, &Required, NativeBinding),
    request: &RequestContext<'_>,
) -> io::Result<Value> {
    let kind = required.artifact_type;
    if matches!(kind, ArtifactType::Ast | ArtifactType::Knowledge) {
        return Ok(json!({"state":"failed","code":"unsupported_artifact_type"}));
    }
    let policy = &state.policy.native_install.hub;
    let selection = RemoteArguments {
        transport: Transport::Broker,
        provider: provider.to_owned(),
        profile: None,
        identity_provider: None,
        producer: required.producer.to_string(),
        kind: serde_json::from_value::<Kind>(json!(kind)).map_err(io::Error::other)?,
        id: required.id.clone(),
        version: required.version.clone(),
        exact: required.exact,
    };
    selection.validate(policy)?;
    let literal =
        ConcreteVersion::new(&required.version, policy.projection()).map_err(io::Error::other)?;
    let registry = {
        let identity = ProjectIdentityStore::at(paths)
            .load()?
            .ok_or(io::ErrorKind::NotFound)?;
        HubRegistry::project(paths, &identity, policy.hub())?
    };
    let document = registry.load()?;
    let existing = installed(&document, slot, required, binding);
    if let Some(existing) = existing
        && existing.original_source.producer() == required.producer
        && existing.original_source.remote_file_origin()
            == Some(&RemoteFileOrigin::Broker {
                provider: provider.to_owned(),
            })
        && required.exact
        && existing.original_source.version() == &literal
    {
        let current = existing.original_source.version().as_str();
        if !existing.owners.contains(&Owner::Broker) {
            let mut owners = existing.owners.clone();
            owners.insert(Owner::Broker);
            registry
                .writer(
                    request
                        .snapshot()
                        .required_deadline()?
                        .saturating_duration_since(Instant::now()),
                    request.cancellation(),
                )?
                .set_owners(
                    &graphit_hub::registry::consumer_for_artifact(slot.clone(), kind),
                    kind,
                    &required.id,
                    existing.target,
                    owners,
                )?;
        }
        return Ok(json!({"state":"kept","installed_version":current}));
    }
    let previous = existing.map(|existing| existing.original_source.version().clone());
    let operation = if previous.is_some() {
        Operation::Update
    } else {
        Operation::Install
    };
    let mut arguments = InstallArguments {
        selection,
        global: false,
        project_dir: Some(paths.root().to_owned()),
        project_version: Some(project_version.to_owned()),
        binding: Some(binding),
        alias: None,
        entry_name: None,
        mode: None,
    };
    let mut effects = json!({"status":"error","cache":"not_attempted"});
    if let Err(cause) = install(
        state,
        &mut arguments,
        &operation,
        credential,
        request,
        &mut effects,
        (Some(Owner::Broker), Members::Resolve),
    )
    .await
    {
        if effects["cache"] == "in_progress" {
            effects["cache"] = "not_confirmed".into();
        }
        return Err(FileEffectFailure::observed(effects, cause));
    }
    let version = effects["version"].as_str().unwrap_or_default().to_owned();
    let state = match &previous {
        None => "installed",
        Some(previous) if previous.as_str() == version => "kept",
        Some(_) => "updated",
    };
    Ok(json!({"state":state,"installed_version":version}))
}

fn installed<'a>(
    document: &'a HubDocument,
    slot: &PublicationSlot,
    required: &Required,
    binding: NativeBinding,
) -> Option<&'a Installation> {
    let kind = required.artifact_type;
    let target = InstallationTarget::for_artifact(binding, kind);
    document
        .get_for_consumer(
            &graphit_hub::registry::consumer_for_artifact(slot.clone(), kind),
            kind,
            &required.id,
        )?
        .installations
        .iter()
        .find(|installed| installed.target == target)
}
