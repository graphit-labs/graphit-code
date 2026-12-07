//! Paged local metadata. Reading the registry never hydrates a payload.
use super::*;
use graphit_hub::registry::HubScope;
use std::collections::{BTreeMap, BTreeSet};

pub(super) async fn execute(
    state: &State,
    input: ListArguments,
    credential: &str,
    request: &RequestContext<'_>,
) -> io::Result<Value> {
    let policy = &state.policy.native_install.hub;
    if input.limit == 0
        || input.limit > policy.content().max_collection_entries
        || input.offset.checked_add(input.limit).is_none()
        || input
            .project_dir
            .as_ref()
            .is_some_and(|path| !path.is_absolute())
        || input.global
            && (input.project_dir.is_some()
                || input.project_version.is_some()
                || input.binding.is_some())
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    if let Some(id) = &input.id {
        ArtifactId::new(id, policy.projection()).map_err(io::Error::other)?;
    }
    let version = input
        .version
        .as_deref()
        .map(|version| ConcreteVersion::new(version, policy.projection()))
        .transpose()
        .map_err(io::Error::other)?;
    let issuer = state.auth.issuer();
    let caller = issuer.authenticate_runtime(credential).map_err(denied)?;
    authorize(&caller, Permission::Read(Module::Hub)).map_err(denied)?;
    let identity = crate::remote_file_install::identity_principal(
        issuer,
        &caller,
        input.identity_provider.as_deref(),
        state.native_verifiers.as_deref(),
        request,
    )
    .await?;
    let live = state.auth.installation();
    let before = || request.check();
    before()?;
    let StoreOwner::Installation { installation_id } = live.owner() else {
        return Err(io::ErrorKind::PermissionDenied.into());
    };
    if live.owner_root() != state.policy.installation.root() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let projects = state.live_projects.snapshot()?;
    let project = if input.global {
        None
    } else {
        let index = match input.project_dir.as_deref() {
            Some(root) => super::super::select_project(
                &projects.projects,
                &std::fs::canonicalize(root)?,
                input.project_version.as_deref(),
            )
            .map_err(io::Error::other)?,
            None if input.project_version.is_none() => {
                projects.current.ok_or(io::ErrorKind::NotFound)?
            }
            None => return Err(io::ErrorKind::InvalidInput.into()),
        };
        Some(
            projects
                .projects
                .get(index)
                .ok_or(io::ErrorKind::NotFound)?,
        )
    };
    let (registry, consumer) = if let Some((paths, id, version)) = project {
        if version.scope() != paths.root() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let identity = ProjectIdentityStore::at(paths)
            .load()?
            .ok_or(io::ErrorKind::NotFound)?;
        if identity.id() != *id {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let scope = PublicationScope::project(paths, *id)?;
        (
            HubRegistry::project(paths, &identity, policy.hub())?,
            scope.publication_slot(),
        )
    } else {
        let registry = state.policy.registry.clone();
        if !matches!(registry.scope(),HubScope::Global {installation_id:id} if id==installation_id.as_str())
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        (
            registry,
            graphit_core::artifact_store::PublicationSlot::Scope,
        )
    };
    let document = registry.load()?;
    let mut entries = Vec::new();
    let mut origins = BTreeMap::new();
    let mut matched = 0usize;
    let mut next_offset = None;
    for (kind, id, artifact) in document.entries() {
        if artifact.consumer != graphit_hub::registry::consumer_for_artifact(consumer.clone(), kind)
        {
            continue;
        }
        if input
            .kind
            .is_some_and(|requested| requested.artifact_type() != kind)
            || input.id.as_ref().is_some_and(|requested| requested != id)
        {
            continue;
        }
        for installed in &artifact.installations {
            before()?;
            let source = &installed.original_source;
            if version
                .as_ref()
                .is_some_and(|version| source.version() != version)
                || input
                    .binding
                    .is_some_and(|binding| !installed.target.includes(binding))
            {
                continue;
            }
            if matched < input.offset {
                matched += 1;
                continue;
            }
            if entries.len() == input.limit {
                next_offset = Some(matched);
                break;
            }
            if let Some(origin) = source.remote_file_origin() {
                let key = serde_json::to_vec(origin).map_err(io::Error::other)?;
                origins
                    .entry(key)
                    .or_insert_with(|| (origin, BTreeSet::new()))
                    .1
                    .insert(source.producer());
            }
            entries.push(json!({"artifact_type":kind,"id":id,"version":source.version(),"producer":source.producer(),"target":installed.target,"origin":source.remote_file_origin(),"alias":installed.alias,"entry_name":installed.entry_name,"display":installed.display,"owners":installed.owners}));
            matched += 1;
        }
        if next_offset.is_some() {
            break;
        }
    }
    if let Some((paths, id, version)) = project
        && !state.live_projects.is_active(paths, *id, version)?
    {
        return Err(io::ErrorKind::NotFound.into());
    }
    for (origin, producers) in origins.values() {
        before()?;
        authorize_origin(state, origin, producers, &caller, &identity, request).await?;
    }
    before()?;
    let value =
        json!({"status":"ok","global":input.global,"entries":entries,"next_offset":next_offset});
    if serde_json::to_vec(&value).map_err(io::Error::other)?.len()
        > policy.content().max_output_bytes
    {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    before()?;
    // Authorization can await the remote origin after the project snapshot was captured.
    if let Some((paths, id, version)) = project
        && !state.live_projects.is_active(paths, *id, version)?
    {
        return Err(io::ErrorKind::NotFound.into());
    }
    Ok(value)
}

/// `identity` selects standalone ACL grants; Broker origins use the caller's own service.
async fn authorize_origin(
    state: &State,
    origin: &RemoteFileOrigin,
    producers: &BTreeSet<graphit_core::project_identity::ProjectId>,
    caller: &graphit_auth::Principal,
    identity: &graphit_auth::Principal,
    request: &RequestContext<'_>,
) -> io::Result<()> {
    let service = crate::remote_file_install::origin_service(state.auth.issuer(), caller, origin)?;
    if matches!(origin, RemoteFileOrigin::Standalone { .. }) {
        let first = *producers.first().ok_or(io::ErrorKind::InvalidInput)?;
        let transport = FileTransport::open(
            &service,
            identity,
            request,
            first,
            &state.native_http,
            state.native_allow_loopback_http,
        )
        .await?;
        for producer in producers {
            transport
                .authorize_producer(*producer, &state.policy.native_install.hub)
                .await?;
        }
        transport.check()?;
    } else {
        // Each Broker STS capability remains bound to its own project.
        for producer in producers {
            let transport = FileTransport::open(
                &service,
                caller,
                request,
                *producer,
                &state.native_http,
                state.native_allow_loopback_http,
            )
            .await?;
            transport
                .authorize(&state.policy.native_install.hub)
                .await?;
        }
    }
    service.check().map_err(denied)?;
    Ok(())
}
