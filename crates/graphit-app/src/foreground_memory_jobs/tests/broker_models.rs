//! Model routing through the real foreground resources: under a Broker provider every
//! embedding and rerank call reaches the Broker's model routes, and the local model server is
//! neither started nor contacted even when one is listening; under a local provider the local
//! model server serves them.
use super::*;
use crate::foreground_memory_jobs::{MemoryJobResources, OwnedLocalEmbedding};
use crate::rerank_test_http as wire;
use graphit_auth::{ServiceBinding, ServicePurpose};
use graphit_daemon::{
    model_service::{EmbedOperation, MemoryEmbeddingIndexRead},
    supervisor::ProjectContext,
};
use graphit_records::{
    answer_store::{NativeAnswerStore, NewAnswer, model::AnswerOrigin},
    corpus::Corpus,
};
use std::net::TcpListener as StdTcpListener;

fn write_limits(foreground: &ForegroundSource) -> MemoryStoreWriteLimits {
    let content = foreground.policy.content();
    MemoryStoreWriteLimits {
        read: read_limits(foreground),
        max_input_bytes: NonZeroUsize::new(content.max_input_bytes).unwrap(),
        max_row_bytes: NonZeroUsize::new(content.max_input_bytes).unwrap(),
    }
}

/// The Broker's `space_id` for its embedding space.
const SPACE: &str = "9764a330bf9106bd5ac7911874dad4430bd01fbdc24914a76757ff61bf9abae3";

/// A port where a local model server listens; a Broker call must never connect to it.
fn listening_model_server() -> StdTcpListener {
    let listener = StdTcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    listener
}

fn discovery(origin: &str) -> serde_json::Value {
    json!({"issuer":origin,
        "authorization_endpoint":format!("{origin}/authorize"),"token_endpoint":format!("{origin}/token"),
        "jwks_uri":format!("{origin}/jwks"),"scopes_supported":["openid"],
        "grant_types_supported":["authorization_code","refresh_token"],
        "code_challenge_methods_supported":["S256"],"token_endpoint_auth_methods_supported":["none"],
        "id_token_signing_alg_values_supported":["EdDSA"],
        "graphit":{"client_id":"fixture-client","audience":"fixture-api","redirect_path":"/callback",
            "resources":[],"services":{"storage":false,
                "embeddings":{"model":"broker-embedding","space_id":SPACE,"dimensions":4,
                    "max_batch":8,"max_input_bytes":4096},
                "rerank":{"model":"broker-rerank","max_documents":8}}}})
}

fn jwks() -> serde_json::Value {
    use aws_lc_rs::{
        rand::SystemRandom,
        signature::{Ed25519KeyPair, KeyPair},
    };
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
    let key = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    json!({"keys":[{"kty":"OKP","crv":"Ed25519","kid":"fixture-key","alg":"EdDSA","use":"sig",
        "key_ops":["verify"],"x":URL_SAFE_NO_PAD.encode(key.public_key().as_ref())}]})
}

#[tokio::test]
async fn broker_provider_serves_memory_embeddings_and_rerank_never_the_local_model_server() {
    let local_server = listening_model_server();
    let mut fixture = Fixture::with_ai_services(AiService::Disabled, AiService::Disabled);
    fixture.projects.truncate(1);
    let cancel = Cancellation::default();
    let deadline = Instant::now() + Duration::from_secs(120);
    let http = wire::fixture_with_origin_and_barriers(
        |origin| {
            let vector = || {
                wire::reply(json!({"object":"list","model":"broker-embedding",
                    "data":[{"object":"embedding","index":0,"embedding":[1.,0.,0.,0.]}]}))
            };
            let space = vec![("x-graphit-space-id".to_owned(), SPACE.to_owned())];
            (
                vec![
                    wire::reply(discovery(origin)),
                    wire::reply(jwks()),
                    vector(),
                    vector(),
                    wire::reply(json!({"model":"broker-rerank","results":[
                        {"index":1,"relevance_score":0.9},{"index":0,"relevance_score":0.1}]})),
                ],
                vec![Vec::new(), Vec::new(), space.clone(), space, Vec::new()],
            )
        },
        Vec::new(),
        Some(deadline),
    )
    .await;
    // Memories written before signing in to the Broker.
    let memories = fixture.seed_memories().await;
    fixture.activate_broker(&http.origin);
    let request = fixture
        .policy
        .request_context(Instant::now(), &cancel)
        .unwrap();
    let provider = active_provider(&fixture.installation, &fixture.config, &request)
        .unwrap()
        .unwrap();
    assert!(matches!(provider.config().kind, ProviderKind::Broker(_)));
    let foreground = ForegroundSource::start_with_inventory(
        &fixture.installation,
        &fixture.inputs(),
        0,
        &fixture.config,
        NativeBinding::KiroV3,
        &request,
        Some(&provider),
    )
    .unwrap();
    let modules = foreground
        .server
        .as_ref()
        .unwrap()
        .project_modules(&request)
        .unwrap();
    let mut jobs = foreground
        .create_memory_jobs(
            &fixture.installation,
            &fixture.config,
            Some(&provider),
            &request,
            &modules,
        )
        .unwrap()
        .unwrap();
    let resources = jobs
        .start(
            &fixture.installation,
            Vec::new(),
            NativeBinding::KiroV3,
            &request,
        )
        .await
        .unwrap()
        .unwrap();
    // Under a Broker the local model server is never started.
    assert!(resources.local.is_none());
    assert!(jobs.child.is_none());
    // Even with a local model server listening and wired in, nothing reaches it.
    let mut resources = Arc::into_inner(resources).unwrap();
    let bundle = model_fixture::Fixture::metadata(model_api::TaskKind::Embedding);
    let expected = model_api::ExpectedModel::new(
        &bundle.config(&[crate::models::DEFAULT_SLOT]),
        crate::models::DEFAULT_SLOT,
        "company",
    )
    .unwrap();
    resources.local = Some(OwnedLocalEmbedding {
        client: Arc::new(ModelServiceClient::new(resources.rpc).unwrap()),
        expected: Arc::new(expected),
        address: local_server.local_addr().unwrap(),
    });

    let caller = foreground.auth.issuer().installation_principal();
    for purpose in [ServicePurpose::Embedding, ServicePurpose::Rerank] {
        let service = foreground.auth.issuer().service(&caller, purpose).unwrap();
        assert!(matches!(service.binding(), ServiceBinding::Broker { .. }));
    }
    // Index-time vectors record the Broker's space, the same one queries must match.
    let metadata = resources.metadata(&request).await.unwrap();
    assert_eq!(metadata.model, "broker-embedding");
    assert_eq!(metadata.revision, SPACE);
    assert_eq!(hex::encode(metadata.vector_id), SPACE);
    assert_eq!(metadata.dimensions, 4);
    assert_eq!(metadata.local_generation, None);
    let (project, id, version) = &foreground.projects.as_ref().unwrap()[0];
    let context = ProjectContext {
        id: *id,
        version: version.clone(),
    };
    assert!(matches!(
        resources
            .index(project, &context, Corpus::Memory, &cancel)
            .await
            .unwrap(),
        MemoryEmbeddingIndexRead::Complete { .. }
    ));
    let captured = PublicationScope::project(project, *id).unwrap();
    let read = caller
        .with_project(ProjectSelection {
            scope: &captured,
            version,
        })
        .unwrap();
    let identity =
        MemoryJobResources::memory_identity(&metadata, graphit_records::corpus::Corpus::Memory)
            .unwrap();
    let model =
        MemoryEmbeddingModel::new(request.snapshot(), identity, Duration::from_secs(30)).unwrap();
    let found = model
        .query(
            &read,
            "Paris capital".into(),
            MemorySemanticSearchOptions {
                filter: MemoryListFilter::default(),
                include_deleted_history: false,
                top_k: NonZeroUsize::new(1).unwrap(),
            },
            read_limits(&foreground),
            |operation: EmbedOperation| {
                let resources = &resources;
                let metadata = &metadata;
                let original = request.snapshot();
                async move { resources.embed_batch(original, metadata, operation).await }
            },
        )
        .await
        .unwrap();
    let MemorySemanticSearchRead::Published { hits, .. } = found else {
        panic!("the Broker vector must query the published corpus")
    };
    assert_eq!(hits[0].current.id, memories[0].id);

    let rerank = foreground
        .auth
        .issuer()
        .service(&caller, ServicePurpose::Rerank)
        .unwrap();
    let ranked = crate::search_rerank::run(
        request.snapshot(),
        &rerank,
        None,
        &fixture.config,
        &fixture.policy,
        Some(&resources.brokers),
        "Paris capital",
        &["first", "second"],
    )
    .await
    .unwrap();
    assert_eq!(ranked.order, [1, 0]);

    let requests = http.server.await.unwrap();
    assert_eq!(
        requests.len(),
        5,
        "discovery is reused; one call per model use"
    );
    assert!(
        requests[0]
            .head
            .starts_with("GET /.well-known/openid-configuration HTTP/1.1")
    );
    assert!(requests[1].head.starts_with("GET /jwks HTTP/1.1"));
    for (request, input_type) in requests[2..4].iter().zip(["document", "query"]) {
        assert!(request.head.starts_with("POST /v1/embeddings HTTP/1.1"));
        assert!(request.head.contains("Bearer fixture-broker-access"));
        assert_eq!(request.body["input_type"], input_type);
    }
    assert_eq!(requests[3].body["input"], json!(["Paris capital"]));
    assert!(requests[4].head.starts_with("POST /v1/rerank HTTP/1.1"));
    assert!(requests[4].head.contains("Bearer fixture-broker-access"));
    assert_eq!(requests[4].body["query"], "Paris capital");
    assert_eq!(
        local_server.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock,
        "no call may reach the local model server under a Broker"
    );
    assert!(jobs.child.is_none());
    assert!(
        ConfigStore::global(&fixture.installation)
            .unwrap()
            .load()
            .unwrap()
            .get::<model_api::ModelSettings>(&ConfigKey::new("daemon.models").unwrap())
            .unwrap()
            .is_none(),
        "nothing is provisioned for local models under a Broker"
    );
    jobs.shutdown().await.unwrap();
    foreground.shutdown().await.unwrap();
}

#[tokio::test]
async fn local_provider_serves_memory_embeddings_from_the_local_model_server() {
    let mut fixture = Fixture::new();
    fixture.projects.truncate(1);
    let cancel = Cancellation::default();
    let request = fixture
        .policy
        .request_context(Instant::now(), &cancel)
        .unwrap();
    let memories = fixture.seed_memories().await;
    let provider = active_provider(&fixture.installation, &fixture.config, &request)
        .unwrap()
        .unwrap();
    let foreground = ForegroundSource::start_with_inventory(
        &fixture.installation,
        &fixture.inputs(),
        0,
        &fixture.config,
        NativeBinding::KiroV3,
        &request,
        Some(&provider),
    )
    .unwrap();
    let caller = foreground.auth.issuer().installation_principal();
    let service = foreground
        .auth
        .issuer()
        .service(&caller, ServicePurpose::Embedding)
        .unwrap();
    assert!(matches!(
        service.binding(),
        ServiceBinding::Local {
            purpose: ServicePurpose::Embedding,
            ..
        }
    ));
    // No HTTP client: a local provider has no remote model endpoint to call.
    let mut resources = MemoryJobResources::remote(
        Arc::clone(&foreground.auth),
        None,
        crate::foreground_memory_jobs::test_broker_cache(&foreground.policy),
        foreground.policy.clone(),
        NativeBinding::KiroV3,
    )
    .unwrap();
    let bundle = model_fixture::Fixture::metadata(model_api::TaskKind::Embedding);
    let expected = model_api::ExpectedModel::new(
        &bundle.config(&[crate::models::DEFAULT_SLOT]),
        crate::models::DEFAULT_SLOT,
        "cpu",
    )
    .unwrap();
    let mut peer = model_peer::ModelPeer::bind(&mut resources, expected).await;
    let metadata = resources.metadata(&request).await.unwrap();
    assert_eq!(
        metadata.vector_id,
        resources.local.as_ref().unwrap().expected.vector_id()
    );
    let (project, id, version) = &foreground.projects.as_ref().unwrap()[0];
    let context = ProjectContext {
        id: *id,
        version: version.clone(),
    };
    assert!(matches!(
        resources
            .index(project, &context, Corpus::Memory, &cancel)
            .await
            .unwrap(),
        MemoryEmbeddingIndexRead::Complete { .. }
    ));
    // Shared Answers are a corpus of their own: none yet, then one embedded in their space.
    assert!(matches!(
        resources
            .index(project, &context, Corpus::Answer, &cancel)
            .await
            .unwrap(),
        MemoryEmbeddingIndexRead::NoCorpus
    ));
    let captured = PublicationScope::project(project, *id).unwrap();
    let write = caller
        .with_project(ProjectSelection {
            scope: &captured,
            version,
        })
        .unwrap();
    let saved = NativeAnswerStore::create(
        request.snapshot(),
        &write,
        NewAnswer {
            question: "What is the capital of France?".into(),
            document: "Paris.".into(),
            title: None,
            origin: AnswerOrigin::Cli,
            references: None,
        },
        write_limits(&foreground),
    )
    .await
    .unwrap();
    let MemoryEmbeddingIndexRead::Complete {
        last_attachment: Some(_),
        ..
    } = resources
        .index(project, &context, Corpus::Answer, &cancel)
        .await
        .unwrap()
    else {
        panic!("the Answer was embedded")
    };
    let answer_query = resources
        .embed(
            &service,
            &metadata,
            EmbedOperation {
                input: EmbedInput::Query,
                texts: vec![saved.question.clone()],
                deadline: request.snapshot().required_deadline().unwrap(),
            },
        )
        .await
        .unwrap();
    let found = NativeAnswerStore::search_semantic(
        request.snapshot(),
        &write,
        MemoryJobResources::memory_identity(&metadata, Corpus::Answer).unwrap(),
        &answer_query.vectors[0],
        NonZeroUsize::new(5).unwrap(),
        read_limits(&foreground),
    )
    .await
    .unwrap();
    assert!(found.semantic_unavailable.is_none());
    assert_eq!(
        found
            .hits
            .iter()
            .map(|hit| hit.answer.id)
            .collect::<Vec<_>>(),
        [saved.id]
    );
    // Memory's vectors never index the Answer.
    let memory_hits = MemoryEmbeddingModel::new(
        request.snapshot(),
        MemoryJobResources::memory_identity(&metadata, Corpus::Memory).unwrap(),
        Duration::from_secs(30),
    )
    .unwrap()
    .query(
        &write,
        saved.question.clone(),
        MemorySemanticSearchOptions {
            filter: MemoryListFilter::default(),
            include_deleted_history: false,
            top_k: NonZeroUsize::new(5).unwrap(),
        },
        read_limits(&foreground),
        |operation: EmbedOperation| {
            let resources = &resources;
            let metadata = &metadata;
            let original = request.snapshot();
            async move { resources.embed_batch(original, metadata, operation).await }
        },
    )
    .await
    .unwrap();
    let MemorySemanticSearchRead::Published { hits, .. } = memory_hits else {
        panic!("Memory corpus")
    };
    assert!(hits.iter().all(|hit| hit.current.id != saved.id));
    assert_eq!(hits[0].current.id, memories[0].id);
    let query = resources
        .embed(
            &service,
            &metadata,
            EmbedOperation {
                input: EmbedInput::Query,
                texts: vec![memories[0].title.clone()],
                deadline: request.snapshot().required_deadline().unwrap(),
            },
        )
        .await
        .unwrap();
    // The local model server answered: its generation is observed on the result.
    assert_eq!(query.metadata.local_generation, Some(1));
    peer.shutdown().await.unwrap();
    foreground.shutdown().await.unwrap();
}

/// Signing in to a Broker after indexing locally: the local vectors are in another space, so
/// the next pass re-embeds every Memory through the Broker (never the local model server), and
/// search in the Broker's space is complete afterwards. A second pass in the same space sends
/// nothing: compatible vectors are kept.
#[tokio::test]
async fn sign_in_to_a_broker_reembeds_local_vectors_through_the_broker() {
    use graphit_core::embedding_coverage::EmbeddingCoverage;
    let mut fixture = Fixture::new();
    fixture.projects.truncate(1);
    let cancel = Cancellation::default();
    let request = fixture
        .policy
        .request_context(Instant::now(), &cancel)
        .unwrap();
    let memories = fixture.seed_memories().await;

    // 1. Local provider: index with the local model server.
    let provider = active_provider(&fixture.installation, &fixture.config, &request)
        .unwrap()
        .unwrap();
    let foreground = ForegroundSource::start_with_inventory(
        &fixture.installation,
        &fixture.inputs(),
        0,
        &fixture.config,
        NativeBinding::KiroV3,
        &request,
        Some(&provider),
    )
    .unwrap();
    let mut local = MemoryJobResources::remote(
        Arc::clone(&foreground.auth),
        None,
        crate::foreground_memory_jobs::test_broker_cache(&foreground.policy),
        foreground.policy.clone(),
        NativeBinding::KiroV3,
    )
    .unwrap();
    let bundle = model_fixture::Fixture::metadata(model_api::TaskKind::Embedding);
    let expected = model_api::ExpectedModel::new(
        &bundle.config(&[crate::models::DEFAULT_SLOT]),
        crate::models::DEFAULT_SLOT,
        "cpu",
    )
    .unwrap();
    let mut peer = model_peer::ModelPeer::bind(&mut local, expected).await;
    let local_space = local.metadata(&request).await.unwrap();
    let (project, id, version) = foreground.projects.as_ref().unwrap()[0].clone();
    let context = ProjectContext {
        id,
        version: version.clone(),
    };
    assert!(matches!(
        local
            .index(&project, &context, Corpus::Memory, &cancel)
            .await
            .unwrap(),
        MemoryEmbeddingIndexRead::Complete { .. }
    ));
    let captured = PublicationScope::project(&project, id).unwrap();
    let caller = foreground.auth.issuer().installation_principal();
    let read = caller
        .with_project(ProjectSelection {
            scope: &captured,
            version: &version,
        })
        .unwrap();
    let coverage = |space| {
        let read = read.clone();
        let foreground = &foreground;
        let request = &request;
        async move {
            NativeMemoryStore::embedding_coverage(
                request.snapshot(),
                &read,
                MemoryJobResources::memory_identity(space, graphit_records::corpus::Corpus::Memory)
                    .unwrap(),
                read_limits(foreground),
            )
            .await
            .unwrap()
            .unwrap()
        }
    };
    assert_eq!(
        coverage(&local_space).await,
        EmbeddingCoverage::new(memories.len() as u64, memories.len() as u64)
    );
    peer.shutdown().await.unwrap();
    // The local resources share the first daemon's auth owner; release it before restarting.
    drop(local);
    foreground.shutdown().await.unwrap();

    // 2. Sign in to the Broker: its space differs from the local one.
    let documents = memories.len();
    let http = wire::fixture_with_origin_and_barriers(
        move |origin| {
            let vector = || {
                wire::reply(json!({"object":"list","model":"broker-embedding",
                    "data":[{"object":"embedding","index":0,"embedding":[0.,1.,0.,0.]}]}))
            };
            let space = vec![("x-graphit-space-id".to_owned(), SPACE.to_owned())];
            let mut replies = vec![wire::reply(discovery(origin)), wire::reply(jwks())];
            let mut headers = vec![Vec::new(), Vec::new()];
            for _ in 0..documents {
                replies.push(vector());
                headers.push(space.clone());
            }
            (replies, headers)
        },
        Vec::new(),
        Some(Instant::now() + Duration::from_secs(120)),
    )
    .await;
    fixture.activate_broker(&http.origin);
    let provider = active_provider(&fixture.installation, &fixture.config, &request)
        .unwrap()
        .unwrap();
    let foreground = ForegroundSource::start_with_inventory(
        &fixture.installation,
        &fixture.inputs(),
        0,
        &fixture.config,
        NativeBinding::KiroV3,
        &request,
        Some(&provider),
    )
    .unwrap();
    let modules = foreground
        .server
        .as_ref()
        .unwrap()
        .project_modules(&request)
        .unwrap();
    let mut jobs = foreground
        .create_memory_jobs(
            &fixture.installation,
            &fixture.config,
            Some(&provider),
            &request,
            &modules,
        )
        .unwrap()
        .unwrap();
    let resources = jobs
        .start(
            &fixture.installation,
            Vec::new(),
            NativeBinding::KiroV3,
            &request,
        )
        .await
        .unwrap()
        .unwrap();
    assert!(resources.local.is_none(), "no local model under a Broker");
    let broker_space = resources.metadata(&request).await.unwrap();
    assert_ne!(broker_space.vector_id, local_space.vector_id);
    let caller = foreground.auth.issuer().installation_principal();
    let read = caller
        .with_project(ProjectSelection {
            scope: &captured,
            version: &version,
        })
        .unwrap();
    let coverage = |space| {
        let read = read.clone();
        let foreground = &foreground;
        let request = &request;
        async move {
            NativeMemoryStore::embedding_coverage(
                request.snapshot(),
                &read,
                MemoryJobResources::memory_identity(space, graphit_records::corpus::Corpus::Memory)
                    .unwrap(),
                read_limits(foreground),
            )
            .await
            .unwrap()
            .unwrap()
        }
    };
    // Invalidated: none of the local vectors counts in the Broker's space.
    assert_eq!(
        coverage(&broker_space).await,
        EmbeddingCoverage::new(0, documents as u64)
    );
    let context = ProjectContext {
        id,
        version: version.clone(),
    };
    assert!(matches!(
        resources
            .index(&project, &context, Corpus::Memory, &cancel)
            .await
            .unwrap(),
        MemoryEmbeddingIndexRead::Complete { .. }
    ));
    // Re-embedded through the Broker: complete in its space.
    assert_eq!(
        coverage(&broker_space).await,
        EmbeddingCoverage::new(documents as u64, documents as u64)
    );
    // The same space again: compatible vectors are kept and nothing is sent.
    assert!(matches!(
        resources
            .index(&project, &context, Corpus::Memory, &cancel)
            .await
            .unwrap(),
        MemoryEmbeddingIndexRead::Complete { .. }
    ));
    let requests = http.server.await.unwrap();
    let embeddings: Vec<_> = requests
        .iter()
        .filter(|request| request.head.starts_with("POST /v1/embeddings HTTP/1.1"))
        .collect();
    assert_eq!(
        embeddings.len(),
        documents,
        "one Broker call per re-embedded Memory"
    );
    for request in embeddings {
        assert!(request.head.contains("Bearer fixture-broker-access"));
        assert_eq!(request.body["input_type"], "document");
    }
    jobs.shutdown().await.unwrap();
    foreground.shutdown().await.unwrap();
}
