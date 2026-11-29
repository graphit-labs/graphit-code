//! Keep the selected FILE service alive until the selected skill's publication finishes.
use super::HubSelection;
use crate::{managed_roles::InstallResources, remote_file_install::FileTransport};
use graphit_auth::{Permission, authorize};
use graphit_core::{
    artifact_store::{ArtifactStore, PublicationScope, StoreOwner},
    module_settings::Module,
};
use graphit_daemon::broker_verifiers::BrokerVerifierCache;
use graphit_hub::{RemoteFileOrigin, SourceRef, policy::RequestContext};
use std::{io, sync::Arc};

/// Existing Source transport owners, captured before the blocking publication worker.
/// This value contains no credential and does not grant access to a source.
pub struct NativeSkillTransport {
    pub(crate) http: reqwest::Client,
    pub(crate) verifiers: Option<Arc<BrokerVerifierCache>>,
    pub(crate) allow_loopback_http: bool,
    pub(crate) runtime: tokio::runtime::Handle,
}
impl NativeSkillTransport {
    pub(super) fn with_source<T>(
        &self,
        resources: &InstallResources<'_>,
        credential: &str,
        selection: &HubSelection,
        source: &SourceRef,
        original: &RequestContext<'_>,
        operation: impl FnOnce(&dyn Fn() -> io::Result<()>) -> io::Result<T>,
    ) -> io::Result<T> {
        self.runtime.block_on(async {
            original.check()?;
            let issuer = resources.auth.issuer();
            let caller = issuer
                .authenticate_runtime(credential)
                .map_err(io::Error::other)?;
            let origin = source
                .remote_file_origin()
                .ok_or(io::ErrorKind::InvalidInput)?;
            if matches!(origin, RemoteFileOrigin::Broker { .. })
                && selection.identity_provider.is_some()
            {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            let service = crate::remote_file_install::origin_service(issuer, &caller, origin)?;
            let principal = crate::remote_file_install::identity_principal(
                issuer,
                &caller,
                selection.identity_provider.as_deref(),
                self.verifiers.as_deref(),
                original,
            )
            .await?;
            let transport = FileTransport::open(
                &service,
                &principal,
                original,
                source.producer(),
                &self.http,
                self.allow_loopback_http,
            )
            .await?;
            let policy = &resources.policy.native_install.hub;
            transport.authorize(policy).await?;
            authorize(&caller, Permission::Read(Module::Hub)).map_err(io::Error::other)?;
            let check = || -> io::Result<()> {
                original.check()?;
                transport.check()
            };
            check()?;
            let installation = &resources.policy.installation;
            let live = resources.auth.installation();
            let StoreOwner::Installation { installation_id } = live.owner() else {
                return Err(io::ErrorKind::PermissionDenied.into());
            };
            if live.owner_root() != installation.root() {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            let scope = PublicationScope::installation(
                installation,
                installation_id.clone(),
                [installation.root().to_owned()],
            )?;
            let cache = ArtifactStore::new(scope, policy.artifacts());
            if !transport.verify_cache(source, &cache, source.directory().as_path())? {
                return Err(io::ErrorKind::NotFound.into());
            }
            let result = operation(&check)?;
            check()?;
            if !transport.verify_cache(source, &cache, source.directory().as_path())? {
                return Err(io::ErrorKind::Interrupted.into());
            }
            check()?;
            Ok(result)
        })
    }
}
