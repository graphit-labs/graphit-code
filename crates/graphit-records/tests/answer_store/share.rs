use super::*;

async fn refined_user_answer(
    ctx: &RequestContext<'_>,
    owner: &graphit_auth::Principal,
    question: &str,
) -> Answer {
    let created = NativeUserAnswerStore::create(
        ctx.snapshot(),
        owner,
        new_answer(question, "first draft"),
        write_limits(),
    )
    .await
    .unwrap();
    NativeUserAnswerStore::refine(
        ctx.snapshot(),
        owner,
        created.id,
        rev(1),
        turn("t1", 1, AnswerIntent::Expand, None),
        "second draft".into(),
        write_limits(),
    )
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn share_and_unshare_move_the_whole_history_and_retry_idempotently() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx);
    let owner = f.owner();
    let colleague = f.colleague();
    assert_ne!(actor(&owner), actor(&colleague));
    let private = refined_user_answer(&ctx, &owner, "Why share?").await;
    let id = private.id;

    assert!(matches!(
        NativeUserAnswerStore::share(ctx.snapshot(), &owner, &owner, id, rev(1), write_limits())
            .await,
        Err(AnswerStoreError::RevisionConflict {
            expected: 1,
            actual: 2
        })
    ));
    let shared =
        NativeUserAnswerStore::share(ctx.snapshot(), &owner, &owner, id, rev(2), write_limits())
            .await
            .unwrap();
    assert_eq!(shared.id, id);
    assert_eq!(shared.revision, 3);
    assert_eq!(shared.document, "second draft");
    assert_eq!(shared.turn_count, 1);
    assert_eq!(shared.created_by, private.created_by);
    assert_eq!(shared.created_at, private.created_at);
    let from = shared.shared_from.clone().unwrap();
    assert_eq!(from.user_answer_id, id.to_string());
    assert_eq!(from.user_revision, 2);
    assert_eq!(from.shared_by, actor(&owner));
    assert!(matches!(shared.scope, AnswerScope::Project { .. }));

    // The USER original is tombstoned; its history names the share.
    assert!(
        NativeUserAnswerStore::get(ctx.snapshot(), &owner, id, full(), read_limits())
            .await
            .unwrap()
            .is_none()
    );
    let user_history = NativeUserAnswerStore::history(ctx.snapshot(), &owner, id, read_limits())
        .await
        .unwrap()
        .unwrap();
    assert!(user_history.deleted);
    match &user_history.revisions.last().unwrap().change {
        AnswerChange::Deleted { reason } => {
            assert_eq!(reason, &format!("shared:{}:main:{id}", f.project_id()))
        }
        other => panic!("{other:?}"),
    }
    // The project copy carries every revision with its original actor, plus the share.
    let detail = NativeAnswerStore::get(ctx.snapshot(), &colleague, id, full(), read_limits())
        .await
        .unwrap()
        .unwrap();
    let revisions = detail.revisions.unwrap();
    assert_eq!(revisions.len(), 3);
    assert_eq!(revisions[0].change, AnswerChange::Created);
    assert!(matches!(&revisions[1].change, AnswerChange::Turn { turn } if turn.turn_id == "t1"));
    match &revisions[2].change {
        AnswerChange::Share { share } => {
            assert_eq!(share.action, AnswerShareAction::Shared);
            assert_eq!(share.by, actor(&owner));
            assert_eq!(share.source_revision, 2);
            assert_eq!(share.project_id, f.project_id());
        }
        other => panic!("{other:?}"),
    }
    assert!(revisions.iter().all(|r| r.by == actor(&owner)));
    let thread = detail.thread.unwrap();
    assert!(matches!(
        thread.last().unwrap(),
        AnswerThreadEntry::Share { .. }
    ));

    // Retrying the share returns the shared Answer.
    let retried =
        NativeUserAnswerStore::share(ctx.snapshot(), &owner, &owner, id, rev(2), write_limits())
            .await
            .unwrap();
    assert_eq!(retried, shared);

    // A colleague refines the shared Answer; only the sharer may unshare it.
    let refined = NativeAnswerStore::refine(
        ctx.snapshot(),
        &colleague,
        id,
        rev(3),
        turn("t2", 3, AnswerIntent::Correct, None),
        "third draft".into(),
        write_limits(),
    )
    .await
    .unwrap();
    assert_eq!(refined.updated_by, actor(&colleague));
    assert!(matches!(
        NativeAnswerStore::unshare(
            ctx.snapshot(),
            &colleague,
            &colleague,
            id,
            rev(4),
            write_limits()
        )
        .await,
        Err(AnswerStoreError::NotSharer)
    ));
    assert!(matches!(
        NativeAnswerStore::unshare(ctx.snapshot(), &owner, &owner, id, rev(3), write_limits())
            .await,
        Err(AnswerStoreError::RevisionConflict { .. })
    ));
    let back =
        NativeAnswerStore::unshare(ctx.snapshot(), &owner, &owner, id, rev(4), write_limits())
            .await
            .unwrap();
    assert_eq!(back.id, id);
    assert_eq!(back.scope, AnswerScope::User);
    assert_eq!(back.revision, 5);
    assert_eq!(back.document, "third draft");
    assert!(back.shared_from.is_none());
    let retried =
        NativeAnswerStore::unshare(ctx.snapshot(), &owner, &owner, id, rev(4), write_limits())
            .await
            .unwrap();
    assert_eq!(retried, back);
    let project_history = NativeAnswerStore::history(ctx.snapshot(), &owner, id, read_limits())
        .await
        .unwrap()
        .unwrap();
    assert!(project_history.deleted);
    assert!(matches!(&project_history.revisions.last().unwrap().change,
        AnswerChange::Deleted { reason } if reason == &format!("unshared:{id}")));
    let user_history = NativeUserAnswerStore::history(ctx.snapshot(), &owner, id, read_limits())
        .await
        .unwrap()
        .unwrap();
    assert!(!user_history.deleted);
    assert_eq!(
        user_history
            .revisions
            .iter()
            .map(|r| r.by.clone())
            .collect::<Vec<_>>(),
        [
            actor(&owner),
            actor(&owner),
            actor(&owner),
            actor(&colleague),
            actor(&owner)
        ]
    );
    assert!(matches!(&user_history.revisions[4].change,
        AnswerChange::Share { share } if share.action == AnswerShareAction::Unshared
            && share.source_revision == 4));
    // The colleague's USER scope never saw it.
    assert!(
        NativeUserAnswerStore::get(ctx.snapshot(), &colleague, id, full(), read_limits())
            .await
            .unwrap()
            .is_none()
    );

    // Sharing again reuses the id and replaces the tombstoned project copy.
    let reshared =
        NativeUserAnswerStore::share(ctx.snapshot(), &owner, &owner, id, rev(5), write_limits())
            .await
            .unwrap();
    assert_eq!(reshared.revision, 6);
    assert_eq!(reshared.document, "third draft");
    let history = NativeAnswerStore::history(ctx.snapshot(), &owner, id, read_limits())
        .await
        .unwrap()
        .unwrap();
    assert!(!history.deleted);
    assert_eq!(history.revisions.len(), 6);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn share_listing_reports_private_and_shared_answers() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx);
    let owner = f.owner();
    let colleague = f.colleague();
    let kept = refined_user_answer(&ctx, &owner, "kept private").await;
    tokio::time::sleep(Duration::from_millis(3)).await;
    let moved = refined_user_answer(&ctx, &owner, "moved to the project").await;
    let deleted = refined_user_answer(&ctx, &owner, "deleted").await;
    NativeUserAnswerStore::delete(ctx.snapshot(), &owner, deleted.id, rev(2), write_limits())
        .await
        .unwrap();
    let shared = NativeUserAnswerStore::share(
        ctx.snapshot(),
        &owner,
        &owner,
        moved.id,
        rev(2),
        write_limits(),
    )
    .await
    .unwrap();
    let theirs = NativeAnswerStore::create(
        ctx.snapshot(),
        &colleague,
        new_answer("created in the project", "not shared"),
        write_limits(),
    )
    .await
    .unwrap();

    let all = NativeUserAnswerStore::shares(
        ctx.snapshot(),
        &owner,
        Some(&owner),
        AnswerShareFilter::All,
        page(0, 10),
        read_limits(),
    )
    .await
    .unwrap();
    assert_eq!(all.mine_total, 2);
    let state = |id| {
        all.mine
            .iter()
            .find(|s| s.answer.id == id)
            .map(|s| s.state.clone())
    };
    assert_eq!(state(kept.id), Some(AnswerShareState::Private));
    assert!(
        matches!(state(moved.id), Some(AnswerShareState::Shared { project_id, project_version, .. })
        if project_id == f.project_id() && project_version == "main")
    );
    assert_eq!(state(deleted.id), None);
    assert_eq!(all.project_total, 1);
    assert_eq!(all.project[0].answer.id, shared.id);
    assert_eq!(all.project[0].shared_by, actor(&owner));
    assert!(all.project.iter().all(|p| p.answer.id != theirs.id));

    let private = NativeUserAnswerStore::shares(
        ctx.snapshot(),
        &owner,
        Some(&owner),
        AnswerShareFilter::Private,
        page(0, 10),
        read_limits(),
    )
    .await
    .unwrap();
    assert_eq!(
        private.mine.iter().map(|s| s.answer.id).collect::<Vec<_>>(),
        [kept.id]
    );
    assert!(private.project.is_empty());
    let shared_only = NativeUserAnswerStore::shares(
        ctx.snapshot(),
        &owner,
        None,
        AnswerShareFilter::Shared,
        page(0, 10),
        read_limits(),
    )
    .await
    .unwrap();
    assert_eq!(
        shared_only
            .mine
            .iter()
            .map(|s| s.answer.id)
            .collect::<Vec<_>>(),
        [moved.id]
    );
    assert_eq!(shared_only.project_total, 0);
    // A colleague sees the project's shared Answers, none of the owner's private ones.
    let theirs_listing = NativeUserAnswerStore::shares(
        ctx.snapshot(),
        &colleague,
        Some(&colleague),
        AnswerShareFilter::All,
        page(0, 10),
        read_limits(),
    )
    .await
    .unwrap();
    assert_eq!(theirs_listing.mine_total, 0);
    assert_eq!(theirs_listing.project_total, 1);
}
