//! Local PROJECT lifecycle and global metadata removal through captured current authority.
use super::*;
use crate::remote_file_install::lifecycle::{Arguments, Operation, Scope};
pub(in crate::source_server) mod global;
use graphit_core::artifact_store::ArtifactStore;
use graphit_hub::publication::{PublicationError, PublicationFailure};

pub(super) async fn execute(
    state: &State,
    operation: Operation,
    input: Arguments,
    credential: &str,
    request: &RequestContext<'_>,
) -> io::Result<Value> {
    let mut outcome = json!({
        "status":"error","operation":operation.name(),"artifact_type":input.kind,"scope":input.scope,
        "id":input.id
    });
    let result = match input.validate(&state.policy.native_install.hub, operation) {
        Err(error) => Err(error),
        Ok(()) => match input.scope {
            Scope::Project => apply(state, operation, &input, credential, request, &mut outcome),
            Scope::GlobalCache | Scope::GlobalNative => {
                global::remove(state, &input, credential, request, &mut outcome).await
            }
        },
    };
    match result {
        Ok(()) => {
            outcome["status"] = "ok".into();
            Ok(outcome)
        }
        Err(cause) => Err(io::Error::new(
            cause.kind(),
            FileEffectFailure { outcome, cause },
        )),
    }
}

fn apply(
    state: &State,
    operation: Operation,
    input: &Arguments,
    credential: &str,
    request: &RequestContext<'_>,
    outcome: &mut Value,
) -> io::Result<()> {
    let policy = &state.policy.native_install.hub;
    input.validate(policy, operation)?;
    let issuer = state.auth.issuer();
    let caller = issuer.authenticate_runtime(credential).map_err(denied)?;
    let live = state.auth.installation();
    let before = || -> io::Result<()> {
        request.check()?;
        for permission in [
            Permission::Configure,
            Permission::ManageCache,
            Permission::External(ExternalEffect::PublishedFilesystem),
        ] {
            authorize(&caller, permission).map_err(denied)?;
        }

        request.check()
    };
    before()?;
    if !matches!(live.owner(), StoreOwner::Installation { .. })
        || live.owner_root() != state.policy.installation.root()
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let projects = state.live_projects.snapshot()?;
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
    let selected = projects
        .projects
        .get(index)
        .ok_or(io::ErrorKind::NotFound)?;
    apply_selected(state, operation, input, selected, request, outcome, &before)
}

/// Both ingresses retain their actual current authority through the local operation.
pub(in crate::source_server) fn apply_selected(
    state: &State,
    operation: Operation,
    input: &Arguments,
    selected: &(
        graphit_core::project_paths::ProjectPaths,
        graphit_core::project_identity::ProjectId,
        graphit_core::version_context::VersionContext,
    ),
    request: &RequestContext<'_>,
    outcome: &mut Value,
    authorize: &dyn Fn() -> io::Result<()>,
) -> io::Result<()> {
    let policy = &state.policy.native_install.hub;
    input.validate(policy, operation)?;
    let live = state.auth.installation();
    authorize()?;
    if !matches!(live.owner(), StoreOwner::Installation { .. })
        || live.owner_root() != state.policy.installation.root()
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let (paths, project_id, version) = selected;
    if version.scope() != paths.root() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let identity = ProjectIdentityStore::at(paths)
        .load()?
        .ok_or(io::ErrorKind::NotFound)?;
    if identity.id() != *project_id {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let scope = PublicationScope::project(paths, *project_id)?;
    let current = || -> io::Result<()> {
        authorize()?;

        if !state.live_projects.is_active(paths, *project_id, version)? {
            return Err(io::ErrorKind::NotFound.into());
        }
        if ProjectIdentityStore::at(paths).load()?.as_ref() != Some(&identity) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        request.check()
    };
    current()?;
    let kind = input.kind;
    let id = ArtifactId::new(&input.id, policy.projection()).map_err(io::Error::other)?;
    let binding = input.binding.unwrap_or(state.policy.binding);
    let target = InstallationTarget::for_artifact(binding, kind);
    let key = target.key(kind, id.as_str())?;
    let consumer = graphit_hub::registry::consumer_for_artifact(scope.publication_slot(), kind);
    outcome["project"] = project_id.to_string().into();
    outcome["project_version"] = version.version().into();
    outcome["binding"] = serde_json::to_value(binding).map_err(io::Error::other)?;
    let registry = HubRegistry::project(paths, &identity, policy.hub())?;
    let core = ArtifactStore::new(scope.clone(), policy.artifacts());
    let coordinator = ScopedCoordinator::new(
        registry,
        core.clone(),
        NativePath::new(paths.root().to_owned())?,
    )?;
    let mut writer = coordinator
        .writer(request)
        .map_err(|error| observed(error, outcome))?;
    current()?;
    let selected = writer
        .snapshot()
        .get_for_consumer(&consumer, kind, id.as_str())
        .and_then(|artifact| {
            artifact
                .installations
                .iter()
                .find(|entry| entry.target == target)
        });
    let Some(selected) = selected else {
        return Err(io::ErrorKind::NotFound.into());
    };
    if input
        .version
        .as_deref()
        .is_some_and(|version| selected.original_source.version().as_str() != version)
    {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    outcome["version"] = selected.original_source.version().as_str().into();
    if let Some(provider) = crate::required_artifacts::required_by(
        state.auth.issuer(),
        state.policy.installation.root(),
        &selected.original_source,
    )? {
        let refusal = crate::required_artifacts::RequiredByBroker { provider };
        outcome["reason"] = refusal.to_string().into();
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, refusal));
    }
    if let Some(power) = super::power::needed_by(writer.snapshot(), &selected.owners) {
        outcome["required_by"] = serde_json::to_value(&power).map_err(io::Error::other)?;
        let refusal = super::power::RequiredByPower { power };
        outcome["reason"] = refusal.to_string().into();
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, refusal));
    }
    // A power's members go with it unless something else still needs them.
    let power = match selected.target {
        InstallationTarget::NativeBinding { binding } if kind == ArtifactType::Power => {
            Some(super::power::owner(&selected.original_source, binding))
        }
        _ => None,
    };
    // Forget leaves the hook file and its `githooks` entry to the user; remove takes both.
    let hook_file = match (&selected.backend, operation) {
        (InstalledBackend::Physical { name, .. }, Operation::Remove)
            if kind == ArtifactType::Hook =>
        {
            Some(name.clone())
        }
        _ => None,
    };
    // Remove takes a server MCP's folder and the entries its install wrote; forget leaves
    // both to the user.
    let server_name = match (&selected.backend, operation) {
        (InstalledBackend::Native, Operation::Remove) if kind == ArtifactType::Mcp => Some(
            selected
                .alias
                .clone()
                .unwrap_or_else(|| id.basename().to_owned()),
        ),
        _ => None,
    };
    current()?;
    let result = match operation {
        Operation::Remove => writer.remove(&key),
        Operation::Forget => writer.forget(&key),
    }
    .map_err(|error| observed(error, outcome))?;
    outcome["publication"] = json!({"change":format!("{:?}",result.change)});
    if let Some(forgotten) = result.forgotten {
        outcome["forgotten"] = serde_json::to_value(forgotten).map_err(io::Error::other)?;
    }
    drop(writer);
    if let Some(file) = hook_file {
        super::unregister_hook(state, paths, &file, request)?;
    }
    if let Some(name) = server_name
        && graphit_hub::mcp_server::validate_name(&name).is_ok()
    {
        super::mcp_server::remove(state, paths, &name, outcome)?;
    }
    if let Some(power) = power {
        current()?;
        let released = super::power::release(
            state,
            paths,
            &power,
            &|_, _, _| false,
            matches!(operation, Operation::Forget),
            request,
        )?;
        outcome["members"] = released.into();
    }
    current()
}

fn observed(error: Box<PublicationError>, outcome: &mut Value) -> io::Error {
    outcome["publication"] = json!({"effect":format!("{:?}",error.effect)});
    let kind = match &error.failure {
        PublicationFailure::Local(error) => error.kind(),
        PublicationFailure::Physical(error) => error.kind(),
        PublicationFailure::Projection(_) => io::ErrorKind::InvalidInput,
    };
    io::Error::new(kind, error)
}
