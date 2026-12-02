//! Remote catalog retraction uses the Web user's own HubWrite service and Broker authority.
use super::SourceServer;
use crate::hub_unpublish::{self, Arguments, Failure};
use graphit_auth::{Principal, ServicePurpose};
use graphit_core::artifact_store::StoreOwner;
use graphit_hub::policy::RequestContext;
use serde_json::{Value, json};
use std::io;

fn denied(error: impl std::error::Error + Send + Sync + 'static) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, error)
}

impl SourceServer {
    pub(crate) async fn web_hub_unpublish(
        &self,
        caller: &Principal,
        original: &RequestContext<'_>,
        input: Arguments,
    ) -> io::Result<Value> {
        let state = &self.0;
        let policy = &state.policy.native_install.hub;
        input.validate(policy)?;
        original.check()?;
        let installation = state.auth.installation();
        let service = state
            .auth
            .issuer()
            .provider_service(caller, ServicePurpose::HubWrite, &input.provider)
            .map_err(denied)?;
        let before = || -> io::Result<()> {
            original.check()?;
            if state.stop.is_cancelled() {
                return Err(io::ErrorKind::NotConnected.into());
            }
            service.check().map_err(denied)?;
            if !matches!(installation.owner(), StoreOwner::Installation { .. })
                || installation.owner_root() != state.policy.installation.root()
            {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            Ok(())
        };
        before()?;
        let storage = crate::native_storage_credentials::broker_credentials(
            &service,
            original,
            input.producer,
            &state.native_http,
            state.native_allow_loopback_http,
        )
        .await
        .map_err(io::Error::from)?;
        let current = || -> io::Result<()> {
            before()?;
            storage.check().map_err(io::Error::from)
        };
        current()?;
        let receipt = hub_unpublish::execute(
            hub_unpublish::Input {
                arguments: &input,
                storage: &storage,
                client: &state.native_http,
                policy,
            },
            original,
            &current,
        )
        .await?;
        let status = if input.target.sets_latest() {
            "latest_set"
        } else {
            "unpublished"
        };
        let response = json!({"status":status,"retraction":&receipt});
        if let Err(cause) = current() {
            return Err(io::Error::new(
                cause.kind(),
                Failure {
                    receipt,
                    stage: "delivery",
                    cause,
                },
            ));
        }
        Ok(response)
    }
}

/// Only the typed kernel receipt and finite cause enter the public envelope.
pub(crate) fn failure_body(error: &io::Error) -> Value {
    if let Some(failure) = error
        .get_ref()
        .and_then(|error| error.downcast_ref::<Failure>())
    {
        json!({"status":"error","stage":failure.stage,"retraction":&failure.receipt,
            "cause":crate::native_publication::cause_code(&failure.cause)})
    } else {
        json!({"status":"error","retraction":{"catalog":"not_attempted"},
            "cause":crate::native_publication::cause_code(error)})
    }
}
