//! One reconciliation producer shared by the CLI and Runtime MCP.
use super::file_installation::FileEffectFailure;
use super::*;
use crate::{remote_file_install::client::UpdateAllArguments, sync_entry::Arguments};

pub(super) async fn execute(
    state: &State,
    value: Value,
    credential: &str,
    request: &RequestContext<'_>,
) -> io::Result<Value> {
    let mut input: Arguments = serde_json::from_value(value)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    // All reads and effects use the original administrative caller, never a replacement runtime key.
    let caller = state
        .auth
        .issuer()
        .authenticate_runtime(credential)
        .map_err(|cause| io::Error::new(io::ErrorKind::PermissionDenied, cause))?;
    for permission in [
        graphit_auth::Permission::Configure,
        graphit_auth::Permission::ManageAccessGrants,
        graphit_auth::Permission::ManageCache,
        graphit_auth::Permission::External(graphit_auth::ExternalEffect::PublishedFilesystem),
    ] {
        graphit_auth::authorize(&caller, permission)
            .map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, e))?;
    }
    let projects = state.live_projects.snapshot()?;
    let index = match input.project_dir.as_deref() {
        Some(path) if path.is_absolute() => select_project(
            &projects.projects,
            &std::fs::canonicalize(path)?,
            input.project_version.as_deref(),
        )
        .map_err(io::Error::other)?,
        Some(_) => return Err(io::ErrorKind::InvalidInput.into()),
        None if input.project_version.is_none() => {
            projects.current.ok_or(io::ErrorKind::NotFound)?
        }
        None => return Err(io::ErrorKind::InvalidInput.into()),
    };
    let (paths, _, version) = projects
        .projects
        .get(index)
        .ok_or(io::ErrorKind::NotFound)?;
    let agent = match input.agent {
        Some(binding) => binding,
        None => state
            .roles
            .configured_binding(Some(paths.root()), request)?,
    };
    input.project_dir = Some(paths.root().to_owned());
    input.project_version = Some(version.version().to_owned());
    input.agent = Some(agent);
    let mut result = json!({"status":"ok","operation":"sync","steps":{}});
    match crate::instruction_overrides::sync(
        state.auth.issuer(),
        &caller,
        &state.policy.installation,
        state.native_allow_loopback_http,
        request,
    )
    .await
    {
        Ok(value) => result["steps"]["broker_instructions"] = value,
        Err(cause) => {
            result["status"] = "error".into();
            result["failed_step"] = "broker_instructions".into();
            return Err(FileEffectFailure::observed(result, cause));
        }
    }
    // Before the Hub updates, so a required artifact installed here is also reapplied there.
    // One failing artifact leaves the others and the remaining steps running.
    let required = super::file_installation::required::sync(
        state,
        &caller,
        credential,
        (paths, version.version(), agent),
        request,
    )
    .await;
    let required_failed = match required {
        Ok(value) => {
            let failed = value["status"] == "error";
            result["steps"]["broker_required_artifacts"] = value;
            failed
        }
        Err(cause) => {
            result["status"] = "error".into();
            result["failed_step"] = "broker_required_artifacts".into();
            return Err(FileEffectFailure::observed(result, cause));
        }
    };
    // Machine-wide Hub installations (code indexes, docs, the download cache) live in
    // Graphit's own directory, never in an agent's home configuration.
    for global in [true, false] {
        let step = if global { "hub_global" } else { "hub_project" };
        let hub = UpdateAllArguments {
            global,
            project_dir: if global {
                None
            } else {
                input.project_dir.clone()
            },
            project_version: if global {
                None
            } else {
                input.project_version.clone()
            },
            binding: None,
            identity_provider: None,
        };
        match super::file_installation::update::sync(state, hub, credential, request).await {
            Ok(value) => result["steps"][step] = value,
            Err(cause) => {
                result["status"] = "error".into();
                result["failed_step"] = step.into();
                if let Some(failure) = cause
                    .get_ref()
                    .and_then(|e| e.downcast_ref::<FileEffectFailure>())
                {
                    result["steps"][step] = failure.outcome.clone();
                }
                return Err(FileEffectFailure::observed(result, cause));
            }
        }
    }
    let roles = state.roles.clone();
    let credential = zeroize::Zeroizing::new(credential.to_owned());
    let cancel = request.cancellation().clone();
    let deadline = request.snapshot().required_deadline()?;
    let content = state.policy.content;
    let native = tokio::task::spawn_blocking(move || {
        let original = RequestContext::new(content, &cancel, deadline).map_err(io::Error::other)?;
        roles.sync_native(&input, &credential, &original)
    })
    .await
    .unwrap_or_else(|cause| Err(io::Error::other(cause)));
    match native {
        Ok(value) => result["steps"]["native"] = value,
        Err(cause) => {
            result["status"] = "error".into();
            result["failed_step"] = "native".into();
            if let Some(failure) = cause
                .get_ref()
                .and_then(|e| e.downcast_ref::<FileEffectFailure>())
            {
                result["steps"]["native"] = failure.outcome.clone();
            }
            return Err(FileEffectFailure::observed(result, cause));
        }
    }
    if required_failed {
        result["status"] = "error".into();
        result["failed_step"] = "broker_required_artifacts".into();
        return Err(FileEffectFailure::observed(
            result,
            io::Error::other("a Broker-required artifact could not be installed"),
        ));
    }
    Ok(result)
}
