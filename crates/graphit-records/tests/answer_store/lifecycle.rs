use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn capture_is_idempotent_and_titles_come_from_the_question() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx);
    let owner = f.owner();
    let question = "  \n  How does   the daemon\tpick its agent?\nsecond line";
    let first = NativeUserAnswerStore::capture(
        ctx.snapshot(),
        &owner,
        "live:s1:t1".into(),
        new_answer(question, "It reads the configuration."),
        write_limits(),
    )
    .await
    .unwrap();
    assert_eq!(first.title, "How does the daemon pick its agent?");
    assert_eq!(first.scope, AnswerScope::User);
    assert_eq!(first.revision, 1);
    assert_eq!(first.turn_count, 0);
    assert_eq!(first.question, question);
    let again = NativeUserAnswerStore::capture(
        ctx.snapshot(),
        &owner,
        "live:s1:t1".into(),
        new_answer(question, "It reads the configuration."),
        write_limits(),
    )
    .await
    .unwrap();
    assert_eq!(again, first);
    assert!(matches!(
        NativeUserAnswerStore::capture(
            ctx.snapshot(),
            &owner,
            "live:s1:t1".into(),
            new_answer(question, "A different document."),
            write_limits(),
        )
        .await,
        Err(AnswerStoreError::Conflict)
    ));
    assert!(matches!(
        NativeUserAnswerStore::capture(
            ctx.snapshot(),
            &owner,
            " ".into(),
            new_answer(question, "x"),
            write_limits(),
        )
        .await,
        Err(AnswerStoreError::Invalid(_))
    ));
    let long = "word ".repeat(60);
    let titled = title_from_question(&long);
    assert_eq!(titled.chars().count(), 120);
    assert!(titled.ends_with('…'));
    let mut given = new_answer(&long, "document");
    given.title = Some("  Given title ".into());
    let created = NativeAnswerStore::create(ctx.snapshot(), &owner, given, write_limits())
        .await
        .unwrap();
    assert_eq!(created.title, "Given title");
    assert_eq!(
        created.scope,
        AnswerScope::Project {
            project_id: f.project_id(),
            version: "main".into()
        }
    );
    let mut oversized = new_answer("q", "");
    oversized.document = "x".repeat(MAX_DOCUMENT_BYTES + 1);
    assert!(matches!(
        NativeAnswerStore::create(ctx.snapshot(), &owner, oversized, write_limits()).await,
        Err(AnswerStoreError::Limit(_))
    ));
    assert!(matches!(
        NativeAnswerStore::create(ctx.snapshot(), &owner, new_answer(" ", "d"), write_limits())
            .await,
        Err(AnswerStoreError::Invalid(_))
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refinements_and_edits_rebuild_the_thread() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx);
    let owner = f.owner();
    let document = "Alpha paragraph.\n\nBeta paragraph.";
    let created = NativeAnswerStore::create(
        ctx.snapshot(),
        &owner,
        new_answer("What are alpha and beta?", document),
        write_limits(),
    )
    .await
    .unwrap();
    let id = created.id;
    // A refinement asked on a quoted passage.
    let first = turn(
        "t1",
        1,
        AnswerIntent::Correct,
        Some(quote(document, "Beta")),
    );
    let refined = NativeAnswerStore::refine(
        ctx.snapshot(),
        &owner,
        id,
        rev(1),
        first.clone(),
        "Alpha paragraph.\n\nGamma paragraph.".into(),
        write_limits(),
    )
    .await
    .unwrap();
    assert_eq!((refined.revision, refined.turn_count), (2, 1));
    // Retrying the committed turn returns its revision.
    let retried = NativeAnswerStore::refine(
        ctx.snapshot(),
        &owner,
        id,
        rev(1),
        first,
        "Alpha paragraph.\n\nGamma paragraph.".into(),
        write_limits(),
    )
    .await
    .unwrap();
    assert_eq!(retried, refined);
    // Another turn on the stale revision conflicts.
    assert!(matches!(
        NativeAnswerStore::refine(
            ctx.snapshot(),
            &owner,
            id,
            rev(1),
            turn("t2", 1, AnswerIntent::Expand, None),
            "other".into(),
            write_limits(),
        )
        .await,
        Err(AnswerStoreError::RevisionConflict {
            expected: 1,
            actual: 2
        })
    ));
    // The quote must be the passage of the revision the turn is asked on.
    assert!(matches!(
        NativeAnswerStore::refine(
            ctx.snapshot(),
            &owner,
            id,
            rev(2),
            turn(
                "t3",
                2,
                AnswerIntent::Clarify,
                Some(quote(document, "Beta"))
            ),
            "other".into(),
            write_limits(),
        )
        .await,
        Err(AnswerStoreError::QuoteMismatch)
    ));
    // A whole-document edit, then a replacement of a quoted passage.
    let edited = NativeAnswerStore::edit(
        ctx.snapshot(),
        &owner,
        id,
        EditAnswer {
            expected_revision: rev(2),
            edit: Some(AnswerEdit::Document("One.\n\nTwo.".into())),
            note: Some("rewrite".into()),
            references: None,
            turn_id: None,
            binding: Some("cli".into()),
            model: None,
        },
        write_limits(),
    )
    .await
    .unwrap();
    assert_eq!(
        (edited.revision, edited.document.as_str()),
        (3, "One.\n\nTwo.")
    );
    let replace = |expected, quote| EditAnswer {
        expected_revision: rev(expected),
        edit: Some(AnswerEdit::Replacement {
            quote,
            text: "Three".into(),
        }),
        note: None,
        references: None,
        turn_id: Some("edit-2".into()),
        binding: None,
        model: None,
    };
    assert!(matches!(
        NativeAnswerStore::edit(
            ctx.snapshot(),
            &owner,
            id,
            replace(3, quote("One.\n\nTwo!", "Two!")),
            write_limits(),
        )
        .await,
        Err(AnswerStoreError::QuoteMismatch)
    ));
    let replaced = NativeAnswerStore::edit(
        ctx.snapshot(),
        &owner,
        id,
        replace(3, quote("One.\n\nTwo.", "Two")),
        write_limits(),
    )
    .await
    .unwrap();
    assert_eq!(replaced.document, "One.\n\nThree.");
    assert_eq!((replaced.revision, replaced.turn_count), (4, 3));
    // Retrying the replacement returns it; a stale whole-document edit conflicts.
    let again = NativeAnswerStore::edit(
        ctx.snapshot(),
        &owner,
        id,
        replace(3, quote("One.\n\nTwo.", "Two")),
        write_limits(),
    )
    .await
    .unwrap();
    assert_eq!(again, replaced);
    assert!(matches!(
        NativeAnswerStore::edit(
            ctx.snapshot(),
            &owner,
            id,
            EditAnswer {
                expected_revision: rev(3),
                edit: Some(AnswerEdit::Document("stale".into())),
                note: None,
                references: None,
                turn_id: None,
                binding: None,
                model: None,
            },
            write_limits(),
        )
        .await,
        Err(AnswerStoreError::RevisionConflict { .. })
    ));

    let detail = NativeAnswerStore::get(ctx.snapshot(), &owner, id, full(), read_limits())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(detail.answer, replaced);
    let revisions = detail.revisions.unwrap();
    assert_eq!(
        revisions.iter().map(|r| r.revision).collect::<Vec<_>>(),
        [1, 2, 3, 4]
    );
    assert_eq!(revisions[0].change, AnswerChange::Created);
    assert_eq!(revisions[0].document, document);
    assert!(revisions.iter().all(|r| r.by == actor(&owner)));
    let thread = detail.thread.unwrap();
    assert_eq!(thread.len(), 4);
    assert!(
        matches!(&thread[0], AnswerThreadEntry::Question { question, .. }
        if question == "What are alpha and beta?")
    );
    let intents: Vec<_> = thread[1..]
        .iter()
        .map(|entry| match entry {
            AnswerThreadEntry::Turn { turn, .. } => (turn.intent, turn.reply.clone()),
            other => panic!("turn expected, got {other:?}"),
        })
        .collect();
    assert_eq!(
        intents,
        [
            (AnswerIntent::Correct, "reply t1".into()),
            (AnswerIntent::Edit, String::new()),
            (AnswerIntent::Edit, String::new()),
        ]
    );
    match &thread[3] {
        AnswerThreadEntry::Turn { turn, revision, .. } => {
            assert_eq!(*revision, 4);
            assert_eq!(turn.turn_id, "edit-2");
            assert_eq!(turn.quote.as_ref().unwrap().text, "Two");
            assert_eq!((turn.from_revision, turn.to_revision), (3, 4));
        }
        other => panic!("{other:?}"),
    }
    let plain = NativeAnswerStore::get(
        ctx.snapshot(),
        &owner,
        id,
        AnswerGetOptions::default(),
        read_limits(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(plain.revisions.is_none() && plain.thread.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delete_tombstones_and_lists_page_newest_first() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx);
    let owner = f.owner();
    let mut created = Vec::new();
    for n in 0..3 {
        created.push(
            NativeUserAnswerStore::create(
                ctx.snapshot(),
                &owner,
                new_answer(&format!("question {n}"), &format!("document {n}")),
                write_limits(),
            )
            .await
            .unwrap(),
        );
        tokio::time::sleep(Duration::from_millis(3)).await;
    }
    let first = NativeUserAnswerStore::list(ctx.snapshot(), &owner, page(0, 2), read_limits())
        .await
        .unwrap();
    assert_eq!(first.total, 3);
    assert_eq!(first.next_offset, Some(2));
    assert_eq!(
        first.answers.iter().map(|a| a.id).collect::<Vec<_>>(),
        [created[2].id, created[1].id]
    );
    let rest = NativeUserAnswerStore::list(ctx.snapshot(), &owner, page(2, 2), read_limits())
        .await
        .unwrap();
    assert_eq!(rest.answers.len(), 1);
    assert_eq!(rest.next_offset, None);

    let id = created[1].id;
    assert!(matches!(
        NativeUserAnswerStore::delete(ctx.snapshot(), &owner, id, rev(2), write_limits()).await,
        Err(AnswerStoreError::RevisionConflict { .. })
    ));
    let deleted = NativeUserAnswerStore::delete(ctx.snapshot(), &owner, id, rev(1), write_limits())
        .await
        .unwrap();
    assert_eq!(deleted.revision, 2);
    assert!(
        NativeUserAnswerStore::get(ctx.snapshot(), &owner, id, full(), read_limits())
            .await
            .unwrap()
            .is_none()
    );
    let history = NativeUserAnswerStore::history(ctx.snapshot(), &owner, id, read_limits())
        .await
        .unwrap()
        .unwrap();
    assert!(history.deleted);
    assert!(matches!(
        history.revisions.last().unwrap().change,
        AnswerChange::Deleted { .. }
    ));
    let listed = NativeUserAnswerStore::list(ctx.snapshot(), &owner, page(0, 10), read_limits())
        .await
        .unwrap();
    assert_eq!(listed.total, 2);
    assert!(listed.answers.iter().all(|a| a.id != id));
    assert!(matches!(
        NativeUserAnswerStore::delete(ctx.snapshot(), &owner, id, rev(2), write_limits()).await,
        Err(AnswerStoreError::NotFound)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn memory_and_answer_corpora_never_see_each_other() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx);
    let owner = f.owner();
    let answer = NativeAnswerStore::create(
        ctx.snapshot(),
        &owner,
        new_answer("Where is the needle?", "The needle is in the answer."),
        write_limits(),
    )
    .await
    .unwrap();
    let user_answer = NativeUserAnswerStore::create(
        ctx.snapshot(),
        &owner,
        new_answer("Where is the needle?", "The needle is in the USER answer."),
        write_limits(),
    )
    .await
    .unwrap();
    let memory = NativeMemoryStore::create(ctx.snapshot(), &owner, memory_input(), write_limits())
        .await
        .unwrap();
    let user_memory =
        NativeUserMemoryStore::create(ctx.snapshot(), &owner, memory_input(), write_limits())
            .await
            .unwrap();

    match NativeMemoryStore::observe_heads(ctx.snapshot(), &owner, head_limits())
        .await
        .unwrap()
    {
        MemoryHeadRead::Published { heads, .. } => {
            assert_eq!(heads.iter().map(|h| h.id).collect::<Vec<_>>(), [memory.id])
        }
        other => panic!("{other:?}"),
    }
    assert!(
        NativeMemoryStore::get(ctx.snapshot(), &owner, answer.id, read_limits())
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        NativeUserMemoryStore::get(ctx.snapshot(), &owner, user_answer.id, read_limits())
            .await
            .unwrap()
            .is_none()
    );
    for (store_answers, store_memory) in [
        (
            NativeAnswerStore::list(ctx.snapshot(), &owner, page(0, 10), read_limits())
                .await
                .unwrap(),
            memory.id,
        ),
        (
            NativeUserAnswerStore::list(ctx.snapshot(), &owner, page(0, 10), read_limits())
                .await
                .unwrap(),
            user_memory.id,
        ),
    ] {
        assert_eq!(store_answers.total, 1);
        assert!(store_answers.answers.iter().all(|a| a.id != store_memory));
    }
    assert!(
        NativeAnswerStore::get(
            ctx.snapshot(),
            &owner,
            memory.id,
            AnswerGetOptions::default(),
            read_limits()
        )
        .await
        .unwrap()
        .is_none()
    );
    // Full-text search stays in its corpus.
    let lexical = NativeAnswerStore::search_lexical(
        ctx.snapshot(),
        &owner,
        "needle",
        NonZeroUsize::new(10).unwrap(),
        read_limits(),
    )
    .await
    .unwrap();
    assert_eq!(
        lexical.hits.iter().map(|h| h.answer.id).collect::<Vec<_>>(),
        [answer.id]
    );
    match NativeMemoryStore::search_lexical(
        ctx.snapshot(),
        &owner,
        MemoryLexicalQuery {
            text: "needle".into(),
            filter: MemoryListFilter::default(),
            include_deleted_history: false,
            top_k: NonZeroUsize::new(10).unwrap(),
        },
        read_limits(),
    )
    .await
    .unwrap()
    {
        MemoryLexicalSearchRead::Published { hits, .. } => {
            assert_eq!(
                hits.iter().map(|h| h.current.id).collect::<Vec<_>>(),
                [memory.id]
            )
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_versions_keep_their_own_answers() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let mut f = Fixture::new(&ctx);
    let main = NativeAnswerStore::create(
        ctx.snapshot(),
        &f.owner(),
        new_answer("main question", "main document"),
        write_limits(),
    )
    .await
    .unwrap();
    f.select("feature");
    let owner = f.owner();
    let inherited = NativeAnswerStore::list(ctx.snapshot(), &owner, page(0, 10), read_limits())
        .await
        .unwrap();
    assert_eq!(
        inherited.answers.iter().map(|a| a.id).collect::<Vec<_>>(),
        [main.id]
    );
    let feature = NativeAnswerStore::create(
        ctx.snapshot(),
        &owner,
        new_answer("feature question", "feature document"),
        write_limits(),
    )
    .await
    .unwrap();
    assert_eq!(
        feature.scope,
        AnswerScope::Project {
            project_id: f.project_id(),
            version: "feature".into()
        }
    );
    let refined = NativeAnswerStore::refine(
        ctx.snapshot(),
        &owner,
        main.id,
        rev(1),
        turn("feature-turn", 1, AnswerIntent::Expand, None),
        "main document, refined on feature".into(),
        write_limits(),
    )
    .await
    .unwrap();
    assert_eq!(refined.revision, 2);
    let mut ids: Vec<_> =
        NativeAnswerStore::list(ctx.snapshot(), &owner, page(0, 10), read_limits())
            .await
            .unwrap()
            .answers
            .into_iter()
            .map(|a| a.id)
            .collect();
    ids.sort();
    let mut expected = vec![main.id, feature.id];
    expected.sort();
    assert_eq!(ids, expected);

    f.select("main");
    let owner = f.owner();
    let listed = NativeAnswerStore::list(ctx.snapshot(), &owner, page(0, 10), read_limits())
        .await
        .unwrap();
    assert_eq!(listed.answers.len(), 1);
    assert_eq!(listed.answers[0].id, main.id);
    assert_eq!(listed.answers[0].revision, 1);
    assert!(
        NativeAnswerStore::get(
            ctx.snapshot(),
            &owner,
            feature.id,
            AnswerGetOptions::default(),
            read_limits()
        )
        .await
        .unwrap()
        .is_none()
    );
}
