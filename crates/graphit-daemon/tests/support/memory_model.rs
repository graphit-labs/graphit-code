//! Isolated real PROJECT/Auth/service producers for Memory consumer integration.
use super::memory_api::{MemoryStoreReadLimits, MemoryStoreWriteLimits};
use graphit_auth::profile::{
    AiService, LocalCredentials, LocalDevice, LocalExecution, ProfileCredentials, ProfileData,
    ProfileLimits, ProviderConfig, ProviderKind, S3Location, S3Source, Secret,
};
use graphit_auth::store::AuthPublicationEffect;
use graphit_auth::*;
use graphit_core::{
    artifact_store::{PublicationScope, SnapshotContext},
    brand::Brand,
    file_lock::Cancellation,
    installation_identity::InstallationId,
    module_settings::Module,
    project_paths::{InstallationPaths, ProjectPaths},
    runtime_key::RuntimeKeyOwner,
    version_context::{Checkout, VersionContext},
};
use graphit_hub::{native::ContentLimits, policy::RequestContext};
use secrecy::SecretString;
use std::{
    num::{NonZeroU32, NonZeroUsize},
    sync::Arc,
    time::Instant,
};
pub fn request_until(cancel: &Cancellation, deadline: Instant) -> RequestContext<'_> {
    RequestContext::new(
        ContentLimits {
            max_input_bytes: 1048576,
            max_output_bytes: 1048576,
            max_depth: 64,
            max_nodes: 65536,
            max_scalar_bytes: 65536,
            max_collection_entries: 65536,
        },
        cancel,
        deadline,
    )
    .unwrap()
}
pub fn read_limits() -> MemoryStoreReadLimits {
    MemoryStoreReadLimits {
        max_query_bytes: NonZeroUsize::new(4 * 1024 * 1024).unwrap(),
        batch_rows: NonZeroU32::new(16).unwrap(),
    }
}
pub fn write_limits() -> MemoryStoreWriteLimits {
    MemoryStoreWriteLimits {
        max_input_bytes: NonZeroUsize::new(1024 * 1024).unwrap(),
        max_row_bytes: NonZeroUsize::new(2 * 1024 * 1024).unwrap(),
        read: read_limits(),
    }
}
pub struct Fixture {
    pub installation: PublicationScope,
    pub project: PublicationScope,
    pub version: VersionContext,
    runtime: Arc<RuntimeKeyOwner>,
    _temp: tempfile::TempDir,
}
impl Fixture {
    pub fn runtime(&self) -> &RuntimeKeyOwner {
        &self.runtime
    }
    pub fn new(ctx: &RequestContext<'_>, version: &str) -> Self {
        Self::new_for(ctx, version, "01KSH1CRFFG8Z74B5ZS78WW808")
    }
    pub fn new_for(ctx: &RequestContext<'_>, version: &str, project_id: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join("project");
        std::fs::create_dir(&home).unwrap();
        std::fs::create_dir(&root).unwrap();
        let install =
            InstallationPaths::resolve(Brand::default(), &root, Some(&home), None).unwrap();
        graphit_fs::create_private_directory(install.root()).unwrap();
        let runtime =
            Arc::new(RuntimeKeyOwner::start(install.root().to_owned(), ctx.snapshot()).unwrap());
        let paths = ProjectPaths::at(&root, &install).unwrap();
        let installation = PublicationScope::installation(
            &install,
            InstallationId::new("native-memory-test").unwrap(),
            [root.clone()],
        )
        .unwrap();
        let project = PublicationScope::project(&paths, project_id.parse().unwrap()).unwrap();
        let version = VersionContext::select(&paths, Checkout::NonGit, version, None, "").unwrap();
        Self {
            installation,
            project,
            version,
            runtime,
            _temp: temp,
        }
    }
    pub fn selection(&self) -> ProjectSelection<'_> {
        ProjectSelection {
            scope: &self.project,
            version: &self.version,
        }
    }
    /// An issuer whose active Local profile embeds on the CPU, and its store.
    pub fn issuer(&self) -> (RoleIssuer, Arc<store::AuthStore>) {
        let store = Arc::new(
            store::AuthStore::new(self.installation.owner_root(), ProfileLimits::default())
                .unwrap(),
        );
        let result = store
            .mutate(|doc| {
                doc.add_provider(
                    "service".into(),
                    ProviderConfig {
                        kind: ProviderKind::Local {
                            allow_aws_credential_chain: false,
                            broker: None,
                        },
                        embedding: AiService::Local(LocalExecution {
                            device: LocalDevice::Cpu,
                            device_id: 0,
                        }),
                        rerank: AiService::Disabled,
                        s3: S3Location {
                            bucket: None,
                            region: None,
                            endpoint: None,
                            prefix: None,
                            source: S3Source::LocalCredentials,
                        },
                    },
                    1,
                )?;
                doc.replace_profile_data(profile("fixture"), 1)?;
                doc.activate("fixture")
            })
            .unwrap();
        assert_eq!(result, AuthPublicationEffect::Applied);
        let policy = AuthPolicy {
            runtime: vec![Permission::Read(Module::Memory), Permission::WriteMemory],
            ..AuthPolicy::default()
        };
        let issuer = RoleIssuer::new(
            &self.installation,
            Arc::clone(&self.runtime),
            Arc::clone(&store),
            policy,
        )
        .unwrap();
        (issuer, store)
    }
    /// The installation owner acting in this fixture's project.
    pub fn principal(&self, issuer: &RoleIssuer) -> Principal {
        issuer
            .installation_principal()
            .with_project(self.selection())
            .unwrap()
    }
    /// The installation owner's Embedding service.
    #[allow(dead_code, reason = "shared fixture")]
    pub fn embedding(&self, issuer: &RoleIssuer) -> Service {
        issuer
            .service(&issuer.installation_principal(), ServicePurpose::Embedding)
            .unwrap()
    }
}

fn profile(username: &str) -> ProfileData {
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

use crate::model_service_revocation as service_revocation;
#[allow(dead_code, reason = "shared fixture")]
pub fn revoke_service(store: &store::AuthStore) {
    service_revocation::revoke_service(store);
}

/// Local SDK execution used by provider-neutral Memory orchestration tests.
/// Connection futures and their fault injection remain owned by each scenario.
pub struct LocalInference<'a> {
    pub client: &'a super::model_api::ModelServiceClient,
    pub service: &'a Service,
    pub original: &'a SnapshotContext,
    pub runtime: &'a RuntimeKeyOwner,
    pub expected: &'a super::model_api::ExpectedModel,
}
impl LocalInference<'_> {
    pub fn identity(&self) -> super::memory_api::MemoryEmbeddingIdentity {
        super::memory_api::MemoryEmbeddingIdentity::new(
            self.expected.vector_id(),
            u32::try_from(self.expected.dimensions().unwrap())
                .ok()
                .and_then(NonZeroU32::new)
                .unwrap(),
            super::memory_api::MEMORY_DOCUMENT_RECIPE.into(),
        )
        .unwrap()
    }
    pub fn limits(&self) -> super::model_api::RpcLimits {
        let mut limits = self.client.limits();
        if self.expected.embedding_is_scalar() {
            limits.max_texts = 1;
        }
        limits
    }
    pub async fn infer<S, F>(
        &self,
        operation: super::model_api::EmbedOperation,
        connect: F,
    ) -> Result<Vec<Vec<f32>>, super::model_api::ModelServiceError>
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
        F: std::future::Future<Output = std::io::Result<S>>,
    {
        self.client
            .embed(
                self.service,
                self.original,
                self.runtime,
                self.expected,
                operation,
                connect,
            )
            .await
            .map(|output| output.vectors)
    }
}
