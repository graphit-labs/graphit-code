//! USER test writes use a real signed incoming MCP token and its principal.
pub(crate) use super::memory_fixture::Seed;
use super::*;
pub(crate) use crate::task_server::tests::BROKER_MCP_RESOURCE as RESOURCE;
use graphit_auth::{
    Principal,
    broker::{BrokerRequestContext, BrokerVerifier},
    profile::{AiService, BrokerService, ProviderConfig, ProviderKind, S3Location, S3Source},
    profile_manager::NativeProfileManager,
};
use graphit_core::artifact_store::UserIdentity;
use graphit_records::{
    memory_store::{Memory, MemoryStoreWriteLimits},
    user_memory_store::NativeUserMemoryStore,
};

/// The installation's one Broker provider, `broker`, with the MCP resource Incoming users'
/// tokens name; the Web fixture has usually configured it already.
pub(crate) fn provider(server: &TaskServer, runtime: &str, endpoint: &str) -> u64 {
    let cancel = Cancellation::default();
    let original = RequestContext::new(
        server.0.policy.content,
        &cancel,
        Instant::now() + Duration::from_secs(60),
    )
    .unwrap();
    let issuer = server.0.auth.issuer();
    let parent = issuer.authenticate_runtime(runtime).unwrap();
    let manager = NativeProfileManager::new(issuer, &parent, &original).unwrap();
    if let Some(existing) = manager
        .snapshot()
        .unwrap()
        .providers()
        .find(|p| p.name() == "broker")
        .map(|p| (p.revision(), p.config().clone()))
    {
        assert!(matches!(
            &existing.1.kind,
            ProviderKind::Broker(service)
                if service.endpoint == endpoint && service.mcp_resource.as_deref() == Some(RESOURCE)
        ));
        return existing.0;
    }
    let publication = manager
        .add_provider(
            "broker".into(),
            ProviderConfig {
                kind: ProviderKind::Broker(BrokerService {
                    endpoint: endpoint.into(),
                    mcp_resource: Some(RESOURCE.into()),
                    allow_anonymous: false,
                }),
                embedding: AiService::Disabled,
                rerank: AiService::Disabled,
                s3: S3Location {
                    bucket: None,
                    region: None,
                    endpoint: None,
                    prefix: None,
                    source: S3Source::BrokerScope,
                },
            },
            1,
        )
        .unwrap();
    assert_eq!(
        publication,
        graphit_auth::store::AuthPublicationEffect::Applied
    );
    let snapshot = manager.snapshot().unwrap();
    snapshot
        .providers()
        .find(|p| p.name() == "broker")
        .unwrap()
        .revision()
}

/// The Incoming USER principal of a `broker` provider token.
async fn user(
    server: &TaskServer,
    verifier: &BrokerVerifier,
    token: &str,
    original: &RequestContext<'_>,
) -> Principal {
    let identity = verifier
        .verify(token, BrokerRequestContext::new(original.snapshot()))
        .await
        .unwrap();
    server
        .0
        .auth
        .issuer()
        .incoming_principal(identity, verifier, "broker")
        .unwrap()
}

pub(crate) async fn seed(
    server: &TaskServer,
    verifier: &BrokerVerifier,
    token: &str,
    operation: Seed,
) -> Memory {
    let cancel = Cancellation::default();
    let original = RequestContext::new(
        server.0.policy.content,
        &cancel,
        Instant::now() + Duration::from_secs(60),
    )
    .unwrap();
    let admission = user(server, verifier, token, &original).await;
    let limits = MemoryStoreWriteLimits {
        read: crate::foreground_memory::limits(&server.0.policy).unwrap(),
        max_input_bytes: std::num::NonZeroUsize::new(server.0.policy.content.max_input_bytes)
            .unwrap(),
        max_row_bytes: std::num::NonZeroUsize::new(server.0.policy.content.max_output_bytes)
            .unwrap(),
    };
    match operation {
        Seed::Create(input) => {
            NativeUserMemoryStore::create(original.snapshot(), &admission, input, limits)
                .await
                .unwrap()
        }
        Seed::Update(id, input) => {
            NativeUserMemoryStore::update(original.snapshot(), &admission, id, input, limits)
                .await
                .unwrap()
        }
        Seed::Delete(id) => {
            NativeUserMemoryStore::delete(original.snapshot(), &admission, id, limits)
                .await
                .unwrap()
        }
    }
}

/// Seeds embeddings using genuine USER admissions and the already running CPU model.
pub(crate) async fn index_for_search(
    server: &TaskServer,
    verifier: &BrokerVerifier,
    token: &str,
    resources: &crate::foreground_memory_jobs::MemoryJobResources,
) {
    let cancel = Cancellation::default();
    let original = RequestContext::new(
        server.0.policy.content,
        &cancel,
        Instant::now() + Duration::from_secs(60),
    )
    .unwrap();
    let admission = user(server, verifier, token, &original).await;
    let limits = MemoryStoreWriteLimits {
        read: crate::foreground_memory::limits(&server.0.policy).unwrap(),
        max_input_bytes: std::num::NonZeroUsize::new(server.0.policy.content.max_input_bytes)
            .unwrap(),
        max_row_bytes: std::num::NonZeroUsize::new(server.0.policy.content.max_output_bytes)
            .unwrap(),
    };

    let read = &admission;
    let issuer = resources.auth.issuer();
    let lease = issuer
        .service(
            &issuer.installation_principal(),
            graphit_auth::ServicePurpose::Embedding,
        )
        .unwrap();
    let local = resources
        .local
        .as_ref()
        .expect("already running local USER memory model");
    let identity = graphit_records::memory_store::MemoryEmbeddingIdentity::new(
        local.expected.vector_id(),
        std::num::NonZeroU32::new(u32::try_from(local.expected.dimensions().unwrap()).unwrap())
            .unwrap(),
        graphit_records::memory_store::MEMORY_DOCUMENT_RECIPE.into(),
    )
    .unwrap();
    let graphit_records::user_memory_store::UserMemoryEmbeddingCorpusRead::Published(mut corpus) =
        NativeUserMemoryStore::capture_embeddings(original.snapshot(), read, identity, limits.read)
            .await
            .unwrap()
    else {
        panic!("genuine seeded USER corpus")
    };
    while let Some(documents) = corpus
        .next_documents(original.snapshot(), read)
        .await
        .unwrap()
    {
        let (mut attachments, texts): (Vec<_>, Vec<_>) = documents
            .into_iter()
            .map(|document| {
                let attachment = graphit_records::memory_store::MemoryEmbeddingAttachment {
                    memory_id: document.memory_id(),
                    revision: std::num::NonZeroU64::new(document.revision()).unwrap(),
                    input_fingerprint: *document.fingerprint(),
                    vector: Vec::new(),
                };
                (attachment, document.into_text())
            })
            .unzip();
        let vectors = local
            .client
            .embed(
                &lease,
                original.snapshot(),
                resources.auth.runtime(),
                &local.expected,
                graphit_daemon::model_service::EmbedOperation {
                    input: graphit_daemon::model_service::EmbedInput::Document,
                    texts,
                    deadline: original.snapshot().required_deadline().unwrap(),
                },
                tokio::net::TcpStream::connect(local.address),
            )
            .await
            .unwrap();
        assert_eq!(vectors.vectors.len(), attachments.len());
        for (attachment, vector) in attachments.iter_mut().zip(vectors.vectors) {
            attachment.vector = vector;
        }
        NativeUserMemoryStore::attach_embeddings(
            original.snapshot(),
            &admission,
            &corpus,
            attachments,
            limits,
        )
        .await
        .unwrap();
    }
}

pub(crate) fn with_limits(server: &TaskServer, output: usize) -> TaskServer {
    let snapshot = server
        .record_snapshot()
        .unwrap_or_else(|_| panic!("live metadata fixture"));
    let mut policy = server.0.policy.clone();
    policy.content.max_output_bytes = output;
    TaskServer::new(
        Arc::clone(&server.0.auth),
        Arc::clone(&snapshot.projects),
        snapshot.current.expect("active fixture"),
        policy,
        CancellationToken::new(),
    )
    .unwrap()
}

pub(crate) fn stop(server: &TaskServer) {
    server.0.stop.cancel();
}

pub(crate) fn user_runtime(server: &TaskServer, issuer: &str, subject: &str) -> std::path::PathBuf {
    let identity = UserIdentity::new(issuer.into(), subject.into()).unwrap();
    server
        .0
        .auth
        .installation()
        .owner_root()
        .join("users")
        .join(identity.namespace_key())
        .join("runtime")
}
pub(crate) fn corrupt(server: &TaskServer, issuer: &str, subject: &str) {
    let versions = user_runtime(server, issuer, subject).join("memory/index.lance/_versions");
    super::memory_fixture::corrupt_lance_manifests(&versions);
}
