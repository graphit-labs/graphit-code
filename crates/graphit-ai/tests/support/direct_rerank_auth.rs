//! Real public Auth producers for the Direct AI integration suites.
use graphit_auth::{
    AuthPolicy, ExternalEffect, Permission, RoleIssuer, Service, ServicePurpose,
    profile::{
        AiService, BrokerService, DirectProtocol, LocalCredentials, ProfileCredentials,
        ProfileData, ProfileLimits, ProviderConfig, ProviderKind, S3Location, S3Source, Secret,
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

pub(super) const MCP_KEY: &str = "private-fixture-mcp-key";
pub(super) const EMBEDDING_KEY: &str = "private-fixture-embedding-key";
pub(super) const RERANK_KEY: &str = "private-fixture-rerank-key";
const MODEL: &str = "fixture-native-model";
const EMBEDDING_MODEL: &str = "fixture-embedding-model";
const MODEL_REVISION: &str = "fixture-model-v1";
const EMBEDDING_RECIPE: &str = "fixture-embedding-recipe-v1";
const RERANK_RECIPE: &str = "fixture-rerank-recipe-v1";

pub(super) fn request(cancel: &Cancellation, deadline: Instant) -> RequestContext<'_> {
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

fn profile() -> ProfileData {
    ProfileData {
        name: "fixture".into(),
        provider: "service".into(),
        username: "fixture".into(),
        organization: None,
        teams: vec![],
        credentials: ProfileCredentials::Local(LocalCredentials {
            anonymous: false,
            mcp_key: Some(Secret::new(SecretString::from(MCP_KEY))),
            broker_key: Some(Secret::new(SecretString::from(
                "private-fixture-broker-key",
            ))),
            embedding_api_key: Some(Secret::new(SecretString::from(EMBEDDING_KEY))),
            rerank_api_key: Some(Secret::new(SecretString::from(RERANK_KEY))),
            s3: None,
        }),
    }
}
pub(super) struct EmbeddingConfig<'a> {
    pub(super) protocol: DirectProtocol,
    pub(super) endpoint: &'a str,
    pub(super) model: &'a str,
    pub(super) dimensions: u32,
    pub(super) request_dimensions: Option<u32>,
    pub(super) batch_endpoint: Option<&'a str>,
}
pub(super) struct AuthFixture {
    issuer: RoleIssuer,
    _directory: tempfile::TempDir,
}
impl AuthFixture {
    pub(super) fn new(
        request: &RequestContext<'_>,
        protocol: DirectProtocol,
        endpoint: &str,
    ) -> Self {
        Self::build(
            request,
            Some(protocol),
            Some(DirectProtocol::OpenAi),
            endpoint,
            None,
        )
    }
    pub(super) fn broker(request: &RequestContext<'_>, endpoint: &str) -> Self {
        Self::build(request, None, None, endpoint, None)
    }
    #[allow(
        dead_code,
        reason = "shared fixture constructor used by the embedding integration target"
    )]
    pub(super) fn embedding(
        request: &RequestContext<'_>,
        protocol: DirectProtocol,
        endpoint: &str,
    ) -> Self {
        Self::build(
            request,
            Some(DirectProtocol::Cohere),
            Some(protocol),
            endpoint,
            None,
        )
    }
    #[allow(
        dead_code,
        reason = "shared fixture options are used by the embedding integration target"
    )]
    pub(super) fn embedding_config(
        request: &RequestContext<'_>,
        config: EmbeddingConfig<'_>,
    ) -> Self {
        Self::build(
            request,
            Some(DirectProtocol::Cohere),
            Some(config.protocol),
            config.endpoint,
            Some(&config),
        )
    }
    fn build(
        request: &RequestContext<'_>,
        protocol: Option<DirectProtocol>,
        embedding_protocol: Option<DirectProtocol>,
        endpoint: &str,
        embedding: Option<&EmbeddingConfig<'_>>,
    ) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(directory.path()).unwrap();
        let home = base.join("home");
        let root = base.join("project");
        std::fs::create_dir(&home).unwrap();
        std::fs::create_dir(&root).unwrap();
        let paths = InstallationPaths::resolve(Brand::default(), &root, Some(&home), None).unwrap();
        graphit_fs::create_private_directory(paths.root()).unwrap();
        let runtime =
            Arc::new(RuntimeKeyOwner::start(paths.root().to_owned(), request.snapshot()).unwrap());
        let installation = PublicationScope::installation(
            &paths,
            InstallationId::new("local-installation").unwrap(),
            [root],
        )
        .unwrap();
        let store =
            Arc::new(AuthStore::new(installation.owner_root(), ProfileLimits::default()).unwrap());
        let broker = protocol.is_none().then(|| BrokerService {
            endpoint: endpoint.into(),
            mcp_resource: None,
            allow_anonymous: false,
        });
        let config = ProviderConfig {
            kind: ProviderKind::Local {
                allow_aws_credential_chain: false,
                broker,
            },
            embedding: embedding_protocol.map_or(AiService::Broker, |protocol| AiService::Direct {
                protocol,
                endpoint: endpoint.into(),
                model: embedding
                    .map_or(EMBEDDING_MODEL, |config| config.model)
                    .into(),
                model_revision: MODEL_REVISION.into(),
                recipe: EMBEDDING_RECIPE.into(),
                dimensions: embedding.map_or(3, |config| config.dimensions),
                request_dimensions: embedding.and_then(|config| config.request_dimensions),
                batch_endpoint: embedding
                    .and_then(|config| config.batch_endpoint)
                    .map(str::to_owned),
            }),
            rerank: protocol.map_or(AiService::Broker, |protocol| AiService::Direct {
                protocol,
                endpoint: endpoint.into(),
                model: MODEL.into(),
                model_revision: MODEL_REVISION.into(),
                recipe: RERANK_RECIPE.into(),
                dimensions: 0,
                request_dimensions: None,
                batch_endpoint: None,
            }),
            s3: S3Location {
                bucket: None,
                region: None,
                endpoint: None,
                prefix: None,
                source: S3Source::LocalCredentials,
            },
        };
        let effect = store
            .mutate(|doc| {
                doc.add_provider("service".into(), config, 1)?;
                doc.replace_profile_data(profile(), 1)?;
                doc.activate("fixture")
            })
            .unwrap();
        assert_eq!(effect, AuthPublicationEffect::Applied);
        let issuer = RoleIssuer::new(
            &installation,
            runtime,
            store,
            AuthPolicy {
                local: vec![Permission::External(ExternalEffect::RemoteRequest)],
                ..AuthPolicy::default()
            },
        )
        .unwrap();
        Self {
            issuer,
            _directory: directory,
        }
    }
    /// The service the active Local profile's MCP caller uses for `purpose`.
    pub(super) fn service(&self, purpose: ServicePurpose) -> Service {
        let caller = self.issuer.authenticate_local(MCP_KEY).unwrap();
        self.issuer.service(&caller, purpose).unwrap()
    }
}
