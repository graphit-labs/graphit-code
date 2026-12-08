#![cfg(target_os = "linux")]
#[allow(dead_code)]
#[path = "../../graphit-records/tests/memory_store/fixture.rs"]
mod project;
#[allow(dead_code)]
#[path = "../../graphit-records/tests/user_memory_store/fixture.rs"]
mod user;

use graphit_core::file_lock::Cancellation;
use graphit_daemon::model_service::{EmbedInput, MemoryEmbeddingModel, RpcLimits};
use graphit_records::{memory_store as memory_api, memory_store::*, user_memory_store::*};
use std::{
    io,
    num::{NonZeroU32, NonZeroUsize},
    time::Duration,
};

fn identity() -> MemoryEmbeddingIdentity {
    MemoryEmbeddingIdentity::new(
        [17; 32],
        NonZeroU32::new(2).unwrap(),
        MEMORY_DOCUMENT_RECIPE.into(),
    )
    .unwrap()
}
fn options() -> MemorySemanticSearchOptions {
    MemorySemanticSearchOptions {
        filter: MemoryListFilter::default(),
        include_deleted_history: false,
        top_k: NonZeroUsize::new(8).unwrap(),
    }
}
fn hybrid_options() -> MemoryHybridSearchOptions {
    MemoryHybridSearchOptions {
        filter: MemoryListFilter::default(),
        include_deleted_history: false,
        top_k: NonZeroUsize::new(2).unwrap(),
    }
}

#[tokio::test]
async fn project_batches_are_searchable_before_completion_and_resume_without_reinference() {
    let cancel = Cancellation::default();
    let ctx = project::request(&cancel);
    let f = project::Fixture::new(&ctx, "main");
    let issuer = f.issuer();
    let read = f.principal(&issuer);
    let write = &read;
    let model =
        MemoryEmbeddingModel::new(ctx.snapshot(), identity(), Duration::from_secs(30)).unwrap();
    assert_eq!(
        model
            .query_hybrid(
                &read,
                "incremental".into(),
                hybrid_options(),
                project::read_limits(),
                |_| async {
                    Err::<Vec<Vec<f32>>, _>(io::Error::other("absent corpus must not infer"))
                },
            )
            .await
            .unwrap(),
        MemoryHybridSearchRead::NoCorpus
    );
    let input = |key: &str| CreateMemory {
        title: key.into(),
        body: "incremental document".into(),
        attributes: graphit_records::memory_attributes::MemoryAttributes {
            classification: graphit_records::memory_attributes::MemoryClass::Fact,
            mandatory: false,
            important: false,
        },
        tags: vec![],
        references: None,
    };
    let a = NativeMemoryStore::create(ctx.snapshot(), write, input("a"), project::write_limits())
        .await
        .unwrap();
    NativeMemoryStore::create(ctx.snapshot(), write, input("b"), project::write_limits())
        .await
        .unwrap();
    let batch = RpcLimits::new(131072, 1, 65536, 2).unwrap();
    let mut calls = 0;
    let failed = model
        .index(
            &read,
            project::read_limits(),
            project::write_limits(),
            batch,
            |operation| {
                calls += 1;
                let n = calls;
                let read = &read;
                let ctx = &ctx;
                let model = &model;
                async move {
                    assert_eq!(operation.texts.len(), 1);
                    if n == 2 {
                        let result = NativeMemoryStore::search_semantic(
                            ctx.snapshot(),
                            read,
                            identity(),
                            &[1., 0.],
                            options(),
                            project::read_limits(),
                        )
                        .await
                        .unwrap();
                        assert!(matches!(
                            result,
                            MemorySemanticSearchRead::Published { total_hits: 1, .. }
                        ));
                        let MemoryHybridSearchRead::Published {
                            total_hits, hits, ..
                        } = model
                            .query_hybrid(
                                read,
                                "incremental".into(),
                                hybrid_options(),
                                project::read_limits(),
                                |query| async move {
                                    assert!(matches!(query.input, EmbedInput::Query));
                                    assert_eq!(query.texts, ["incremental"]);
                                    Ok::<_, io::Error>(vec![vec![1., 0.]])
                                },
                            )
                            .await
                            .unwrap()
                        else {
                            panic!("published hybrid results during partial indexing")
                        };
                        assert_eq!(total_hits, 2);
                        assert_eq!(hits.len(), 2);
                        assert!(hits.iter().all(|hit| hit.lexical.is_some()));
                        assert_eq!(hits.iter().filter(|hit| hit.semantic.is_some()).count(), 1);
                        Err(io::Error::other("second batch interrupted"))
                    } else {
                        Ok(vec![vec![1., 0.]])
                    }
                }
            },
        )
        .await
        .unwrap_err();
    assert!(failed.last_attachment.is_some());
    assert_eq!(calls, 2);
    let mut resumed = 0;
    model
        .index(
            &read,
            project::read_limits(),
            project::write_limits(),
            batch,
            |op| {
                resumed += op.texts.len();
                async { Ok::<_, io::Error>(vec![vec![1., 0.]]) }
            },
        )
        .await
        .unwrap();
    assert_eq!(resumed, 1);
    let mut flags = UpdateMemory {
        annotation: Default::default(),
        extension: Default::default(),
        title: None,
        body: None,
        classification: None,
        mandatory: Some(true),
        important: None,
        tags: None,
        references: None,
    };
    let a2 = NativeMemoryStore::update(
        ctx.snapshot(),
        write,
        a.id,
        flags.clone(),
        project::write_limits(),
    )
    .await
    .unwrap();
    model
        .index(
            &read,
            project::read_limits(),
            project::write_limits(),
            batch,
            |_| async {
                panic!("unchanged projection must reuse its vector");
                #[allow(unreachable_code)]
                Ok::<Vec<Vec<f32>>, io::Error>(vec![])
            },
        )
        .await
        .unwrap();
    let result = NativeMemoryStore::search_semantic(
        ctx.snapshot(),
        &read,
        identity(),
        &[1., 0.],
        options(),
        project::read_limits(),
    )
    .await
    .unwrap();
    let MemorySemanticSearchRead::Published {
        hits, total_hits, ..
    } = result
    else {
        panic!("published")
    };
    assert_eq!(total_hits, 2);
    assert_eq!(
        hits.iter()
            .find(|hit| hit.current.id == a.id)
            .unwrap()
            .matched_revision
            .get(),
        a2.revision
    );
    flags.body = Some("actually changed input".into());
    NativeMemoryStore::update(ctx.snapshot(), write, a.id, flags, project::write_limits())
        .await
        .unwrap();
    let mut changed = 0;
    model
        .index(
            &read,
            project::read_limits(),
            project::write_limits(),
            batch,
            |op| {
                changed += op.texts.len();
                async { Ok::<_, io::Error>(vec![vec![1., 0.]]) }
            },
        )
        .await
        .unwrap();
    assert_eq!(changed, 1);
}

#[tokio::test]
async fn user_incremental_skips_covered_revisions_and_reuses_metadata_only_updates() {
    let cancel = Cancellation::default();
    let ctx = user::request(&cancel);
    let f = user::Fixture::new(&ctx).await;
    let read = f.incoming(&ctx).await;
    let write = &read;
    let model =
        MemoryEmbeddingModel::new(ctx.snapshot(), identity(), Duration::from_secs(30)).unwrap();
    assert_eq!(
        model
            .query_user_hybrid(
                &read,
                "quartz".into(),
                hybrid_options(),
                user::read_limits(),
                |_| async {
                    Err::<Vec<Vec<f32>>, _>(io::Error::other("absent corpus must not infer"))
                },
            )
            .await
            .unwrap(),
        UserMemoryHybridSearchRead::NoCorpus
    );
    let a = NativeUserMemoryStore::create(
        ctx.snapshot(),
        write,
        user::input("a"),
        user::write_limits(),
    )
    .await
    .unwrap();
    let batch = RpcLimits::new(131072, 1, 65536, 2).unwrap();
    let mut inferred = 0;
    model
        .index_user(
            &read,
            user::read_limits(),
            user::write_limits(),
            batch,
            |op| {
                inferred += op.texts.len();
                async { Ok::<_, io::Error>(vec![vec![1., 0.]]) }
            },
        )
        .await
        .unwrap();
    assert_eq!(inferred, 1);
    let mut edit = user::update("flags", a.revision);
    edit.body = None;
    edit.important = Some(true);
    let updated =
        NativeUserMemoryStore::update(ctx.snapshot(), write, a.id, edit, user::write_limits())
            .await
            .unwrap();
    let reuse_only = RpcLimits::new(131072, 1, 1, 1).unwrap();
    for _ in 0..2 {
        model
            .index_user(
                &read,
                user::read_limits(),
                user::write_limits(),
                reuse_only,
                |_| async {
                    panic!("covered revision or identical input must not infer");
                    #[allow(unreachable_code)]
                    Ok::<Vec<Vec<f32>>, io::Error>(vec![])
                },
            )
            .await
            .unwrap();
    }
    let result = NativeUserMemoryStore::search_semantic(
        ctx.snapshot(),
        &read,
        identity(),
        &[1., 0.],
        options(),
        user::read_limits(),
    )
    .await
    .unwrap();
    let UserMemorySemanticSearchRead::Published {
        hits, total_hits, ..
    } = result
    else {
        panic!("published")
    };
    assert_eq!(total_hits, 1);
    assert_eq!(hits[0].matched_revision.get(), updated.revision);
    let UserMemoryHybridSearchRead::Published {
        total_hits, hits, ..
    } = model
        .query_user_hybrid(
            &read,
            "quartz".into(),
            hybrid_options(),
            user::read_limits(),
            |query| async move {
                assert!(matches!(query.input, EmbedInput::Query));
                assert_eq!(query.texts, ["quartz"]);
                Ok::<_, io::Error>(vec![vec![1., 0.]])
            },
        )
        .await
        .unwrap()
    else {
        panic!("published USER hybrid result")
    };
    assert_eq!(total_hits, 1);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].current, updated);
    assert!(hits[0].lexical.is_some() && hits[0].semantic.is_some());
}

#[tokio::test]
async fn project_query_keeps_its_snapshot_when_source_changes_during_inference() {
    let cancel = Cancellation::default();
    let ctx = project::request(&cancel);
    let f = project::Fixture::new(&ctx, "main");
    let issuer = f.issuer();
    let read = f.principal(&issuer);
    let write = &read;
    let memory = NativeMemoryStore::create(
        ctx.snapshot(),
        write,
        CreateMemory {
            title: "captured".into(),
            body: "original".into(),
            attributes: graphit_records::memory_attributes::MemoryAttributes {
                classification: graphit_records::memory_attributes::MemoryClass::Fact,
                mandatory: false,
                important: false,
            },
            tags: vec![],
            references: None,
        },
        project::write_limits(),
    )
    .await
    .unwrap();
    let model =
        MemoryEmbeddingModel::new(ctx.snapshot(), identity(), Duration::from_secs(30)).unwrap();
    model
        .index(
            &read,
            project::read_limits(),
            project::write_limits(),
            RpcLimits::new(131072, 1, 65536, 2).unwrap(),
            |_| async { Ok::<_, io::Error>(vec![vec![1., 0.]]) },
        )
        .await
        .unwrap();
    let result = model
        .query(
            &read,
            "query".into(),
            options(),
            project::read_limits(),
            |_| {
                let ctx = &ctx;
                async move {
                    NativeMemoryStore::update(
                        ctx.snapshot(),
                        write,
                        memory.id,
                        UpdateMemory {
                            annotation: Default::default(),
                            extension: Default::default(),
                            title: None,
                            body: Some("changed".into()),
                            classification: None,
                            mandatory: None,
                            important: None,
                            tags: None,
                            references: None,
                        },
                        project::write_limits(),
                    )
                    .await
                    .unwrap();
                    Ok::<_, io::Error>(vec![vec![1., 0.]])
                }
            },
        )
        .await
        .unwrap();
    let MemorySemanticSearchRead::Published {
        hits, total_hits, ..
    } = result
    else {
        panic!("published")
    };
    assert_eq!(total_hits, 1);
    assert_eq!(hits[0].current.revision, 1);
    assert_eq!(hits[0].current.body, "original");
    assert_eq!(hits[0].location, MemoryMatchLocation::Current);
    let MemorySemanticSearchRead::Published { hits, .. } = NativeMemoryStore::search_semantic(
        ctx.snapshot(),
        &read,
        identity(),
        &[1., 0.],
        options(),
        project::read_limits(),
    )
    .await
    .unwrap() else {
        panic!("published")
    };
    assert_eq!(hits[0].current.revision, 2);
    assert!(matches!(
        hits[0].location,
        MemoryMatchLocation::Archived { .. }
    ));
}

#[tokio::test]
async fn user_query_keeps_its_snapshot_when_source_changes_during_inference() {
    let cancel = Cancellation::default();
    let ctx = user::request(&cancel);
    let f = user::Fixture::new(&ctx).await;
    let read = f.incoming(&ctx).await;
    let write = &read;
    let memory = NativeUserMemoryStore::create(
        ctx.snapshot(),
        write,
        user::input("captured"),
        user::write_limits(),
    )
    .await
    .unwrap();
    let original_body = memory.body.clone();
    let model =
        MemoryEmbeddingModel::new(ctx.snapshot(), identity(), Duration::from_secs(30)).unwrap();
    model
        .index_user(
            &read,
            user::read_limits(),
            user::write_limits(),
            RpcLimits::new(131072, 1, 65536, 2).unwrap(),
            |_| async { Ok::<_, io::Error>(vec![vec![1., 0.]]) },
        )
        .await
        .unwrap();
    let result = model
        .query_user(
            &read,
            "query".into(),
            options(),
            user::read_limits(),
            |_| {
                let ctx = &ctx;
                async move {
                    NativeUserMemoryStore::update(
                        ctx.snapshot(),
                        write,
                        memory.id,
                        UpdateMemory {
                            annotation: Default::default(),
                            extension: Default::default(),
                            title: None,
                            body: Some("changed".into()),
                            classification: None,
                            mandatory: None,
                            important: None,
                            tags: None,
                            references: None,
                        },
                        user::write_limits(),
                    )
                    .await
                    .unwrap();
                    Ok::<_, io::Error>(vec![vec![1., 0.]])
                }
            },
        )
        .await
        .unwrap();
    let UserMemorySemanticSearchRead::Published {
        hits, total_hits, ..
    } = result
    else {
        panic!("published")
    };
    assert_eq!(total_hits, 1);
    assert_eq!(hits[0].current.revision, 1);
    assert_eq!(hits[0].current.body, original_body);
    assert_eq!(hits[0].location, MemoryMatchLocation::Current);
    let UserMemorySemanticSearchRead::Published { hits, .. } =
        NativeUserMemoryStore::search_semantic(
            ctx.snapshot(),
            &read,
            identity(),
            &[1., 0.],
            options(),
            user::read_limits(),
        )
        .await
        .unwrap()
    else {
        panic!("published")
    };
    assert_eq!(hits[0].current.revision, 2);
}

fn answer_identity() -> MemoryEmbeddingIdentity {
    MemoryEmbeddingIdentity::new(
        [17; 32],
        NonZeroU32::new(2).unwrap(),
        graphit_records::corpus::ANSWER_DOCUMENT_RECIPE.into(),
    )
    .unwrap()
}
fn new_answer(question: &str) -> graphit_records::answer_store::NewAnswer {
    graphit_records::answer_store::NewAnswer {
        question: question.into(),
        document: format!("{question}: the answer"),
        title: None,
        origin: graphit_records::answer_store::model::AnswerOrigin::Cli,
        references: None,
    }
}

/// The identity's recipe picks the corpus: an Answer identity embeds Answers only, under the
/// Answer write permission; a Memory identity never sees them.
#[tokio::test]
async fn project_answer_identity_indexes_only_answers_under_answer_writes() {
    use graphit_records::answer_store::NativeAnswerStore;
    let cancel = Cancellation::default();
    let ctx = project::request(&cancel);
    let f = project::Fixture::new(&ctx, "main");
    let issuer = f.issuer();
    let write = f.principal(&issuer);
    NativeMemoryStore::create(
        ctx.snapshot(),
        &write,
        CreateMemory {
            title: "memory".into(),
            body: "a memory document".into(),
            attributes: graphit_records::memory_attributes::MemoryAttributes {
                classification: graphit_records::memory_attributes::MemoryClass::Fact,
                mandatory: false,
                important: false,
            },
            tags: vec![],
            references: None,
        },
        project::write_limits(),
    )
    .await
    .unwrap();
    let answer = NativeAnswerStore::create(
        ctx.snapshot(),
        &write,
        new_answer("Which corpus?"),
        project::write_limits(),
    )
    .await
    .unwrap();
    let batch = RpcLimits::new(131072, 8, 65536, 16).unwrap();
    let index = |identity: MemoryEmbeddingIdentity, principal: graphit_auth::Principal| {
        let ctx = &ctx;
        async move {
            let model =
                MemoryEmbeddingModel::new(ctx.snapshot(), identity, Duration::from_secs(30))
                    .unwrap();
            let mut texts = Vec::new();
            let result = model
                .index(
                    &principal,
                    project::read_limits(),
                    project::write_limits(),
                    batch,
                    |operation| {
                        let count = operation.texts.len();
                        texts.extend(operation.texts);
                        async move { Ok::<_, io::Error>(vec![vec![1., 0.]; count]) }
                    },
                )
                .await;
            (result.map(|_| ()).map_err(|error| error.cause), texts)
        }
    };
    let (result, texts) = index(answer_identity(), write.clone()).await;
    result.unwrap();
    assert_eq!(texts.len(), 1);
    assert!(texts[0].contains("Which corpus?"));
    let (result, texts) = index(identity(), write.clone()).await;
    result.unwrap();
    assert_eq!(texts.len(), 1);
    assert!(!texts[0].contains("Which corpus?"));
    let found = NativeAnswerStore::search_semantic(
        ctx.snapshot(),
        &write,
        answer_identity(),
        &[1., 0.],
        NonZeroUsize::new(4).unwrap(),
        project::read_limits(),
    )
    .await
    .unwrap();
    assert_eq!(found.hits.len(), 1);
    assert_eq!(found.hits[0].answer.id, answer.id);
    // Memory writers without Answer writes cannot index Answers.
    let memory_only = f.role(
        &issuer,
        graphit_hub::native::Role::Coordinator,
        &[
            graphit_auth::Permission::Read(graphit_core::module_settings::Module::Memory),
            graphit_auth::Permission::WriteMemory,
            graphit_auth::Permission::Read(graphit_core::module_settings::Module::Answer),
        ],
    );
    let (result, texts) = index(answer_identity(), memory_only).await;
    assert!(matches!(
        result,
        Err(graphit_daemon::model_service::MemoryEmbeddingCause::Store(error))
            if matches!(*error, MemoryStoreError::Auth(_))
    ));
    assert!(texts.is_empty());
}

#[tokio::test]
async fn user_answer_identity_indexes_only_user_answers() {
    use graphit_auth::Permission;
    use graphit_core::module_settings::Module;
    use graphit_records::answer_store::NativeUserAnswerStore;
    let cancel = Cancellation::default();
    let ctx = user::request(&cancel);
    let f = user::Fixture::with_permissions(
        &ctx,
        &[
            Permission::ReadUser,
            Permission::Read(Module::Memory),
            Permission::MutateUser,
            Permission::WriteMemory,
            Permission::Read(Module::Answer),
            Permission::MutateModule(Module::Answer),
        ],
    )
    .await;
    let principal = f.incoming(&ctx).await;
    NativeUserMemoryStore::create(
        ctx.snapshot(),
        &principal,
        user::input("memory"),
        user::write_limits(),
    )
    .await
    .unwrap();
    let answer = NativeUserAnswerStore::create(
        ctx.snapshot(),
        &principal,
        new_answer("Private question"),
        user::write_limits(),
    )
    .await
    .unwrap();
    let model =
        MemoryEmbeddingModel::new(ctx.snapshot(), answer_identity(), Duration::from_secs(30))
            .unwrap();
    let mut texts = Vec::new();
    model
        .index_user(
            &principal,
            user::read_limits(),
            user::write_limits(),
            RpcLimits::new(131072, 8, 65536, 16).unwrap(),
            |operation| {
                let count = operation.texts.len();
                texts.extend(operation.texts);
                async move { Ok::<_, io::Error>(vec![vec![0., 1.]; count]) }
            },
        )
        .await
        .unwrap();
    assert_eq!(texts.len(), 1);
    assert!(texts[0].contains("Private question"));
    let found = NativeUserAnswerStore::search_semantic(
        ctx.snapshot(),
        &principal,
        answer_identity(),
        &[0., 1.],
        NonZeroUsize::new(4).unwrap(),
        user::read_limits(),
    )
    .await
    .unwrap();
    assert_eq!(found.hits.len(), 1);
    assert_eq!(found.hits[0].answer.id, answer.id);
}
