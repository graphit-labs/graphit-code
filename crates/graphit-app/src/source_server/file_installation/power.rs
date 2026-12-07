//! Powers: a power's members are installed as artifacts of their own, each recording the
//! power among its owners. An installation goes only when no owner is left: installed
//! directly, required by the Broker, or listed by another installed power keeps it.
use super::*;
use crate::remote_file_install::client::Kind;
use graphit_core::{artifact_store::PublicationSlot, project_paths::ProjectPaths};
use graphit_hub::{
    NativeBinding,
    power::Member,
    registry::{HubDocument, Owners},
};

#[cfg(test)]
mod tests;

/// A removal refused because an installed power still lists the artifact.
#[derive(Debug)]
pub(crate) struct RequiredByPower {
    pub power: Owner,
}
impl std::fmt::Display for RequiredByPower {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.power {
            Owner::Power {
                producer,
                id,
                binding,
            } => write!(
                f,
                "the power {id} (producer {producer}) installed for {} lists this artifact; remove the power, or update it to a version without it",
                binding.as_str()
            ),
            other => write!(f, "{other} still needs this artifact"),
        }
    }
}
impl std::error::Error for RequiredByPower {}

/// A power installs its members from a Hub provider, so it is never installed from a local
/// folder: publish it, then install it from the provider.
pub(in crate::source_server) fn refuse_local(
    kind: ArtifactType,
    outcome: &mut Value,
) -> io::Result<()> {
    if kind != ArtifactType::Power {
        return Ok(());
    }
    let reason = "a power installs its members from a Hub provider: publish it, then install it with `graphit hub install`";
    outcome["reason"] = reason.into();
    Err(io::Error::new(io::ErrorKind::InvalidInput, reason))
}

/// The owner a power installation gives its members.
pub(in crate::source_server) fn owner(power: &SourceRef, binding: NativeBinding) -> Owner {
    Owner::Power {
        producer: power.producer(),
        id: power.id().as_str().to_owned(),
        binding,
    }
}

/// The first power owner whose power is still installed in this checkout.
pub(in crate::source_server) fn needed_by(
    document: &HubDocument,
    owners: &Owners,
) -> Option<Owner> {
    owners
        .iter()
        .find(|owner| {
            let Owner::Power {
                producer,
                id,
                binding,
            } = owner
            else {
                return false;
            };
            document
                .get_for_consumer(&PublicationSlot::Scope, ArtifactType::Power, id)
                .is_some_and(|power| {
                    power.installations.iter().any(|installed| {
                        installed.target == InstallationTarget::NativeBinding { binding: *binding }
                            && installed.original_source.producer() == *producer
                    })
                })
        })
        .cloned()
}

fn coordinator(
    state: &State,
    paths: &ProjectPaths,
) -> io::Result<(ScopedCoordinator, PublicationSlot)> {
    let policy = &state.policy.native_install.hub;
    let identity = ProjectIdentityStore::at(paths)
        .load()?
        .ok_or(io::ErrorKind::NotFound)?;
    let scope = PublicationScope::project(paths, identity.id())?;
    let slot = scope.publication_slot();
    let registry = HubRegistry::project(paths, &identity, policy.hub())?;
    let core = ArtifactStore::new(scope, policy.artifacts());
    Ok((
        ScopedCoordinator::new(registry, core, NativePath::new(paths.root().to_owned())?)?,
        slot,
    ))
}

/// The members a power version lists, each with whether it is installed for `binding`.
pub(in crate::source_server) fn plan(
    state: &State,
    paths: &ProjectPaths,
    power: &SourceRef,
    binding: NativeBinding,
) -> io::Result<Vec<(Member, bool)>> {
    let policy = &state.policy.native_install.hub;
    let members = graphit_hub::power::read(
        power.directory().as_path(),
        power.producer(),
        policy.projection(),
    )?;
    let (coordinator, slot) = coordinator(state, paths)?;
    let document = coordinator.registry().load()?;
    Ok(members
        .into_iter()
        .map(|member| {
            let kind = member.artifact_type;
            let target = InstallationTarget::for_artifact(binding, kind);
            let installed = document
                .get_for_consumer(
                    &graphit_hub::registry::consumer_for_artifact(slot.clone(), kind),
                    kind,
                    &member.id,
                )
                .is_some_and(|artifact| {
                    artifact
                        .installations
                        .iter()
                        .any(|installed| installed.target == target)
                });
            (member, installed)
        })
        .collect())
}

/// Install or update every member of an installed power for its agent, then release the
/// members its previous version listed and this one does not.
pub(super) async fn install_members(
    state: &State,
    selection: &RemoteArguments,
    installed: &Installed,
    credential: &str,
    request: &RequestContext<'_>,
    outcome: &mut Value,
) -> io::Result<()> {
    let owner = owner(&installed.source, installed.binding);
    let members = plan(
        state,
        &installed.paths,
        &installed.source,
        installed.binding,
    )?;
    let mut items = Vec::with_capacity(members.len());
    for (member, present) in &members {
        request.check()?;
        let mut arguments = InstallArguments {
            selection: RemoteArguments {
                transport: selection.transport,
                provider: selection.provider.clone(),
                profile: selection.profile.clone(),
                identity_provider: selection.identity_provider.clone(),
                producer: member.producer.to_string(),
                kind: serde_json::from_value::<Kind>(json!(member.artifact_type))
                    .map_err(io::Error::other)?,
                id: member.id.clone(),
                version: member.version.clone(),
                exact: member.exact,
            },
            global: false,
            project_dir: Some(installed.paths.root().to_owned()),
            project_version: Some(installed.project_version.clone()),
            binding: Some(installed.binding),
            alias: None,
            entry_name: None,
            mode: None,
        };
        let operation = if *present {
            Operation::Update
        } else {
            Operation::Install
        };
        let mut effects = json!({"status":"error","cache":"not_attempted"});
        let result = install_one(
            state,
            &mut arguments,
            &operation,
            credential,
            request,
            &mut effects,
            Some(owner.clone()),
        )
        .await;
        let mut item = member_item(member);
        match result {
            Ok(_) => {
                item["state"] = if *present { "updated" } else { "installed" }.into();
                item["installed_version"] = effects["version"].clone();
                items.push(item);
            }
            Err(cause) => {
                item["state"] = "failed".into();
                item["outcome"] = effects;
                items.push(item);
                outcome["members"] = items.into();
                return Err(cause);
            }
        }
    }
    outcome["members"] = items.into();
    let released = release(
        state,
        &installed.paths,
        &owner,
        &|kind, producer, id| {
            members.iter().any(|(member, _)| {
                member.artifact_type == kind && member.producer == producer && member.id == id
            })
        },
        false,
        request,
    )?;
    outcome["released"] = released.into();
    Ok(())
}

pub(in crate::source_server) fn member_item(member: &Member) -> Value {
    json!({"artifact_type":member.artifact_type,"producer":member.producer,"id":member.id,
        "version":member.version,"exact":member.exact})
}

/// Members a power stops owning: `rest` keeps the installation with its other owners, `None`
/// means nothing else needs it.
pub(in crate::source_server) struct Release {
    pub kind: ArtifactType,
    pub id: String,
    pub installed: graphit_hub::registry::Installation,
    pub rest: Option<Owners>,
}

/// What dropping `owner` does to each installation it owns in `slot` that `keep` does not keep.
pub(in crate::source_server) fn releases(
    document: &HubDocument,
    slot: &PublicationSlot,
    owner: &Owner,
    keep: &dyn Fn(ArtifactType, graphit_core::project_identity::ProjectId, &str) -> bool,
) -> Vec<Release> {
    let mut releases = Vec::new();
    for (kind, id, artifact) in document.entries() {
        if artifact.consumer != graphit_hub::registry::consumer_for_artifact(slot.clone(), kind) {
            continue;
        }
        for installed in &artifact.installations {
            if !installed.owners.contains(owner)
                || keep(kind, installed.original_source.producer(), id)
            {
                continue;
            }
            releases.push(Release {
                kind,
                id: id.to_owned(),
                installed: installed.clone(),
                rest: installed.owners.without(owner),
            });
        }
    }
    releases
}

/// Drop `owner` from every installation it owns that `keep` does not keep. An installation
/// left without owners is removed (or forgotten, keeping its files); one with other owners
/// stays.
pub(in crate::source_server) fn release(
    state: &State,
    paths: &ProjectPaths,
    owner: &Owner,
    keep: &dyn Fn(ArtifactType, graphit_core::project_identity::ProjectId, &str) -> bool,
    forget: bool,
    request: &RequestContext<'_>,
) -> io::Result<Vec<Value>> {
    let (coordinator, slot) = coordinator(state, paths)?;
    let mut writer = coordinator.writer(request).map_err(io::Error::other)?;
    let planned = releases(writer.snapshot(), &slot, owner, keep);
    let mut items = Vec::new();
    let mut hooks = Vec::new();
    for Release {
        kind,
        id,
        installed,
        rest,
    } in planned
    {
        request.check()?;
        let mut item = json!({"artifact_type":kind,"id":id,
            "producer":installed.original_source.producer(),"target":installed.target});
        match rest {
            Some(rest) => {
                writer
                    .set_owners(kind, &id, installed.target, rest.clone())
                    .map_err(|error| publication_failure(*error))?;
                item["state"] = "kept".into();
                item["owners"] = serde_json::to_value(&rest).map_err(io::Error::other)?;
            }
            None => {
                let key = installed.target.key(kind, &id)?;
                if forget {
                    writer
                        .forget(&key)
                        .map_err(|error| publication_failure(*error))?;
                    item["state"] = "forgotten".into();
                } else {
                    if kind == ArtifactType::Hook
                        && let InstalledBackend::Physical { name, .. } = &installed.backend
                    {
                        hooks.push(name.clone());
                    }
                    writer
                        .remove(&key)
                        .map_err(|error| publication_failure(*error))?;
                    item["state"] = "removed".into();
                }
            }
        }
        items.push(item);
    }
    drop(writer);
    for file in hooks {
        super::unregister_hook(state, paths, &file, request)?;
    }
    Ok(items)
}
