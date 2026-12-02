//! Real public Auth producers; no fabricated service or child authority.
use graphit_auth::{
    AuthPolicy, RoleIssuer, Service, ServicePurpose, ServiceUseError,
    profile::{
        AiService, BrokerService, LocalCredentials, LocalDevice, LocalExecution,
        ProfileCredentials, ProfileData, ProfileLimits, ProviderConfig, ProviderKind, S3Location,
        S3Source, Secret,
    },
    store::{AuthPublicationEffect, AuthStore},
};
use graphit_core::{
    artifact_store::PublicationScope, brand::Brand, file_lock::Cancellation,
    installation_identity::InstallationId, project_paths::InstallationPaths,
    runtime_key::RuntimeKeyOwner,
};
use graphit_hub::{native::ContentLimits, policy::RequestContext};
use secrecy::SecretString;
use std::{sync::Arc, time::Instant};

pub fn request(cancel: &Cancellation, deadline: Instant) -> RequestContext<'_> {
    RequestContext::new(
        ContentLimits {
            max_input_bytes: 4096,
            max_output_bytes: 4096,
            max_depth: 32,
            max_nodes: 4096,
            max_scalar_bytes: 256,
            max_collection_entries: 64,
        },
        cancel,
        deadline,
    )
    .unwrap()
}
pub fn cpu() -> LocalExecution {
    LocalExecution {
        device: LocalDevice::Cpu,
        device_id: 0,
    }
}
pub fn profile(username: &str) -> ProfileData {
    ProfileData {
        name: "fixture".into(),
        provider: "service".into(),
        username: username.into(),
        organization: None,
        teams: vec![],
        credentials: ProfileCredentials::Local(LocalCredentials {
            anonymous: false,
            mcp_key: Some(Secret::new(SecretString::from("fixture-key-only"))),
            broker_key: None,
            embedding_api_key: None,
            rerank_api_key: None,
            s3: None,
        }),
    }
}
pub struct AuthFixture {
    pub runtime: Arc<RuntimeKeyOwner>,
    pub store: Arc<AuthStore>,
    installation: PublicationScope,
    _directory: tempfile::TempDir,
}
impl AuthFixture {
    #[allow(dead_code, reason = "used by the dedicated child integration target")]
    pub fn installation_root(&self) -> &std::path::Path {
        self.installation.owner_root()
    }
    /// A local provider with the fixture signed in, active.
    pub fn new(ctx: &RequestContext<'_>, embedding: AiService, rerank: AiService) -> Self {
        Self::configure(
            ctx,
            ProviderConfig {
                kind: ProviderKind::Local {
                    allow_aws_credential_chain: false,
                    broker: None,
                },
                embedding,
                rerank,
                s3: S3Location {
                    bucket: None,
                    region: None,
                    endpoint: None,
                    prefix: None,
                    source: S3Source::LocalCredentials,
                },
            },
            true,
        )
    }
    /// A Broker configured with nobody signed in to it: nothing is active. A local provider is
    /// always active, so this is how an installation has no active provider.
    #[allow(dead_code, reason = "used by the model service tests only")]
    pub fn broker_signed_out(ctx: &RequestContext<'_>) -> Self {
        Self::configure(
            ctx,
            ProviderConfig {
                kind: ProviderKind::Broker(BrokerService {
                    endpoint: "https://broker.example".into(),
                    mcp_resource: None,
                    allow_anonymous: false,
                }),
                embedding: AiService::Broker,
                rerank: AiService::Broker,
                s3: S3Location {
                    bucket: None,
                    region: None,
                    endpoint: None,
                    prefix: None,
                    source: S3Source::BrokerScope,
                },
            },
            false,
        )
    }
    fn configure(ctx: &RequestContext<'_>, config: ProviderConfig, sign_in: bool) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(directory.path()).unwrap();
        let home = base.join("home");
        let root = base.join("project");
        std::fs::create_dir(&home).unwrap();
        std::fs::create_dir(&root).unwrap();
        let paths = InstallationPaths::resolve(Brand::default(), &root, Some(&home), None).unwrap();
        graphit_fs::create_private_directory(paths.root()).unwrap();
        let runtime =
            Arc::new(RuntimeKeyOwner::start(paths.root().to_owned(), ctx.snapshot()).unwrap());
        let installation = PublicationScope::installation(
            &paths,
            InstallationId::new("fixture-installation").unwrap(),
            [root],
        )
        .unwrap();
        let store = Arc::new(AuthStore::new(paths.root(), ProfileLimits::default()).unwrap());
        let result = store
            .mutate(|doc| {
                doc.add_provider("service".into(), config, 1)?;
                if sign_in {
                    doc.replace_profile_data(profile("fixture"), 1)?;
                    doc.activate("fixture")?;
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(result, AuthPublicationEffect::Applied);
        Self {
            runtime,
            store,
            installation,
            _directory: directory,
        }
    }
    pub fn issuer(&self) -> RoleIssuer {
        RoleIssuer::new(
            &self.installation,
            self.runtime.clone(),
            self.store.clone(),
            AuthPolicy::default(),
        )
        .unwrap()
    }
    /// The installation owner's service for `purpose`.
    pub fn service(&self, purpose: ServicePurpose) -> Result<Service, ServiceUseError> {
        let issuer = self.issuer();
        issuer.service(&issuer.installation_principal(), purpose)
    }
}
