//! Global lifecycle is metadata-only; neither remote storage nor payloads are opened.
use super::*;
use graphit_core::artifact_store::StoreOwner;
use graphit_hub::{ConcreteVersion, registry::HubScope};

pub(super) async fn remove(
    state: &State,
    input: &Arguments,
    credential: &str,
    request: &RequestContext<'_>,
    outcome: &mut Value,
) -> io::Result<()> {
    let caller = state
        .auth
        .issuer()
        .authenticate_runtime(credential)
        .map_err(denied)?;
    // Global Native installations need the Native installation permissions.
    let caller = if input.scope == Scope::GlobalNative {
        state.native_principal(&caller, request).await?
    } else {
        caller
    };
    for permission in [
        Permission::Configure,
        Permission::ManageCache,
        Permission::External(ExternalEffect::PublishedFilesystem),
    ] {
        authorize(&caller, permission).map_err(denied)?;
    }
    apply(state, input, request, outcome, &|| request.check())
}
pub(in crate::source_server) fn apply(
    state: &State,
    input: &Arguments,
    request: &RequestContext<'_>,
    outcome: &mut Value,
    authorize: &dyn Fn() -> io::Result<()>,
) -> io::Result<()> {
    let live = state.auth.installation();
    let registry = &state.policy.registry;
    let StoreOwner::Installation { installation_id } = live.owner() else {
        return Err(io::ErrorKind::PermissionDenied.into());
    };
    if live.owner_root() != state.policy.installation.root()
        || live.brand() != state.policy.installation.brand()
        || registry.path().parent() != Some(state.policy.installation.root())
        || registry.scope()
            != &(HubScope::Global {
                installation_id: installation_id.as_str().to_owned(),
            })
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let current = || {
        authorize()?;

        request.check()
    };
    current()?;
    let policy = &state.policy.native_install.hub;
    let version = ConcreteVersion::new(
        input
            .version
            .as_deref()
            .ok_or(io::ErrorKind::InvalidInput)?,
        policy.projection(),
    )
    .map_err(|cause| io::Error::new(io::ErrorKind::InvalidInput, cause))?;
    let target = match input.scope {
        Scope::GlobalCache => InstallationTarget::GlobalCache,
        Scope::GlobalNative => InstallationTarget::GlobalNative,
        Scope::Project => return Err(io::ErrorKind::InvalidInput.into()),
    };
    let mut writer = registry.writer(
        request
            .snapshot()
            .required_deadline()?
            .saturating_duration_since(Instant::now()),
        request.cancellation(),
    )?;
    current()?;
    let selected = writer
        .snapshot()
        .get_version(input.kind, &input.id, &version)
        .ok_or(io::ErrorKind::NotFound)?;
    if selected.installations.len() != 1 || selected.installations[0].target != target {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    outcome["version"] = version.as_str().into();
    outcome["producer"] = selected.installations[0]
        .original_source
        .producer()
        .to_string()
        .into();
    outcome["payload_preserved"] = true.into();
    current()?;
    // A failed save may follow the native replacement; retain uncertainty until observed.
    outcome["publication"] = json!({"effect":"MayHaveApplied"});
    match writer.remove_metadata_version(input.kind, &input.id, &version) {
        Ok(changed) => {
            outcome["publication"] =
                json!({"change":if changed {"MetadataRemoved"} else {"VerifiedUnchanged"}});
            // A server MCP's folder goes with the last cached version of its artifact.
            if input.kind == ArtifactType::Mcp
                && target == InstallationTarget::GlobalCache
                && !writer
                    .snapshot()
                    .entries()
                    .any(|(kind, id, _)| kind == ArtifactType::Mcp && id == input.id)
            {
                let name = input.id.rsplit('/').next().unwrap_or(&input.id);
                if graphit_hub::mcp_server::validate_name(name).is_ok() {
                    super::super::mcp_server::remove_global(state, name, outcome)?;
                }
            }
        }
        Err(cause) => {
            if current().is_ok() {
                match registry.load() {
                    Ok(document) if current().is_ok() => {
                        let removed = document
                            .get_version(input.kind, &input.id, &version)
                            .is_none();
                        outcome["publication"] =
                            json!({"effect":if removed {"Applied"} else {"NotApplied"}});
                    }
                    _ => (),
                }
            }
            return Err(cause);
        }
    }
    current()
}
