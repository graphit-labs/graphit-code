//! Authenticated Source adapter for available remote Hub projects.
use super::*;
use crate::remote_file_install::client::Transport;
use crate::remote_hub_catalog::{
    self as catalog,
    client::{ProjectsArguments, SearchArguments},
};
use graphit_auth::{Permission, authorize};
use graphit_core::module_settings::Module;

pub(super) const TOOL: &str = "graphit_hub_projects";
pub(super) const SEARCH_TOOL: &str = "graphit_hub_search";
enum Query {
    Projects(ProjectsArguments),
    Search(SearchArguments),
}

fn failure(code: &str) -> CallToolResult {
    crate::mcp_output::typed_error(json!({"status":"error","code":code}))
}
fn operation_failure(error: io::Error) -> CallToolResult {
    if let Some(result) = crate::remote_file_install::unknown_provider_result(&error) {
        return result;
    }
    let code = if catalog::is_restart(&error) {
        "catalog_restart_required"
    } else {
        match error.kind() {
            io::ErrorKind::PermissionDenied => "authentication_or_permission_denied",
            io::ErrorKind::Interrupted => "request_cancelled",
            io::ErrorKind::TimedOut => "request_deadline_expired",
            io::ErrorKind::InvalidInput => "invalid_arguments",
            io::ErrorKind::InvalidData => "invalid_remote_catalog",
            io::ErrorKind::FileTooLarge => "catalog_too_large",
            io::ErrorKind::NotConnected => "catalog_not_configured",
            io::ErrorKind::NotFound => "catalog_not_found",
            _ => "catalog_request_failed",
        }
    };
    failure(code)
}
fn denied(error: impl std::error::Error + Send + Sync + 'static) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, error)
}
async fn execute(
    state: &State,
    input: Value,
    credential: &str,
    request: &RequestContext<'_>,
    search: bool,
) -> io::Result<Value> {
    let query = if search {
        Query::Search(
            serde_json::from_value(input)
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?,
        )
    } else {
        Query::Projects(
            serde_json::from_value(input)
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?,
        )
    };
    let policy = &state.policy.native_install.hub;
    let (transport, provider, profile, identity_provider) = match &query {
        Query::Projects(input) => {
            input.validate(policy)?;
            (
                input.transport,
                input.provider.as_str(),
                input.profile.as_deref(),
                input.identity_provider.as_deref(),
            )
        }
        Query::Search(input) => {
            input.validate(policy)?;
            (
                input.transport,
                input.provider.as_str(),
                input.profile.as_deref(),
                input.identity_provider.as_deref(),
            )
        }
    };
    let issuer = state.auth.issuer();
    let caller = issuer.authenticate_runtime(credential).map_err(denied)?;
    authorize(&caller, Permission::Read(Module::Hub)).map_err(denied)?;
    let origin = match transport {
        Transport::Broker => graphit_hub::RemoteFileOrigin::Broker {
            provider: provider.to_owned(),
        },
        Transport::Standalone => graphit_hub::RemoteFileOrigin::Standalone {
            provider: provider.to_owned(),
            profile: profile.map(str::to_owned),
        },
    };
    let service = crate::remote_file_install::origin_service(issuer, &caller, &origin)?;
    let principal = crate::remote_file_install::identity_principal(
        issuer,
        &caller,
        identity_provider,
        state.native_verifiers.as_deref(),
        request,
    )
    .await?;
    let before = || request.check();
    let capture = catalog::Catalog {
        service: &service,
        principal: &principal,
        original: request,
        policy,
        http: &state.native_http,
        allow_loopback_http: state.native_allow_loopback_http,
        before: &before,
    };
    let mut result = match query {
        Query::Projects(input) => serde_json::to_value(catalog::projects(&capture, &input).await?)
            .map_err(io::Error::other)?,
        Query::Search(input) => {
            serde_json::to_value(catalog::artifacts::search(capture, &input).await?)
                .map_err(io::Error::other)?
        }
    };
    before()?;
    result["status"] = "ok".into();
    if serde_json::to_vec(&result).map_err(io::Error::other)?.len()
        > request.content_limits().max_output_bytes
    {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    before()?;
    Ok(result)
}
pub(super) async fn call(
    server: &SourceServer,
    call: CallToolRequestParams,
    context: McpRequestContext<RoleServer>,
) -> CallToolResult {
    let search = match call.name.as_ref() {
        TOOL => false,
        SEARCH_TOOL => true,
        _ => return failure("invalid_arguments"),
    };
    let input = Value::Object(call.arguments.unwrap_or_default());
    if serde_json::to_vec(&input)
        .map_or(true, |v| v.len() > server.0.policy.content.max_input_bytes)
    {
        return failure("invalid_arguments");
    }
    let Some(parts) = context.extensions.get::<Parts>() else {
        return failure("incoming_credentials_required");
    };
    if parts.headers.contains_key(axum::http::header::ORIGIN) {
        return failure("browser_origin_not_allowed");
    }
    if parts
        .headers
        .get_all(axum::http::header::AUTHORIZATION)
        .iter()
        .count()
        != 1
        || parts
            .headers
            .get_all("x-graphit-auth-origin")
            .iter()
            .count()
            != 1
    {
        return failure("ambiguous_or_missing_credentials");
    }
    if parts
        .headers
        .get("x-graphit-auth-origin")
        .and_then(|v| v.to_str().ok())
        != Some("runtime")
    {
        return failure("runtime_management_required");
    }
    let Some(raw) = parts
        .headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|v| !v.is_empty())
    else {
        return failure("credential_required");
    };
    let credential = Zeroizing::new(raw.to_owned());
    let cancel = Cancellation::default();
    let _guard = CancelOnDrop(cancel.clone());
    let original_cancel = cancel.clone();
    let state = Arc::clone(&server.0);
    let deadline = Instant::now() + state.policy.timeout;
    let handle = Handle::current();
    let (send, receive) = oneshot::channel();
    {
        let mut jobs = tokio::select! {jobs=state.jobs.lock()=>jobs,()=context.ct.cancelled()=>return failure("request_cancelled"),()=state.stop.cancelled()=>return failure("stopped"),()=tokio::time::sleep_until(deadline.into())=>return failure("request_deadline_expired")};
        jobs.reap();
        if state.stop.is_cancelled() {
            return failure("stopped");
        }
        let owner = Arc::clone(&state);
        jobs.tasks.spawn_blocking(move || {
            let result = handle.block_on(async {
                let request = RequestContext::new(owner.policy.content, &original_cancel, deadline)
                    .map_err(io::Error::other)?;
                execute(&owner, input, &credential, &request, search).await
            });
            let _ = send.send(result);
        });
    }
    tokio::select! {result=receive=>match result{Ok(Ok(payload))=>crate::mcp_output::typed(payload),Ok(Err(error))=>operation_failure(error),Err(_)=>failure("catalog_job_failed")},()=context.ct.cancelled()=>failure("request_cancelled"),()=state.stop.cancelled()=>failure("stopped"),()=tokio::time::sleep_until(deadline.into())=>failure("request_deadline_expired")}
}
