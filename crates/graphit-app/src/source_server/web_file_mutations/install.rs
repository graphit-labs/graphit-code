use super::{
    EffectContext, Project, denied,
    inputs::{Install, Operation},
};
use crate::remote_file_install::{
    FileSelection, FileTransport,
    client::{InstallArguments, RemoteArguments},
};
use graphit_core::{
    artifact_store::{ArtifactStore, PublicationScope, StoreOwner},
    native_path::NativePath,
    project_identity::ProjectIdentityStore,
};
use graphit_hub::{
    ArtifactId, ArtifactType, ConcreteVersion, InstallationTarget, SourceRef,
    publication::{PublicationChange, PublicationError, ScopedCoordinator},
    registry::{
        ArtifactDisplayMetadata, HubRegistry, Installation, InstalledArtifact, InstalledBackend,
        InstalledPayload, Owner,
    },
};
use serde_json::{Value, json};
use std::{io, time::Instant};

/// Install one artifact for the web caller, recording `owner` among its owners (`None` keeps
/// an installation's owners); a power then installs its members.
pub(super) async fn apply(
    ctx: &EffectContext<'_>,
    input: Install,
    operation: Operation,
    selected: Option<&Project>,
    project_scope: Option<&PublicationScope>,
    outcome: &mut Value,
    owner: Option<Owner>,
) -> io::Result<()> {
    let (transport, provider, profile, identity_provider) = (
        input.selection.transport,
        input.selection.provider.clone(),
        input.selection.profile.clone(),
        input.selection.identity_provider.clone(),
    );
    let binding = input.binding;
    let installed = apply_one(
        ctx,
        input,
        operation,
        selected,
        project_scope,
        outcome,
        owner,
    )
    .await?;
    let (Some(source), Some((paths, project_id, version)), Some(binding)) =
        (installed, selected, binding)
    else {
        return Ok(());
    };
    if source.artifact_type() != ArtifactType::Power {
        return Ok(());
    }
    let power = super::super::file_installation::power::owner(&source, binding);
    let members = super::super::file_installation::power::plan(ctx.state, paths, &source, binding)?;
    let mut items = Vec::with_capacity(members.len());
    for (member, present) in &members {
        let mut effects = json!({"status":"error","cache":"not_attempted"});
        let member_input = Install {
            selection: RemoteArguments {
                transport,
                provider: provider.clone(),
                profile: profile.clone(),
                identity_provider: identity_provider.clone(),
                producer: member.producer.to_string(),
                kind: serde_json::from_value(json!(member.artifact_type))
                    .map_err(io::Error::other)?,
                id: member.id.clone(),
                version: member.version.clone(),
                exact: member.exact,
            },
            scope: super::Scope::Project {
                project_id: *project_id,
                project_version: version.version().to_owned(),
            },
            binding: Some(binding),
            alias: None,
            entry_name: None,
            mode: None,
        };
        let operation = if *present {
            Operation::Update
        } else {
            Operation::Install
        };
        let result = apply_one(
            ctx,
            member_input,
            operation,
            selected,
            project_scope,
            &mut effects,
            Some(power.clone()),
        )
        .await;
        let mut item = super::super::file_installation::power::member_item(member);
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
    let released = super::super::file_installation::power::release(
        ctx.state,
        paths,
        &power,
        &|kind, producer, id| {
            members.iter().any(|(member, _)| {
                member.artifact_type == kind && member.producer == producer && member.id == id
            })
        },
        false,
        ctx.original,
    )?;
    outcome["released"] = released.into();
    (ctx.current)()
}

async fn apply_one(
    ctx: &EffectContext<'_>,
    input: Install,
    operation: Operation,
    selected: Option<&Project>,
    project_scope: Option<&PublicationScope>,
    outcome: &mut Value,
    owner: Option<Owner>,
) -> io::Result<Option<SourceRef>> {
    let state = ctx.state;
    let request = ctx.original;
    let policy = &state.policy.native_install.hub;
    let installation = &state.policy.installation;
    ctx.caller
        .authorize_imported(graphit_core::module_settings::Module::Hub)
        .map_err(denied)?;
    if ctx.caller.identity().is_none() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let service = crate::remote_file_install::origin_service(
        state.auth.issuer(),
        ctx.caller,
        &super::super::file_installation::remote_origin(&input.selection),
    )?;
    let producer = input
        .selection
        .producer
        .parse()
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    (ctx.current)()?;
    // A failed transport can report a retired lease as opaque I/O. Recheck
    // the actual admission before classifying that pre-effect failure, while
    // keeping the transport error as its causal source.
    let network_failure = |cause: io::Error| match (ctx.current)() {
        Ok(()) => cause,
        Err(current) => io::Error::new(current.kind(), cause),
    };
    let transport = FileTransport::open(
        &service,
        ctx.caller,
        request,
        producer,
        &state.native_http,
        state.native_allow_loopback_http,
    )
    .await
    .map_err(&network_failure)?;
    let current = || -> io::Result<()> {
        (ctx.current)()?;
        transport.check()
    };
    current()?;
    let kind = input.selection.kind.artifact_type();
    let id = ArtifactId::new(&input.selection.id, policy.projection()).map_err(io::Error::other)?;
    let literal = ConcreteVersion::new(&input.selection.version, policy.projection())
        .map_err(io::Error::other)?;
    let resolved = transport
        .resolve(
            FileSelection {
                producer,
                kind,
                id: &id,
                version: super::super::file_installation::version(&input.selection, &literal),
            },
            policy,
        )
        .await
        .map_err(&network_failure)?;
    let source = SourceRef::hub_cache(
        installation,
        producer,
        kind,
        id,
        None,
        resolved.version.clone(),
        policy.projection(),
    )
    .map_err(io::Error::other)?
    .with_remote_file_origin(
        super::super::file_installation::remote_origin(&input.selection),
        resolved.archive_sha256,
        policy.projection(),
    )
    .map_err(io::Error::other)?;
    let StoreOwner::Installation { installation_id } = ctx.admission.installation().owner() else {
        return Err(io::ErrorKind::PermissionDenied.into());
    };
    let cache_scope = PublicationScope::installation(
        installation,
        installation_id.clone(),
        [installation.root().to_owned()],
    )?;
    let cache = ArtifactStore::new(cache_scope.clone(), policy.artifacts());
    let global = selected.is_none();
    let registry = if let Some((paths, id, _)) = selected {
        let identity = ProjectIdentityStore::at(paths)
            .load()?
            .ok_or(io::ErrorKind::NotFound)?;
        if identity.id() != *id {
            return Err(io::ErrorKind::InvalidData.into());
        }
        HubRegistry::project(paths, &identity, policy.hub())?
    } else {
        state.policy.registry.clone()
    };
    let mut native = InstallArguments {
        selection: input.selection,
        global,
        project_dir: None,
        project_version: None,
        binding: input.binding,
        alias: input.alias,
        entry_name: input.entry_name,
        mode: input.mode,
    };
    let target = if global {
        InstallationTarget::GlobalCache
    } else {
        InstallationTarget::for_artifact(native.binding.ok_or(io::ErrorKind::InvalidInput)?, kind)
    };
    let previous = {
        let document = registry.load()?;
        let exact = if global {
            document.get_version(kind, source.id().as_str(), source.version())
        } else {
            document.get_for_consumer(
                &graphit_hub::registry::consumer_for_artifact(
                    project_scope
                        .ok_or(io::ErrorKind::InvalidInput)?
                        .publication_slot(),
                    kind,
                ),
                kind,
                source.id().as_str(),
            )
        }
        .and_then(|artifact| {
            artifact
                .installations
                .iter()
                .find(|entry| entry.target == target)
        });
        let old = if exact.is_none() && global && matches!(operation, Operation::Update) {
            document
                .entries()
                .filter(|(k, id, _)| *k == kind && *id == source.id().as_str())
                .flat_map(|(_, _, artifact)| artifact.installations.iter())
                .find(|entry| {
                    entry.target == target
                        && entry.original_source.producer() == producer
                        && entry.original_source.remote_file_origin() == source.remote_file_origin()
                })
        } else {
            exact
        };
        if let Some(old) = old {
            if old.original_source.producer() != producer
                || old.original_source.remote_file_origin() != source.remote_file_origin()
            {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            if matches!(operation, Operation::Update) {
                if native.alias.is_none() {
                    native.alias = old.alias.clone();
                }
                if native.entry_name.is_none() {
                    native.entry_name = old.entry_name.clone();
                }
            }
        } else if matches!(operation, Operation::Update) {
            return Err(io::ErrorKind::NotFound.into());
        }
        old.cloned()
    };
    outcome["producer"] = producer.to_string().into();
    outcome["artifact_type"] = serde_json::to_value(kind).map_err(io::Error::other)?;
    outcome["id"] = source.id().as_str().into();
    outcome["version"] = source.version().as_str().into();
    current()?;
    let cached = transport.verify_cache(&source, &cache, source.directory().as_path())?;
    if cached {
        current()?;
        outcome["cache"] = "Unchanged".into();
    } else {
        let stage = transport
            .download(&resolved, installation.root(), policy)
            .await
            .map_err(&network_failure)?;
        let committed = (|| -> io::Result<()> {
            current()?;
            std::fs::create_dir_all(
                source
                    .directory()
                    .as_path()
                    .parent()
                    .ok_or(io::ErrorKind::InvalidInput)?,
            )?;
            outcome["cache"] = "in_progress".into();
            let change =
                transport.commit_cache_stage(&resolved, &cache, &source, &stage, &current)?;
            outcome["cache"] = format!("{change:?}").into();
            current()?;
            Ok(())
        })();
        let cleanup = stage.close();
        match (committed, cleanup) {
            (Err(error), _) => return Err(error),
            (Ok(()), Err(error)) => return Err(error),
            (Ok(()), Ok(())) => {}
        }
    }
    current()?;
    let display = ArtifactDisplayMetadata::new(
        resolved.manifest.name(),
        resolved.manifest.description(),
        resolved.manifest.tags(),
        policy.hub(),
    )?;
    if global {
        let mut writer = registry.writer(
            request
                .snapshot()
                .required_deadline()?
                .saturating_duration_since(Instant::now()),
            request.cancellation(),
        )?;
        current()?;
        if writer
            .snapshot()
            .get_version(kind, source.id().as_str(), source.version())
            .is_some_and(|old| {
                old.installations.iter().any(|entry| {
                    entry.original_source.producer() != producer
                        || entry.original_source.remote_file_origin() != source.remote_file_origin()
                })
            })
        {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        if matches!(operation, Operation::Update)
            && let Some(old) = &previous
            && writer
                .snapshot()
                .get_version(kind, source.id().as_str(), old.original_source.version())
                .and_then(|artifact| {
                    artifact
                        .installations
                        .iter()
                        .find(|entry| entry.target == target)
                })
                .is_none_or(|entry| !entry.same_source(old))
        {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        current()?;
        outcome["publication"] = json!({"effect":"MayHaveApplied"});
        let effect = writer.put_metadata(InstalledArtifact {
            consumer: graphit_core::artifact_store::PublicationSlot::Scope,
            artifact_type: kind,
            id: source.id().clone(),
            installations: vec![Installation {
                target: InstallationTarget::GlobalCache,
                original_source: source,
                display: Some(display),
                alias: None,
                entry_name: None,
                backend: InstalledBackend::GlobalCache,
                payload: InstalledPayload::Original,
                owners: graphit_hub::registry::Owners::direct(),
            }],
        });
        match effect {
            Ok(changed) => {
                outcome["publication"] =
                    json!({"change":if changed {"MetadataOnly"} else {"VerifiedUnchanged"}})
            }
            Err(error) => {
                return Err(error);
            }
        }
        current()?;
        return Ok(None);
    }
    let (paths, id, version) = selected.ok_or(io::ErrorKind::InvalidInput)?;
    outcome["project"] = id.to_string().into();
    outcome["project_version"] = version.version().into();
    outcome["binding"] = serde_json::to_value(native.binding).map_err(io::Error::other)?;
    let scope = project_scope.ok_or(io::ErrorKind::InvalidInput)?;

    let core = ArtifactStore::new(scope.clone(), policy.artifacts());
    let coordinator =
        ScopedCoordinator::new(registry, core, NativePath::new(paths.root().to_owned())?)?;
    let expected = if matches!(operation, Operation::Update) {
        previous.as_ref()
    } else {
        None
    };
    let result = super::super::file_installation::publish(
        state,
        super::super::file_installation::ProjectionOptions {
            binding: native.binding,
            alias: native.alias.as_deref(),
            entry_name: native.entry_name.as_deref(),
            mode: native.mode,
        },
        &source,
        &coordinator,
        (Some(&display), expected),
        owner,
        request,
        &current,
        outcome,
    );
    match result {
        Ok(publication) => {
            outcome["publication"] = json!({"change": format!("{:?}", publication.change)});

            if publication.change == PublicationChange::Unsupported {
                return Err(io::ErrorKind::Unsupported.into());
            }
        }
        Err(error) => {
            if let Some(publication) = error
                .get_ref()
                .and_then(|source| source.downcast_ref::<PublicationError>())
            {
                outcome["publication"] = json!({"effect":format!("{:?}",publication.effect)});
            }
            return Err(error);
        }
    }
    current()?;
    Ok(Some(source))
}
