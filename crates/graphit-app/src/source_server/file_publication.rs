//! PROJECT FILE selection and HubWrite remain independent permissions.
use super::*;
use crate::file_publication::{self, Metadata};
use graphit_auth::{Permission, ServicePurpose};
use graphit_core::module_settings::Module;
use graphit_core::{
    artifact_store::{CapturedSourceReader, CopyPolicy, PublicationScope, SourceReadLimits},
    native_path::NativePath,
};
use graphit_hub::SourceRef;

pub(super) const TOOL: &str = "graphit_hub_publish_file";
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Arguments {
    pub(super) publication: Metadata,
    #[serde(default, deserialize_with = "present")]
    pub(super) project_dir: Option<NativePath>,
    #[serde(default, deserialize_with = "present")]
    pub(super) project_version: Option<String>,
}

pub(super) async fn execute(
    state: &State,
    selected: &(ProjectPaths, ProjectId, VersionContext),
    input: Arguments,
    caller: &graphit_auth::Principal,
    request: &RequestContext<'_>,
) -> io::Result<Value> {
    let (paths, id, version) = selected;
    if !state.live_projects.is_active(paths, *id, version)? {
        return Err(io::ErrorKind::NotFound.into());
    }
    let policy = &state.policy.native_install.hub;
    let (artifact_id, artifact_version) = input.publication.validate(policy)?;
    let issuer = state.auth.issuer();
    let scope = PublicationScope::project(paths, *id)?;

    project_principal(caller, &scope, version, Permission::Read(Module::Hub))
        .map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, e))?;
    let service = issuer
        .provider_service(
            caller,
            ServicePurpose::HubWrite,
            &input.publication.provider,
        )
        .map_err(|e| {
            crate::remote_file_install::provider_failure(issuer, &input.publication.provider, e)
        })?;
    let before = || -> io::Result<()> {
        request.check()?;
        service.check().map_err(io::Error::other)?;
        if !state.live_projects.is_active(paths, *id, version)? {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(())
    };
    before()?;
    let source = SourceRef::resources(
        paths,
        *id,
        input.publication.artifact_type.artifact_type(),
        artifact_id,
        artifact_version,
        policy.projection(),
    )
    .map_err(io::Error::other)?;
    // An MCP server that an agent runs with `mcp run` publishes from its server folder,
    // described by its module docstring.
    let mcp_server = crate::mcp_server::publication_reader(
        paths,
        source.artifact_type(),
        source.id(),
        policy,
        request,
    )?;
    // A hook may also be a file written in the project's hooks folder.
    let project_hook = crate::project_hooks::publication_reader(
        paths,
        source.artifact_type(),
        source.id(),
        source.directory().as_path(),
        policy,
        request,
    )?;
    let mut publication = input.publication.clone();
    let (_owned_source, reader) = match (mcp_server, project_hook) {
        (Some((owner, reader, description)), _) => {
            publication.description = Some(description);
            (Some(owner), reader)
        }
        (None, Some((owner, reader))) => (Some(owner), reader),
        (None, None) => {
            let relative = source
                .directory()
                .as_path()
                .strip_prefix(paths.root())
                .map_err(io::Error::other)?;
            let reader = CapturedSourceReader::capture_project(
                &scope,
                relative,
                graphit_fs::NodeKind::Directory,
                &policy.snapshot_policy(CopyPolicy::FollowLinks, [])?,
                SourceReadLimits::new(
                    64 * 1024,
                    64 * 1024,
                    policy.copy().total_file_bytes_limit(),
                )?,
                request.snapshot(),
            )?;
            (None, reader)
        }
    };
    let prepared = file_publication::prepare(&publication, *id, &reader, policy, request, &before)?;
    before()?;
    let storage = crate::native_storage_credentials::broker_credentials(
        &service,
        request,
        *id,
        &state.native_http,
        state.native_allow_loopback_http,
    )
    .await
    .map_err(io::Error::from)?;
    let project_metadata = crate::hub_project_metadata::publish(
        storage.store.as_ref(),
        &storage.prefix,
        (paths, *id),
        policy.content().max_input_bytes,
        request,
        &|| {
            before()?;
            storage.check().map_err(io::Error::from)
        },
    )
    .await?;
    let receipt = file_publication::publish(
        file_publication::Input {
            store: storage.store.as_ref(),
            storage_prefix: &storage.prefix,
            prepared,
        },
        request,
        || {
            before()?;
            storage.check().map_err(io::Error::from)
        },
    )
    .await
    .map_err(|cause| crate::hub_project_metadata::artifact_failure(project_metadata, cause))?;
    Ok(json!({"status":"published","publication":receipt,"project_metadata":project_metadata}))
}

pub(super) fn operation_failure(error: io::Error) -> CallToolResult {
    let mut result = coded_failure(&error);
    crate::mcp_server::annotate(&mut result, &error);
    result
}
fn coded_failure(error: &io::Error) -> CallToolResult {
    tracing::warn!(error = ?error, "Hub file publication failed");
    let metadata = error
        .get_ref()
        .and_then(|e| e.downcast_ref::<crate::hub_project_metadata::Failure>());
    let error = metadata.map_or(error, |effect| &effect.cause);
    if let Some(result) = crate::remote_file_install::unknown_provider_result(error) {
        return result;
    }
    let code = match (crate::native_publication::cause_code(error), error.kind()) {
        ("conditional_conflict", _) => "file_publication_conflict",
        (_, io::ErrorKind::PermissionDenied) => "authentication_or_permission_denied",
        (_, io::ErrorKind::Interrupted | io::ErrorKind::TimedOut) => "request_cancelled_or_expired",
        (_, io::ErrorKind::InvalidInput) => "invalid_arguments",
        (_, io::ErrorKind::AlreadyExists) => "file_publication_conflict",
        _ => "file_publication_failed",
    };
    let mut body = if let Some(effect) = error
        .get_ref()
        .and_then(|e| e.downcast_ref::<file_publication::Failure>())
    {
        let cause = match crate::native_publication::cause_code(&effect.cause) {
            "native_operation_failed" => "file_operation_failed",
            cause => cause,
        };
        json!({"status":"error","code":code,"stage":effect.stage,"publication":effect.receipt,"cause":cause,"owned_temporary_residue":crate::native_publication::cleanup_residue(&effect.cause)})
    } else {
        let mut body = json!({"status":"error","code":code,"cause":crate::native_publication::cause_code(error)});
        // Say what was refused (a name with `/`, a bad version, an invalid `POWER.json`) when
        // the error knows.
        if matches!(
            error.kind(),
            io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData
        ) && let Some(inner) = error.get_ref()
        {
            body["message"] = json!(inner.to_string());
        }
        body
    };
    if let Some(effect) = metadata {
        body["project_metadata"] = json!(effect.effect);
        if body.get("stage").is_none() {
            body["stage"] = json!(effect.stage);
            body["cause"] = json!(crate::native_publication::cause_code(error));
        }
    }
    crate::mcp_output::typed_error(body)
}
