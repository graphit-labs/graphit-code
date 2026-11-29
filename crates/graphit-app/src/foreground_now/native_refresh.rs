//! One owned administrative rotation for the selected provider's current credential.
use super::Plan;
use graphit_auth::{
    ServicePurpose, ServiceUseError, broker::oauth::NativeOAuth, profile::ProviderKind,
    profile_manager::NativeProfileManager,
};
use graphit_core::file_lock::Cancellation;
use std::{
    io,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) struct NativeRefreshJob {
    stop: Cancellation,
    job: tokio::task::JoinSet<io::Result<()>>,
}
impl NativeRefreshJob {
    pub fn start(plan: Arc<Plan>, service: Cancellation) -> Self {
        let stop = Cancellation::default();
        if service.is_cancelled() {
            stop.cancel();
        }
        let operation_stop = stop.clone();
        let mut job = tokio::task::JoinSet::new();
        job.spawn(async move {
            let operation = rotate(&plan, &operation_stop);
            tokio::pin!(operation);
            let result = tokio::select! {
                biased;
                result = &mut operation => result,
                () = service.cancelled() => {
                    operation_stop.cancel();
                    operation.await
                },
                () = operation_stop.cancelled() => operation.await,
            };
            result.map_err(|error| {
                if operation_stop.is_cancelled() {
                    io::Error::new(io::ErrorKind::Interrupted, error)
                } else {
                    error
                }
            })
        });
        Self { stop, job }
    }
    pub fn cancel(&self) {
        self.stop.cancel();
    }
    pub async fn join(&mut self) -> io::Result<()> {
        self.job
            .join_next()
            .await
            .ok_or_else(|| io::Error::other("native refresh operation already joined"))?
            .map_err(io::Error::other)?
    }
}

async fn rotate(plan: &Plan, stop: &Cancellation) -> io::Result<()> {
    let original = plan
        .policy
        .request_context(std::time::Instant::now(), stop)
        .map_err(io::Error::other)?;
    let issuer = plan.auth.issuer();
    let caller = issuer.installation_principal();
    // A Records demand may already have rotated the same selected account.
    match issuer.service(&caller, ServicePurpose::PresencePublish) {
        Ok(_) => return Ok(()),
        Err(ServiceUseError::NeedsRefresh) => (),
        Err(error) => return Err(io::Error::other(error)),
    }
    let snapshot = issuer.store().load().map_err(io::Error::other)?;
    let (provider, _) = snapshot.document().active().map_err(io::Error::other)?;
    let ProviderKind::Broker(binding) = &provider.config().kind else {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "native refresh provider changed",
        ));
    };
    if provider.name() != plan.provider.name() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "native refresh provider changed",
        ));
    }
    let verifier = plan
        .verifiers
        .as_ref()
        .ok_or(io::ErrorKind::InvalidInput)?
        .get_native(binding, provider.revision())
        .map_err(io::Error::other)?;
    let oauth = NativeOAuth::new(
        &verifier,
        crate::admin_auth::oauth_limits(plan.policy.content()),
    )
    .map_err(io::Error::other)?;
    let manager =
        NativeProfileManager::new(issuer, &caller, &original).map_err(io::Error::other)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_secs();
    let now = i64::try_from(now).map_err(io::Error::other)?;
    match manager.refresh_broker(&oauth, now).await {
        Ok(_) => Ok(()),
        // Another rotation of the same account may have completed meanwhile.
        Err(_)
            if issuer
                .service(&caller, ServicePurpose::PresencePublish)
                .is_ok() =>
        {
            Ok(())
        }
        Err(error) => Err(io::Error::other(error)),
    }
}
