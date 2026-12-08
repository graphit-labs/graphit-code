use super::*;
use graphit_records::{
    corpus::{ANSWER_DOCUMENT_RECIPE, MEMORY_DOCUMENT_RECIPE},
    memory_store::{
        MemoryEmbeddingAttachment, MemoryEmbeddingCorpusRead, MemoryEmbeddingDocument,
        MemoryEmbeddingIdentity, MemoryReferenceScope, MemoryReferenceTarget,
        MemoryReferencesQuery, MemoryReferencesRead, UpdateMemory,
    },
    reference_projection::ReferenceTargetKind,
    user_memory_store::UserMemoryEmbeddingCorpusRead,
};
use std::{
    collections::HashMap,
    num::{NonZeroU32, NonZeroU64},
};

fn identity(recipe: &str) -> MemoryEmbeddingIdentity {
    MemoryEmbeddingIdentity::new([7; 32], NonZeroU32::new(2).unwrap(), recipe.into()).unwrap()
}
fn top(k: usize) -> NonZeroUsize {
    NonZeroUsize::new(k).unwrap()
}
fn attachment(
    document: &MemoryEmbeddingDocument,
    vectors: &HashMap<AnswerId, Vec<f32>>,
) -> MemoryEmbeddingAttachment {
    MemoryEmbeddingAttachment {
        memory_id: document.memory_id(),
        revision: NonZeroU64::new(document.revision()).unwrap(),
        input_fingerprint: *document.fingerprint(),
        vector: vectors[&document.memory_id()].clone(),
    }
}
async fn embed_project(
    ctx: &RequestContext<'_>,
    owner: &graphit_auth::Principal,
    vectors: &HashMap<AnswerId, Vec<f32>>,
) -> usize {
    let MemoryEmbeddingCorpusRead::Published(mut corpus) = NativeAnswerStore::capture_embeddings(
        ctx.snapshot(),
        owner,
        identity(ANSWER_DOCUMENT_RECIPE),
        read_limits(),
    )
    .await
    .unwrap() else {
        panic!("Answer corpus")
    };
    let mut batch = Vec::new();
    while let Some(documents) = corpus.next_documents(ctx.snapshot(), owner).await.unwrap() {
        batch.extend(documents.iter().map(|d| attachment(d, vectors)));
    }
    let count = batch.len();
    NativeMemoryStore::attach_embeddings(ctx.snapshot(), owner, &corpus, batch, write_limits())
        .await
        .unwrap();
    count
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lexical_semantic_and_hybrid_search_rank_answers() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx);
    let owner = f.owner();
    let mut answers = Vec::new();
    for (question, document) in [
        ("needle question", "the needle is here"),
        ("other question", "nothing to see"),
        ("second needle", "another needle answer"),
    ] {
        answers.push(
            NativeAnswerStore::create(
                ctx.snapshot(),
                &owner,
                new_answer(question, document),
                write_limits(),
            )
            .await
            .unwrap(),
        );
    }
    // Memory with the same text stays out of every Answer search.
    NativeMemoryStore::create(ctx.snapshot(), &owner, memory_input(), write_limits())
        .await
        .unwrap();
    NativeAnswerStore::maintain_lexical_index(
        ctx.snapshot(),
        &owner,
        MemoryLexicalIndexOperation::Ensure,
        write_limits(),
    )
    .await
    .unwrap();
    let lexical =
        NativeAnswerStore::search_lexical(ctx.snapshot(), &owner, "needle", top(10), read_limits())
            .await
            .unwrap();
    let mut ids: Vec<_> = lexical.hits.iter().map(|h| h.answer.id).collect();
    ids.sort();
    let mut expected = vec![answers[0].id, answers[2].id];
    expected.sort();
    assert_eq!(ids, expected);
    assert!(lexical.hits.iter().all(|h| h.lexical_score.is_some()));

    // Without vectors, hybrid ranks the Answers lexically.
    let hybrid = NativeAnswerStore::search_hybrid(
        ctx.snapshot(),
        &owner,
        identity(ANSWER_DOCUMENT_RECIPE),
        "needle",
        &[1., 0.],
        top(10),
        read_limits(),
    )
    .await
    .unwrap();
    assert_eq!(hybrid.hits.len(), 2);
    assert!(
        hybrid
            .hits
            .iter()
            .all(|h| h.lexical_score.is_some() && h.distance.is_none())
    );

    let vectors = HashMap::from([
        (answers[0].id, vec![0., 1.]),
        (answers[1].id, vec![1., 0.]),
        (answers[2].id, vec![0.8, 0.2]),
    ]);
    assert_eq!(embed_project(&ctx, &owner, &vectors).await, 3);
    let semantic = NativeAnswerStore::search_semantic(
        ctx.snapshot(),
        &owner,
        identity(ANSWER_DOCUMENT_RECIPE),
        &[1., 0.],
        top(2),
        read_limits(),
    )
    .await
    .unwrap();
    assert!(semantic.semantic_unavailable.is_none());
    assert_eq!(
        semantic
            .hits
            .iter()
            .map(|h| h.answer.id)
            .collect::<Vec<_>>(),
        [answers[1].id, answers[2].id]
    );
    assert!(semantic.hits[0].distance.unwrap() < semantic.hits[1].distance.unwrap());
    let hybrid = NativeAnswerStore::search_hybrid(
        ctx.snapshot(),
        &owner,
        identity(ANSWER_DOCUMENT_RECIPE),
        "needle",
        &[1., 0.],
        top(1),
        read_limits(),
    )
    .await
    .unwrap();
    assert!(hybrid.semantic_unavailable.is_none());
    // Second lexically and semantically: fused first.
    assert_eq!(hybrid.hits[0].answer.id, answers[2].id);
    assert!(hybrid.hits[0].lexical_score.is_some() && hybrid.hits[0].distance.is_some());
    assert_eq!(hybrid.total, 3);

    // A Memory recipe is refused, and Memory's own corpus holds none of these documents.
    assert!(matches!(
        NativeAnswerStore::search_semantic(
            ctx.snapshot(),
            &owner,
            identity(MEMORY_DOCUMENT_RECIPE),
            &[1., 0.],
            top(2),
            read_limits(),
        )
        .await,
        Err(AnswerStoreError::Invalid(_))
    ));
    let MemoryEmbeddingCorpusRead::Published(mut memories) = NativeMemoryStore::capture_embeddings(
        ctx.snapshot(),
        &owner,
        identity(MEMORY_DOCUMENT_RECIPE),
        read_limits(),
    )
    .await
    .unwrap() else {
        panic!("Memory corpus")
    };
    let mut seen = Vec::new();
    while let Some(documents) = memories
        .next_documents(ctx.snapshot(), &owner)
        .await
        .unwrap()
    {
        seen.extend(documents.iter().map(|d| d.memory_id()));
    }
    assert_eq!(seen.len(), 1);
    assert!(answers.iter().all(|a| !seen.contains(&a.id)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn user_answers_search_with_their_own_vectors() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx);
    let owner = f.owner();
    let first = NativeUserAnswerStore::create(
        ctx.snapshot(),
        &owner,
        new_answer("private needle", "private needle document"),
        write_limits(),
    )
    .await
    .unwrap();
    let second = NativeUserAnswerStore::create(
        ctx.snapshot(),
        &owner,
        new_answer("private other", "unrelated"),
        write_limits(),
    )
    .await
    .unwrap();
    let UserMemoryEmbeddingCorpusRead::Published(mut corpus) =
        NativeUserAnswerStore::capture_embeddings(
            ctx.snapshot(),
            &owner,
            identity(ANSWER_DOCUMENT_RECIPE),
            read_limits(),
        )
        .await
        .unwrap()
    else {
        panic!("USER Answer corpus")
    };
    let vectors = HashMap::from([(first.id, vec![1., 0.]), (second.id, vec![0., 1.])]);
    let mut batch = Vec::new();
    while let Some(documents) = corpus.next_documents(ctx.snapshot(), &owner).await.unwrap() {
        batch.extend(documents.iter().map(|d| attachment(d, &vectors)));
    }
    assert_eq!(batch.len(), 2);
    NativeUserMemoryStore::attach_embeddings(
        ctx.snapshot(),
        &owner,
        &corpus,
        batch,
        write_limits(),
    )
    .await
    .unwrap();
    let hybrid = NativeUserAnswerStore::search_hybrid(
        ctx.snapshot(),
        &owner,
        identity(ANSWER_DOCUMENT_RECIPE),
        "needle",
        &[1., 0.],
        top(2),
        read_limits(),
    )
    .await
    .unwrap();
    assert!(hybrid.semantic_unavailable.is_none());
    assert_eq!(hybrid.hits[0].answer.id, first.id);
    assert_eq!(hybrid.hits[0].answer.scope, AnswerScope::User);
    let semantic = NativeUserAnswerStore::search_semantic(
        ctx.snapshot(),
        &owner,
        identity(ANSWER_DOCUMENT_RECIPE),
        &[0., 1.],
        top(1),
        read_limits(),
    )
    .await
    .unwrap();
    assert_eq!(semantic.hits[0].answer.id, second.id);
    // The project has no Answers of its own.
    let project =
        NativeAnswerStore::search_lexical(ctx.snapshot(), &owner, "needle", top(10), read_limits())
            .await
            .unwrap();
    assert!(project.hits.is_empty());
}

fn edges(read: MemoryReferencesRead, outgoing: bool) -> Vec<(AnswerId, String)> {
    let MemoryReferencesRead::Published {
        outgoing: out,
        incoming,
        ..
    } = read
    else {
        panic!("published references")
    };
    let page = if outgoing { out } else { incoming };
    page.unwrap()
        .results
        .into_iter()
        .map(|edge| (edge.source, edge.reference.id))
        .collect()
}
fn query(
    outgoing: Option<AnswerId>,
    incoming: Option<MemoryReferenceTarget>,
) -> MemoryReferencesQuery {
    MemoryReferencesQuery {
        outgoing,
        incoming,
        page_size: top(50),
        outgoing_cursor: None,
        incoming_cursor: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn references_run_both_ways_between_answers_and_memory() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx);
    let owner = f.owner();
    let scope = MemoryReferenceScope::Project(f.project_id());
    let memory = NativeMemoryStore::create(ctx.snapshot(), &owner, memory_input(), write_limits())
        .await
        .unwrap();
    let mut input = new_answer("What does the memory say?", "It says so.");
    input.references = Some(vec![MemoryReference {
        target_kind: ReferenceTargetKind::Memory,
        scope: scope.clone(),
        id: memory.id.to_string(),
        context: None,
        relation: "cites".into(),
        field: None,
    }]);
    let answer = NativeAnswerStore::create(ctx.snapshot(), &owner, input, write_limits())
        .await
        .unwrap();
    assert_eq!(answer.references.len(), 1);
    // Answer → Memory, read from the Answer side in both directions.
    let outgoing = edges(
        NativeAnswerStore::references(
            ctx.snapshot(),
            &owner,
            query(Some(answer.id), None),
            read_limits(),
        )
        .await
        .unwrap(),
        true,
    );
    assert_eq!(outgoing, [(answer.id, memory.id.to_string())]);
    let memory_target = MemoryReferenceTarget {
        target_kind: ReferenceTargetKind::Memory,
        scope: scope.clone(),
        id: memory.id.to_string(),
        context: None,
    };
    let incoming = edges(
        NativeAnswerStore::references(
            ctx.snapshot(),
            &owner,
            query(None, Some(memory_target)),
            read_limits(),
        )
        .await
        .unwrap(),
        false,
    );
    assert_eq!(incoming, [(answer.id, memory.id.to_string())]);

    // Memory → Answer, found as incoming references to the Answer.
    NativeMemoryStore::update(
        ctx.snapshot(),
        &owner,
        memory.id,
        UpdateMemory {
            references: Some(vec![MemoryReference {
                target_kind: ReferenceTargetKind::Answer,
                scope: scope.clone(),
                id: answer.id.to_string(),
                context: None,
                relation: "answered by".into(),
                field: None,
            }]),
            ..UpdateMemory::default()
        },
        write_limits(),
    )
    .await
    .unwrap();
    let answer_target = MemoryReferenceTarget {
        target_kind: ReferenceTargetKind::Answer,
        scope,
        id: answer.id.to_string(),
        context: None,
    };
    let to_answer = edges(
        NativeMemoryStore::references(
            ctx.snapshot(),
            &owner,
            query(None, Some(answer_target)),
            read_limits(),
        )
        .await
        .unwrap(),
        false,
    );
    assert_eq!(to_answer, [(memory.id, answer.id.to_string())]);
}
