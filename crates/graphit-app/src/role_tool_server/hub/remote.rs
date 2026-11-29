//! Existing catalog kernels with a current Role service and independent remote authority.
use super::*;
use crate::remote_file_install::client::Transport;
use crate::remote_hub_catalog::{
    self as catalog,
    client::{ProjectsArguments, SearchArguments},
};

enum Query {
    Projects(ProjectsArguments),
    Search(SearchArguments),
}
pub(super) async fn read(
    state: &State,
    grant: &Principal,
    operation: Operation,
    input: Option<Value>,
    original: &RequestContext<'_>,
) -> ToolResult {
    let policy = &state.policy.source.native_install.hub;
    let query = match operation {
        Operation::HubProjects => Query::Projects(parse(input)?),
        Operation::HubSearch => Query::Search(parse(input)?),
        _ => return Err(error("unknown_tool")),
    };
    let (transport, provider, profile, identity_provider) = match &query {
        Query::Projects(q) => {
            q.validate(policy).map_err(catalog_failure)?;
            (
                q.transport,
                q.provider.as_str(),
                q.profile.as_deref(),
                q.identity_provider.as_deref(),
            )
        }
        Query::Search(q) => {
            q.validate(policy).map_err(catalog_failure)?;
            (
                q.transport,
                q.provider.as_str(),
                q.profile.as_deref(),
                q.identity_provider.as_deref(),
            )
        }
    };
    authorize(grant, Permission::Read(Module::Hub))
        .map_err(|_| error("authentication_or_permission_denied"))?;
    original.check().map_err(io_failure)?;
    let issuer = state.auth.issuer();
    let lease = match transport {
        Transport::Broker => issuer.provider_service(grant, ServicePurpose::HubRead, provider),
        Transport::Standalone => {
            issuer.service_for(grant, ServicePurpose::HubRead, provider, profile)
        }
    }
    .map_err(service_failure)?;
    let identity = identity_provider
        .map(|provider| issuer.provider_service(grant, ServicePurpose::HubRead, provider))
        .transpose()
        .map_err(service_failure)?;
    if identity
        .as_ref()
        .is_some_and(|identity| identity.mode() != graphit_auth::ServiceMode::BrokerNative)
    {
        return Err(error("wrong_service_mode"));
    }
    let before = || -> io::Result<()> {
        original.check()?;
        if let Some(identity) = &identity {
            identity.check().map_err(io::Error::other)?;
        }
        Ok(())
    };
    before().map_err(io_failure)?;
    let capture = catalog::Catalog {
        service: &lease,
        principal: grant,
        original,
        policy,
        http: state
            .hub_http
            .as_ref()
            .ok_or_else(|| error("hub_transport_unavailable"))?,
        allow_loopback_http: state.hub_allow_loopback_http,
        before: &before,
    };
    let mut value = match query {
        Query::Projects(q) => serde_json::to_value(
            catalog::projects(&capture, &q)
                .await
                .map_err(catalog_failure)?,
        ),
        Query::Search(q) => serde_json::to_value(
            catalog::artifacts::search(capture, &q)
                .await
                .map_err(catalog_failure)?,
        ),
    }
    .map_err(|_| error("response_encoding_failed"))?;
    value["status"] = "ok".into();
    if serde_json::to_vec(&value)
        .map_err(|_| error("response_encoding_failed"))?
        .len()
        > policy.content().max_output_bytes
    {
        return Err(error("response_limit"));
    }
    before().map_err(io_failure)?;
    Ok(value)
}
fn catalog_failure(cause: io::Error) -> Value {
    if catalog::is_restart(&cause) {
        return error("catalog_restart_required");
    }
    match cause.kind() {
        io::ErrorKind::InvalidInput => error("invalid_arguments"),
        io::ErrorKind::InvalidData => error("invalid_remote_catalog"),
        io::ErrorKind::NotFound => error("catalog_not_found"),
        io::ErrorKind::FileTooLarge => error("catalog_too_large"),
        _ => io_failure(cause),
    }
}
