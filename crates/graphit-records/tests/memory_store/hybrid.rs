use super::*;
use std::num::{NonZeroU32, NonZeroU64};

fn identity(config: u8) -> MemoryEmbeddingIdentity {
    MemoryEmbeddingIdentity::new(
        [config; 32],
        NonZeroU32::new(2).unwrap(),
        MEMORY_DOCUMENT_RECIPE.into(),
    )
    .unwrap()
}
fn options(k: usize) -> MemoryHybridSearchOptions {
    MemoryHybridSearchOptions {
        filter: MemoryListFilter::default(),
        include_deleted_history: false,
        top_k: NonZeroUsize::new(k).unwrap(),
    }
}
fn prepared(text: &str, options: MemoryHybridSearchOptions) -> MemoryHybridQuery {
    MemoryHybridQuery::new(text, options, read_limits()).unwrap()
}
fn published(value: MemoryHybridSearchRead) -> (MemoryGeneration, usize, Vec<MemoryHybridHit>) {
    match value {
        MemoryHybridSearchRead::Published {
            generation,
            total_hits,
            hits,
        } => (generation, total_hits, hits),
        other => panic!("expected hybrid publication, got {other:?}"),
    }
}
async fn cover(
    original: &Arc<graphit_core::file_io::SnapshotContext>,
    read: &graphit_auth::Principal,
    write: &graphit_auth::Principal,
    vector: impl Fn(&MemoryEmbeddingDocument) -> Vec<f32>,
) {
    let MemoryEmbeddingCorpusRead::Published(mut corpus) =
        NativeMemoryStore::capture_embeddings(original, read, identity(1), read_limits())
            .await
            .unwrap()
    else {
        panic!("actual corpus")
    };
    let mut attachments = Vec::new();
    while let Some(documents) = corpus.next_documents(original, read).await.unwrap() {
        for document in documents {
            attachments.push(MemoryEmbeddingAttachment {
                memory_id: document.memory_id(),
                revision: NonZeroU64::new(document.revision()).unwrap(),
                input_fingerprint: *document.fingerprint(),
                vector: vector(&document),
            });
        }
    }
    NativeMemoryStore::attach_embeddings(original, write, &corpus, attachments, write_limits())
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hybrid_union_before_topk_uses_channel_order_one_current_head_and_semantic_only_ids() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, "main");
    let issuer = f.issuer();
    let read = f.principal(&issuer);
    let write = read.clone();
    let mut records = Vec::new();
    for (key, body, mandatory, important) in [
        ("a", "needle", true, false),
        ("b", "other", false, false),
        ("c", "needle", false, true),
        ("d", "needle", false, false),
        ("e", "needle", false, false),
    ] {
        let mut value = input(key);
        value.title = key.into();
        value.body = body.into();
        value.attributes.mandatory = mandatory;
        value.attributes.important = important;
        records.push(
            NativeMemoryStore::create(ctx.snapshot(), &write, value, write_limits())
                .await
                .unwrap(),
        );
    }
    let vectors = std::collections::HashMap::from([
        (records[0].id, vec![0., 1.]),
        (records[1].id, vec![1., 0.]),
        (records[2].id, vec![0.9, 0.1]),
        (records[3].id, vec![0.7, 0.3]),
        (records[4].id, vec![0.6, 0.4]),
    ]);
    cover(ctx.snapshot(), &read, &write, |document| {
        vectors[&document.memory_id()].clone()
    })
    .await;
    let pin = sdk::pin(&f).await;
    let (generation, total, hits) = published(
        NativeMemoryStore::search_hybrid(
            ctx.snapshot(),
            &read,
            identity(1),
            prepared("needle", options(1)),
            &[1., 0.],
            read_limits(),
        )
        .await
        .unwrap(),
    );
    assert_eq!(generation.sdk_version, pin.version());
    assert_eq!(total, 5);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].current, records[2]);
    assert!((hits[0].score - 2.0 / 62.0).abs() < f64::EPSILON);
    assert_eq!(hits[0].lexical.unwrap().matched_revision, NonZeroU64::MIN);
    assert_eq!(hits[0].semantic.unwrap().matched_revision, NonZeroU64::MIN);
    let (_, total, all) = published(
        NativeMemoryStore::search_hybrid(
            ctx.snapshot(),
            &read,
            identity(1),
            prepared("needle", options(5)),
            &[1., 0.],
            read_limits(),
        )
        .await
        .unwrap(),
    );
    assert_eq!(total, 5);
    assert_eq!(all.len(), 5);
    let semantic_only = all.iter().find(|h| h.current.id == records[1].id).unwrap();
    assert!(semantic_only.lexical.is_none());
    assert!(semantic_only.semantic.is_some());
    assert!(all.windows(2).all(|w| w[0].score > w[1].score
        || (w[0].score == w[1].score && w[0].current.id < w[1].current.id)));
    let (_, total, no_lexical) = published(
        NativeMemoryStore::search_hybrid(
            ctx.snapshot(),
            &read,
            identity(1),
            prepared("absentword", options(5)),
            &[1., 0.],
            read_limits(),
        )
        .await
        .unwrap(),
    );
    assert_eq!(total, 5);
    assert!(
        no_lexical
            .iter()
            .all(|h| h.lexical.is_none() && h.semantic.is_some())
    );
    let mut excluded = options(2);
    excluded.filter.exclude_mandatory = true;
    excluded.filter.important = Some(true);
    let (_, total, hits) = published(
        NativeMemoryStore::search_hybrid(
            ctx.snapshot(),
            &read,
            identity(1),
            prepared("needle", excluded),
            &[1., 0.],
            read_limits(),
        )
        .await
        .unwrap(),
    );
    assert_eq!(total, 1);
    assert_eq!(hits[0].current, records[2]);
    assert_eq!(sdk::pin(&f).await.version(), pin.version());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hybrid_channels_keep_different_archive_revisions_deleted_history_and_unavailable_without_fallback()
 {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, "main");
    let issuer = f.issuer();
    let read = f.principal(&issuer);
    let write = read.clone();
    let mut create = input("history");
    create.body = "needle old".into();
    let first = NativeMemoryStore::create(ctx.snapshot(), &write, create, write_limits())
        .await
        .unwrap();
    let second = NativeMemoryStore::update(
        ctx.snapshot(),
        &write,
        first.id,
        UpdateMemory {
            annotation: Default::default(),
            extension: Default::default(),
            title: None,
            body: Some("new unmatched".into()),
            classification: None,
            mandatory: None,
            important: None,
            tags: None,
            references: None,
        },
        write_limits(),
    )
    .await
    .unwrap();
    // No Memory has a vector in this space (not embedded yet): lexical ranking answers alone.
    let (_, _, hits) = published(
        NativeMemoryStore::search_hybrid(
            ctx.snapshot(),
            &read,
            identity(1),
            prepared("needle", options(1)),
            &[1., 0.],
            read_limits(),
        )
        .await
        .unwrap(),
    );
    assert!(!hits.is_empty());
    assert!(
        hits.iter()
            .all(|hit| hit.lexical.is_some() && hit.semantic.is_none())
    );
    cover(ctx.snapshot(), &read, &write, |d| {
        if d.revision() == 1 {
            vec![0., 1.]
        } else {
            vec![1., 0.]
        }
    })
    .await;
    let (_, total, hits) = published(
        NativeMemoryStore::search_hybrid(
            ctx.snapshot(),
            &read,
            identity(1),
            prepared("needle", options(1)),
            &[1., 0.],
            read_limits(),
        )
        .await
        .unwrap(),
    );
    assert_eq!(total, 1);
    assert_eq!(hits[0].current, second);
    assert_eq!(
        hits[0].lexical.unwrap().location,
        MemoryMatchLocation::Archived {
            revision: NonZeroU64::MIN
        }
    );
    assert_eq!(
        hits[0].semantic.unwrap().location,
        MemoryMatchLocation::Current
    );
    assert_eq!(hits[0].semantic.unwrap().matched_revision.get(), 2);
    // No Memory has a vector in this space (another space): lexical ranking answers alone.
    let (_, _, hits) = published(
        NativeMemoryStore::search_hybrid(
            ctx.snapshot(),
            &read,
            identity(2),
            prepared("needle", options(1)),
            &[1., 0.],
            read_limits(),
        )
        .await
        .unwrap(),
    );
    assert!(!hits.is_empty());
    assert!(
        hits.iter()
            .all(|hit| hit.lexical.is_some() && hit.semantic.is_none())
    );
    NativeMemoryStore::delete(ctx.snapshot(), &write, first.id, write_limits())
        .await
        .unwrap();
    let (_, total, hits) = published(
        NativeMemoryStore::search_hybrid(
            ctx.snapshot(),
            &read,
            identity(1),
            prepared("needle", options(1)),
            &[1., 0.],
            read_limits(),
        )
        .await
        .unwrap(),
    );
    assert_eq!(total, 0);
    assert!(hits.is_empty());
    let mut with_history = options(1);
    with_history.include_deleted_history = true;
    let (_, total, hits) = published(
        NativeMemoryStore::search_hybrid(
            ctx.snapshot(),
            &read,
            identity(1),
            prepared("needle", with_history),
            &[1., 0.],
            read_limits(),
        )
        .await
        .unwrap(),
    );
    assert_eq!(total, 1);
    assert_eq!(hits[0].current.revision, 3);
    assert_eq!(
        hits[0].lexical.unwrap().location,
        MemoryMatchLocation::Archived {
            revision: NonZeroU64::MIN
        }
    );
    assert_eq!(
        hits[0].semantic.unwrap().location,
        MemoryMatchLocation::Archived {
            revision: NonZeroU64::new(2).unwrap()
        }
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hybrid_absence_empty_query_and_vector_guards_auth_cancel_and_late_corruption_are_causal() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, "main");
    let issuer = f.issuer();
    let read = f.principal(&issuer);
    let write = read.clone();
    assert_eq!(
        NativeMemoryStore::search_hybrid(
            ctx.snapshot(),
            &read,
            identity(1),
            prepared("needle", options(1)),
            &[1., 0.],
            read_limits()
        )
        .await
        .unwrap(),
        MemoryHybridSearchRead::NoCorpus
    );
    assert!(!f.project.runtime_root().join("memory").exists());
    let mut tiny = read_limits();
    tiny.max_query_bytes = NonZeroUsize::MIN;
    assert!(matches!(
        NativeMemoryStore::search_hybrid(
            ctx.snapshot(),
            &read,
            identity(1),
            prepared("needle", options(1)),
            &[1., 0.],
            tiny
        )
        .await,
        Err(MemoryStoreError::Limit("lexical expansion bytes"))
    ));
    assert!(MemoryHybridQuery::new(" ", options(1), read_limits()).is_err());
    for vector in [vec![1.], vec![f32::NAN, 0.]] {
        assert!(matches!(
            NativeMemoryStore::search_hybrid(
                ctx.snapshot(),
                &read,
                identity(1),
                prepared("needle", options(1)),
                &vector,
                read_limits()
            )
            .await,
            Err(MemoryStoreError::Invalid("Memory query vector"))
        ));
    }
    sdk::empty_with_schema(&f, &ctx, sdk::schema()).await;
    assert!(matches!(
        NativeMemoryStore::search_hybrid(
            ctx.snapshot(),
            &read,
            identity(1),
            prepared("needle", options(1)),
            &[1., 0.],
            read_limits()
        )
        .await
        .unwrap(),
        MemoryHybridSearchRead::PublishedEmpty { .. }
    ));
    let empty_version = sdk::pin(&f).await.version();
    assert!(matches!(
        NativeMemoryStore::maintain_lexical_index(
            ctx.snapshot(),
            &write,
            MemoryLexicalIndexOperation::Refresh,
            write_limits()
        )
        .await,
        Err(MemoryStoreError::LexicalIndexUnavailable(
            graphit_data::lance_branch_store::JsonFtsIndexState::Missing
        ))
    ));
    assert_eq!(sdk::pin(&f).await.version(), empty_version);
    let mut value = input("storage");
    value.body = "needle".into();
    NativeMemoryStore::create(ctx.snapshot(), &write, value, write_limits())
        .await
        .unwrap();
    cover(ctx.snapshot(), &read, &write, |_| vec![1., 0.]).await;
    let before = sdk::pin(&f).await.version();
    assert!(matches!(
        NativeMemoryStore::search_hybrid(
            ctx.snapshot(),
            &read,
            identity(1),
            prepared("needle", options(1)),
            &[1., 0.],
            read_limits()
        )
        .await
        .unwrap(),
        MemoryHybridSearchRead::Published { total_hits: 1, .. }
    ));
    assert_eq!(sdk::pin(&f).await.version(), before);
    let wrong = f.role(
        &issuer,
        graphit_hub::native::Role::Tracker,
        &[graphit_auth::Permission::Read(
            graphit_core::module_settings::Module::Task,
        )],
    );
    assert!(matches!(
        NativeMemoryStore::search_hybrid(
            ctx.snapshot(),
            &wrong,
            identity(1),
            prepared("needle", options(1)),
            &[1., 0.],
            read_limits()
        )
        .await,
        Err(MemoryStoreError::Auth(graphit_auth::AuthError::Denied))
    ));
    let pin = sdk::pin(&f).await;
    let raw = sdk::all(&pin).await;
    let mut values = (0..raw.num_rows())
        .map(|row| sdk::string(&raw, 17, row).to_owned())
        .collect::<Vec<_>>();
    let last = values.len() - 1;
    values[last] = "{broken".into();
    sdk::replace(&pin, sdk::text_column(&raw, 17, values)).await;
    assert!(
        NativeMemoryStore::search_hybrid(
            ctx.snapshot(),
            &read,
            identity(1),
            prepared("needle", options(1)),
            &[1., 0.],
            read_limits()
        )
        .await
        .is_err()
    );
    cancel.cancel();
    assert!(
        NativeMemoryStore::search_hybrid(
            ctx.snapshot(),
            &read,
            identity(1),
            prepared("needle", options(1)),
            &[1., 0.],
            read_limits()
        )
        .await
        .is_err()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hybrid_named_inherited_query_keeps_one_observed_generation_and_isolation() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, "main");
    let issuer = f.issuer();
    let read = f.principal(&issuer);
    let write = read.clone();
    let mut value = input("branch");
    value.body = "needle".into();
    let memory = NativeMemoryStore::create(ctx.snapshot(), &write, value, write_limits())
        .await
        .unwrap();
    cover(ctx.snapshot(), &read, &write, |_| vec![1., 0.]).await;
    let version = VersionContext::select(
        &graphit_core::project_paths::ProjectPaths::at(
            &f.root,
            &graphit_core::project_paths::InstallationPaths::resolve(
                f.installation.brand().clone(),
                &f.root,
                None,
                Some(f.installation.owner_root()),
            )
            .unwrap(),
        )
        .unwrap(),
        Checkout::NonGit,
        "hybrid-feature",
        None,
        "",
    )
    .unwrap();
    let feature_read = issuer
        .installation_principal()
        .with_project(graphit_auth::ProjectSelection {
            scope: &f.project,
            version: &version,
        })
        .unwrap();
    let feature_write = feature_read.clone();
    let main = sdk::pin(&f).await;
    let (generation, total, hits) = published(
        NativeMemoryStore::search_hybrid(
            ctx.snapshot(),
            &feature_read,
            identity(1),
            prepared("needle", options(1)),
            &[1., 0.],
            read_limits(),
        )
        .await
        .unwrap(),
    );
    assert_eq!(total, 1);
    assert_eq!(hits[0].current, memory);
    assert!(generation.inherited_target.is_some());
    assert_eq!(generation.sdk_version, main.version());
    NativeMemoryStore::update(
        ctx.snapshot(),
        &feature_write,
        memory.id,
        UpdateMemory {
            annotation: Default::default(),
            extension: Default::default(),
            title: None,
            body: Some("needle changed".into()),
            classification: None,
            mandatory: None,
            important: None,
            tags: None,
            references: None,
        },
        write_limits(),
    )
    .await
    .unwrap();
    assert!(matches!(
        NativeMemoryStore::search_hybrid(
            ctx.snapshot(),
            &feature_read,
            identity(1),
            prepared("needle", options(1)),
            &[1., 0.],
            read_limits()
        )
        .await
        .unwrap(),
        MemoryHybridSearchRead::Published { total_hits: 1, .. }
    ));
    let (generation, total, hits) = published(
        NativeMemoryStore::search_hybrid(
            ctx.snapshot(),
            &read,
            identity(1),
            prepared("needle", options(1)),
            &[1., 0.],
            read_limits(),
        )
        .await
        .unwrap(),
    );
    assert_eq!(generation.sdk_version, main.version());
    assert_eq!(total, 1);
    assert_eq!(hits[0].current, memory);
}

/// Attach `space`'s vectors to the first `limit` pending Memories.
async fn cover_some(
    original: &Arc<graphit_core::file_io::SnapshotContext>,
    read: &graphit_auth::Principal,
    write: &graphit_auth::Principal,
    space: MemoryEmbeddingIdentity,
    limit: usize,
) {
    let MemoryEmbeddingCorpusRead::Published(mut corpus) =
        NativeMemoryStore::capture_embeddings(original, read, space, read_limits())
            .await
            .unwrap()
    else {
        panic!("actual corpus")
    };
    let mut attachments = Vec::new();
    while let Some(documents) = corpus.next_documents(original, read).await.unwrap() {
        for document in documents
            .into_iter()
            .take(limit - attachments.len().min(limit))
        {
            attachments.push(MemoryEmbeddingAttachment {
                memory_id: document.memory_id(),
                revision: NonZeroU64::new(document.revision()).unwrap(),
                input_fingerprint: *document.fingerprint(),
                vector: vec![1., 0.],
            });
        }
    }
    NativeMemoryStore::attach_embeddings(original, write, &corpus, attachments, write_limits())
        .await
        .unwrap();
}

/// After a space change (sign-in to a Broker), Memories embedded in the old space count as not
/// embedded; search reports the coverage, hybrid ranking still finds the rest lexically, and
/// once all are re-embedded the coverage is complete. The old space is never scored.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn memory_space_change_reports_partial_coverage_until_reembedded() {
    use graphit_core::embedding_coverage::{CoverageState, EmbeddingCoverage};
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, "main");
    let issuer = f.issuer();
    let read = f.principal(&issuer);
    let write = read.clone();
    for key in ["a", "b"] {
        let mut value = input(key);
        value.title = key.into();
        value.body = "needle".into();
        NativeMemoryStore::create(ctx.snapshot(), &write, value, write_limits())
            .await
            .unwrap();
    }
    cover(ctx.snapshot(), &read, &write, |_| vec![0., 1.]).await;
    let coverage = |space: MemoryEmbeddingIdentity| {
        let read = read.clone();
        let ctx = &ctx;
        async move {
            NativeMemoryStore::embedding_coverage(ctx.snapshot(), &read, space, read_limits())
                .await
                .unwrap()
                .unwrap()
        }
    };
    assert_eq!(coverage(identity(1)).await, EmbeddingCoverage::new(2, 2));
    // The new space: nothing embedded yet.
    assert_eq!(coverage(identity(2)).await.state(), CoverageState::None);
    let semantic_options = MemorySemanticSearchOptions {
        filter: MemoryListFilter::default(),
        include_deleted_history: false,
        top_k: NonZeroUsize::new(5).unwrap(),
    };
    let (_, observed) = NativeMemoryStore::search_semantic_covered(
        ctx.snapshot(),
        &read,
        identity(2),
        &[1., 0.],
        semantic_options.clone(),
        read_limits(),
    )
    .await
    .unwrap();
    assert_eq!(observed, EmbeddingCoverage::new(0, 2));
    let (hybrid, observed) = NativeMemoryStore::search_hybrid_covered(
        ctx.snapshot(),
        &read,
        identity(2),
        prepared("needle", options(5)),
        &[1., 0.],
        read_limits(),
    )
    .await
    .unwrap();
    assert_eq!(observed.state(), CoverageState::None);
    let (_, total, hits) = published(hybrid);
    assert_eq!(total, 2);
    assert!(hits.iter().all(|hit| hit.semantic.is_none()));

    // Halfway through re-embedding.
    cover_some(ctx.snapshot(), &read, &write, identity(2), 1).await;
    let (semantic, observed) = NativeMemoryStore::search_semantic_covered(
        ctx.snapshot(),
        &read,
        identity(2),
        &[1., 0.],
        semantic_options.clone(),
        read_limits(),
    )
    .await
    .unwrap();
    assert_eq!(observed, EmbeddingCoverage::new(1, 2));
    assert!(matches!(
        semantic,
        MemorySemanticSearchRead::Published { total_hits: 1, .. }
    ));
    let (hybrid, observed) = NativeMemoryStore::search_hybrid_covered(
        ctx.snapshot(),
        &read,
        identity(2),
        prepared("needle", options(5)),
        &[1., 0.],
        read_limits(),
    )
    .await
    .unwrap();
    assert_eq!(observed.state(), CoverageState::Partial);
    let (_, total, hits) = published(hybrid);
    assert_eq!(total, 2, "lexical ranking covers the Memory still pending");
    assert_eq!(hits.iter().filter(|hit| hit.semantic.is_some()).count(), 1);

    // Done.
    cover_some(ctx.snapshot(), &read, &write, identity(2), 1).await;
    assert_eq!(coverage(identity(2)).await, EmbeddingCoverage::new(2, 2));
    // The same space again: nothing pending, the vectors are kept.
    let MemoryEmbeddingCorpusRead::Published(mut corpus) =
        NativeMemoryStore::capture_embeddings(ctx.snapshot(), &read, identity(2), read_limits())
            .await
            .unwrap()
    else {
        panic!("actual corpus")
    };
    while let Some(documents) = corpus.next_documents(ctx.snapshot(), &read).await.unwrap() {
        assert!(
            documents.iter().all(|d| d.reusable_vector().is_some()),
            "compatible vectors are reused, not re-embedded"
        );
    }
}
