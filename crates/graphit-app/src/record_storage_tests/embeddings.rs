use super::*;
use graphit_daemon::model_service::{MemoryEmbeddingIndexRead, MemoryEmbeddingModel, RpcLimits};
use graphit_records::memory_store::{
    MEMORY_DOCUMENT_RECIPE, MemoryEmbeddingCorpusRead, MemoryEmbeddingIdentity, MemoryListFilter,
    MemorySemanticSearchOptions, MemorySemanticSearchRead, MemoryStoreReadLimits,
    MemoryStoreWriteLimits, NativeMemoryStore,
};
use graphit_records::task_store::TaskLexicalSearchRead;
use std::num::{NonZeroU32, NonZeroUsize};

// Leave room for SDK opens; the inference callback deliberately outlasts STS.
const MEMORY_STS_TTL: Duration = Duration::from_secs(10);
const MEMORY_INFERENCE_DELAY: Duration =
    Duration::from_millis(MEMORY_STS_TTL.as_millis() as u64 + 100);

async fn index_and_query(
    client: &Client,
    broker: &Broker,
    change_during_query: Option<(&Client, &str)>,
) -> (usize, MemorySemanticSearchRead) {
    let policy = &client.server.0.policy;
    let cancel = Cancellation::default();
    // The actual background worker deliberately keeps a continuous corpus request.
    // Storage discovery/STS must still use bounded transport subrequests.
    let request = RequestContext::service(policy.content, &cancel).unwrap();
    let snapshot = client
        .server
        .record_snapshot()
        .unwrap_or_else(|_| panic!("selected project"));
    let (paths, id, version) = &snapshot.projects[0];
    let scope = PublicationScope::project(paths, *id).unwrap();

    let read = client
        .server
        .0
        .auth
        .issuer()
        .authenticate_runtime(&client.raw)
        .unwrap()
        .with_project(ProjectSelection {
            scope: &scope,
            version,
        })
        .unwrap();
    let read_limits = MemoryStoreReadLimits {
        batch_rows: NonZeroU32::new(1).unwrap(),
        max_query_bytes: NonZeroUsize::new(policy.content.max_input_bytes).unwrap(),
    };
    let write_limits = MemoryStoreWriteLimits {
        read: read_limits,
        max_input_bytes: NonZeroUsize::new(policy.content.max_input_bytes).unwrap(),
        max_row_bytes: NonZeroUsize::new(policy.content.max_input_bytes).unwrap(),
    };
    let identity = MemoryEmbeddingIdentity::new(
        [19; 32],
        NonZeroU32::new(2).unwrap(),
        MEMORY_DOCUMENT_RECIPE.into(),
    )
    .unwrap();
    let model = MemoryEmbeddingModel::new(request.snapshot(), identity, policy.timeout).unwrap();
    let mut documents = 0;
    let indexed = model
        .index(
            &read,
            read_limits,
            write_limits,
            RpcLimits::new(65536, 2, 32768, 16).unwrap(),
            |operation| {
                let first_batch = documents == 0;
                documents += operation.texts.len();
                async move {
                    // The issued STS session expires while expensive inference is
                    // in flight. Preserve that calculated batch and renew only IO.
                    if first_batch {
                        tokio::time::sleep(MEMORY_INFERENCE_DELAY).await;
                    }
                    Ok::<_, io::Error>(vec![vec![1.0, 0.0]; operation.texts.len()])
                }
            },
        )
        .await
        .unwrap_or_else(|error| {
            panic!("Memory indexing failed after {documents} inferred documents: {error:?}")
        });
    assert!(matches!(indexed, MemoryEmbeddingIndexRead::Complete { .. }));
    let MemoryEmbeddingCorpusRead::Published(before_query) = NativeMemoryStore::capture_embeddings(
        request.snapshot(),
        &read,
        model.identity().clone(),
        read_limits,
    )
    .await
    .unwrap() else {
        panic!("created remote Memory corpus")
    };
    let query_generation = before_query.generation().clone();
    drop(before_query);
    let calls_after_inference = AtomicUsize::new(0);
    let results = model
        .query(
            &read,
            "shared document".into(),
            MemorySemanticSearchOptions {
                filter: MemoryListFilter::default(),
                include_deleted_history: false,
                top_k: NonZeroUsize::new(10).unwrap(),
            },
            read_limits,
            |operation| {
                let calls_after_inference = &calls_after_inference;
                // The in-flight mutation is a real nested storage consumer.
                // Keep its large debug future out of the generic model's
                // inline state rather than increasing thread stacks.
                Box::pin(async move {
                    assert!(matches!(
                        operation.input,
                        graphit_daemon::model_service::EmbedInput::Query
                    ));
                    if let Some((other, id)) = change_during_query {
                        let updated = other
                            .memory("memory_update", json!({"id":id,"important":true}), 0)
                            .await
                            .unwrap();
                        assert_eq!(updated["revision"], 2);
                    }
                    // Renew transport credentials after inference without
                    // replacing the already captured Lance version with latest.
                    tokio::time::sleep(MEMORY_INFERENCE_DELAY).await;
                    calls_after_inference
                        .store(broker.state.calls.load(Ordering::SeqCst), Ordering::SeqCst);
                    Ok::<_, io::Error>(vec![vec![1.0, 0.0]; operation.texts.len()])
                })
            },
        )
        .await
        .unwrap();
    assert!(
        broker.state.calls.load(Ordering::SeqCst) > calls_after_inference.load(Ordering::SeqCst),
        "expired query credentials must be renewed after inference"
    );
    let MemorySemanticSearchRead::Published {
        generation, hits, ..
    } = &results
    else {
        panic!("remote semantic coverage after query credential renewal")
    };
    assert_eq!(
        generation, &query_generation,
        "credential renewal must preserve the captured project, version, branch and SDK snapshot"
    );
    if let Some((other, id)) = change_during_query {
        let hit = hits
            .iter()
            .find(|hit| hit.current.id.to_string() == id)
            .unwrap();
        assert_eq!(hit.current.revision, 1);
        assert_eq!(hit.matched_revision.get(), 1);
        assert!(!hit.current.attributes.important);
        let latest = other
            .memory("memory_get", json!({"id":id}), 0)
            .await
            .unwrap();
        assert_eq!(latest["native"]["memory"]["revision"], 2);
        assert_eq!(latest["native"]["memory"]["attributes"]["important"], true);
        assert!(
            latest["native"]["generation"]["sdk_version"]
                .as_u64()
                .unwrap()
                > query_generation.sdk_version,
            "the independent write must advance latest without changing the captured query snapshot"
        );
    }
    (documents, results)
}

async fn task_index_and_query(client: &Client) -> (usize, TaskLexicalSearchRead) {
    use graphit_records::task_store::{
        NativeTaskStore, TASK_DOCUMENT_RECIPE, TaskEmbeddingAttachment, TaskEmbeddingCorpusRead,
        TaskEmbeddingIdentity, TaskLexicalQuery, TaskSearchFilter, TaskSearchMode,
    };
    let policy = &client.server.0.policy;
    let cancel = Cancellation::default();
    let request = RequestContext::service(policy.content, &cancel).unwrap();
    let snapshot = client
        .server
        .record_snapshot()
        .unwrap_or_else(|_| panic!("selected project"));
    let (paths, id, version) = &snapshot.projects[0];
    let captured = PublicationScope::project(paths, *id).unwrap();

    let principal = client
        .server
        .0
        .auth
        .issuer()
        .installation_principal()
        .with_project(ProjectSelection {
            scope: &captured,
            version,
        })
        .unwrap();
    let read = principal.clone();
    let write = principal.clone();
    let identity = TaskEmbeddingIdentity::new(
        [23; 32],
        NonZeroU32::new(2).unwrap(),
        TASK_DOCUMENT_RECIPE.into(),
    )
    .unwrap();
    let corpus = NativeTaskStore::capture_embeddings(
        request.snapshot(),
        &read,
        identity.clone(),
        policy.read,
    )
    .await
    .unwrap();
    let TaskEmbeddingCorpusRead::Published(mut corpus) = corpus else {
        panic!("created remote Task corpus")
    };
    let mut processed = 0;
    while let Some(documents) = corpus
        .next_documents(request.snapshot(), &read, NonZeroUsize::new(1).unwrap())
        .await
        .unwrap()
    {
        processed += documents.len();
        let attachments = documents
            .into_iter()
            .map(|document| TaskEmbeddingAttachment {
                document,
                vector: vec![1., 0.],
            })
            .collect();
        let published = NativeTaskStore::attach_embeddings(
            request.snapshot(),
            &write,
            attachments,
            policy.write,
        )
        .await
        .unwrap();
        assert_eq!(published.attached, 1);
    }
    let result = NativeTaskStore::search_semantic(
        request.snapshot(),
        &read,
        identity,
        &[1., 0.],
        TaskLexicalQuery {
            mode: TaskSearchMode::Semantic,
            text: "remote Task meaning".into(),
            filter: TaskSearchFilter::default(),
            page_size: NonZeroUsize::new(8).unwrap(),
            top_k: NonZeroUsize::new(8).unwrap(),
            cursor: None,
        },
        policy.read,
        NonZeroUsize::new(policy.content.max_input_bytes).unwrap(),
    )
    .await
    .unwrap();
    (processed, result)
}

#[tokio::test]
#[ignore = "requires explicit local S3/temporary-STS fixture; no external account"]
async fn background_embedding_consumer_uses_remote_table_and_reuses_published_vectors() {
    let broker = Broker::start(S3Fixture::load()).await;
    let a = Client::new(&broker, None);
    let b = Client::new(&broker, Some(&a));
    // The authoritative remote corpus remains remote even before its first
    // publication; consumers must not create a local module.
    let mut local_roots = Vec::new();
    for client in [&a, &b] {
        let snapshot = client
            .server
            .record_snapshot()
            .unwrap_or_else(|_| panic!("live storage test selection"));
        for (paths, project_id, _) in snapshot.projects.iter() {
            let runtime = paths.project_runtime(*project_id, &[]).unwrap();
            std::fs::create_dir_all(&runtime).unwrap();
            local_roots.push(runtime);
        }
    }
    let search = || json!({"text":"bypass","limit":8});
    let empty_task = task_value(a.task("find", search(), false).await);
    assert_eq!(empty_task["items"], json!([]));
    let session = task_value(
        a.task("save", session_input("Remote corpus bypass"), true)
            .await,
    );
    let task = task_value(
        a.task(
            "save",
            task_input(&session["id"], "Remote corpus bypass"),
            true,
        )
        .await,
    );
    let task_id = task["id"].clone();
    let read = task_value(b.task("get", json!({"id":task_id}), false).await);
    assert_eq!(read["id"], task_id);
    let expected_task_id: graphit_records::task_spec::TaskId =
        serde_json::from_value(task_id.clone()).unwrap();
    let found = task_value(b.task("find", search(), false).await);
    assert_eq!(found["items"][0]["id"], task_id);
    let (task_processed, task_semantic) = task_index_and_query(&a).await;
    assert_eq!(task_processed, 1);
    let TaskLexicalSearchRead::Published { results, .. } = task_semantic else {
        panic!("remote Task vectors published")
    };
    assert_eq!(results[0].task.id, expected_task_id);
    let (task_processed, task_semantic) = task_index_and_query(&b).await;
    assert_eq!(
        task_processed, 0,
        "independent installation must reuse typed vectors from the S3 Task table"
    );
    let TaskLexicalSearchRead::Published { results, .. } = task_semantic else {
        panic!("independent Task semantic read")
    };
    assert_eq!(results[0].task.id, expected_task_id);
    // These product readers reopen the same remote table after native schema evolution.
    let reopened = task_value(b.task("get", json!({"id":task_id}), false).await);
    assert_eq!(reopened["id"], task_id);
    let lexical = task_value(b.task("find", search(), false).await);
    assert_eq!(lexical["items"][0]["id"], task_id);
    // Only Memory inference exercises expiry here; its first credential cache
    // entry must already be short-lived, without expiring unrelated Task reads.
    broker
        .state
        .ttl
        .store(MEMORY_STS_TTL.as_secs(), Ordering::SeqCst);
    let empty_memory = a
        .memory(
            "memory_search",
            json!({"text":"bypass","mode":"fts","top_k":8}),
            0,
        )
        .await
        .unwrap();
    assert_eq!(empty_memory["native"]["state"], "no_corpus");
    let created = a
        .memory("memory_create", memory_input("background-vectors"), 0)
        .await
        .unwrap();
    let id = created["id"].as_str().unwrap();
    a.memory(
        "memory_create",
        memory_input("background-vectors-second-batch"),
        0,
    )
    .await
    .unwrap();
    let (processed, first) = index_and_query(&a, &broker, Some((&b, id))).await;
    assert_eq!(processed, 2);
    let MemorySemanticSearchRead::Published { hits, .. } = first else {
        panic!("newly committed remote embeddings must be queryable")
    };
    assert!(hits.iter().any(|hit| hit.current.id.to_string() == id));
    let (processed, second) = index_and_query(&b, &broker, None).await;
    assert_eq!(
        processed, 0,
        "another client must reuse embeddings from the authoritative S3 table"
    );
    let MemorySemanticSearchRead::Published { hits, .. } = second else {
        panic!("another client must see remote semantic coverage")
    };
    assert!(hits.iter().any(|hit| hit.current.id.to_string() == id));
    a.assert_no_local_tables();
    b.assert_no_local_tables();
    for runtime in local_roots {
        for module in ["memory", "task"] {
            assert!(
                !runtime.join(module).exists(),
                "S3 consumers must not create a local module"
            );
        }
    }
    a.server.shutdown().await.unwrap();
    b.server.shutdown().await.unwrap();
}

/// Shared Answers use their own remote table: one installation saves and embeds one, an
/// independent installation reads, searches and queries it from S3, and no local table appears.
#[tokio::test]
#[ignore = "requires explicit local S3/temporary-STS fixture; no external account"]
async fn answers_use_their_own_remote_table_across_installations() {
    use graphit_records::{
        answer_store::{AnswerGetOptions, NativeAnswerStore, NewAnswer, model::AnswerOrigin},
        corpus::ANSWER_DOCUMENT_RECIPE,
    };
    let broker = Broker::start(S3Fixture::load()).await;
    let a = Client::new(&broker, None);
    let b = Client::new(&broker, Some(&a));
    let principal = |client: &Client| {
        let snapshot = client
            .server
            .record_snapshot()
            .unwrap_or_else(|_| panic!("selected project"));
        let (paths, id, version) = &snapshot.projects[0];
        let scope = PublicationScope::project(paths, *id).unwrap();
        client
            .server
            .0
            .auth
            .issuer()
            .authenticate_runtime(&client.raw)
            .unwrap()
            .with_project(ProjectSelection {
                scope: &scope,
                version,
            })
            .unwrap()
    };
    let (writer, reader) = (principal(&a), principal(&b));
    let policy = &a.server.0.policy;
    let cancel = Cancellation::default();
    let request = RequestContext::service(policy.content, &cancel).unwrap();
    let read_limits = MemoryStoreReadLimits {
        batch_rows: NonZeroU32::new(4).unwrap(),
        max_query_bytes: NonZeroUsize::new(policy.content.max_input_bytes).unwrap(),
    };
    let write_limits = MemoryStoreWriteLimits {
        read: read_limits,
        max_input_bytes: NonZeroUsize::new(policy.content.max_input_bytes).unwrap(),
        max_row_bytes: NonZeroUsize::new(policy.content.max_input_bytes).unwrap(),
    };
    let saved = NativeAnswerStore::create(
        request.snapshot(),
        &writer,
        NewAnswer {
            question: "Where do shared answers live?".into(),
            document: "In their own remote answer table.".into(),
            title: None,
            origin: AnswerOrigin::Cli,
            references: None,
        },
        write_limits,
    )
    .await
    .unwrap();
    let read = NativeAnswerStore::get(
        request.snapshot(),
        &reader,
        saved.id,
        AnswerGetOptions {
            history: true,
            thread: true,
        },
        read_limits,
    )
    .await
    .unwrap()
    .expect("the other installation reads the shared Answer");
    assert_eq!(read.answer.document, saved.document);
    assert_eq!(read.thread.unwrap().len(), 1);
    let lexical = NativeAnswerStore::search_lexical(
        request.snapshot(),
        &reader,
        "remote",
        NonZeroUsize::new(4).unwrap(),
        read_limits,
    )
    .await
    .unwrap();
    assert_eq!(lexical.hits[0].answer.id, saved.id);

    let identity = MemoryEmbeddingIdentity::new(
        [29; 32],
        NonZeroU32::new(2).unwrap(),
        ANSWER_DOCUMENT_RECIPE.into(),
    )
    .unwrap();
    let model =
        MemoryEmbeddingModel::new(request.snapshot(), identity.clone(), policy.timeout).unwrap();
    let indexed =
        model
            .index(
                &writer,
                read_limits,
                write_limits,
                RpcLimits::new(65536, 2, 32768, 16).unwrap(),
                |operation| async move {
                    Ok::<_, io::Error>(vec![vec![1.0, 0.0]; operation.texts.len()])
                },
            )
            .await
            .unwrap();
    assert!(matches!(
        indexed,
        MemoryEmbeddingIndexRead::Complete {
            last_attachment: Some(_),
            ..
        }
    ));
    let semantic = NativeAnswerStore::search_semantic(
        request.snapshot(),
        &reader,
        identity,
        &[1.0, 0.0],
        NonZeroUsize::new(4).unwrap(),
        read_limits,
    )
    .await
    .unwrap();
    assert!(semantic.semantic_unavailable.is_none());
    assert_eq!(semantic.hits[0].answer.id, saved.id);
    // Memory's remote table, if any, holds none of it.
    if let MemoryEmbeddingCorpusRead::Published(memory) = NativeMemoryStore::capture_embeddings(
        request.snapshot(),
        &reader,
        MemoryEmbeddingIdentity::new(
            [29; 32],
            NonZeroU32::new(2).unwrap(),
            MEMORY_DOCUMENT_RECIPE.into(),
        )
        .unwrap(),
        read_limits,
    )
    .await
    .unwrap()
    {
        assert!(memory.is_empty());
    }
    assert!(
        broker
            .state
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|request| { request["scope"] == "project" && request["module"] == "answer" })
    );
    a.assert_no_local_tables();
    b.assert_no_local_tables();
    a.server.shutdown().await.unwrap();
    b.server.shutdown().await.unwrap();
}
