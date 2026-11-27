use super::*;
use graphit_core::file_io::SnapshotContext;
use graphit_records::reference_projection::*;
fn limits() -> TaskStoreReadLimits {
    read_limits()
}
fn query(focus: TaskReferenceRecord, size: usize) -> TaskReferencesQuery {
    TaskReferencesQuery {
        focus,
        page_size: NonZeroUsize::new(size).unwrap(),
        outgoing_cursor: None,
        incoming_cursor: None,
    }
}
fn candidate<'a>(kind: &'a str, id: &'a str, relation: &'a str) -> AuthoredReferenceEntry<'a> {
    AuthoredReferenceEntry::Tuple(ReferenceCandidate {
        target_type: kind,
        id,
        relation,
        scope: None,
        scope_id: None,
        context: None,
        field: None,
    })
}
fn pages(
    read: TaskReferencesRead,
) -> (
    TaskGeneration,
    TaskReferencePage,
    TaskReferencePage,
    TaskReferencesCoverage,
) {
    let TaskReferencesRead::Published {
        generation,
        outgoing,
        incoming,
        coverage,
        ..
    } = read
    else {
        panic!("published")
    };
    (generation, *outgoing, *incoming, coverage)
}
async fn refs(
    original: &Arc<SnapshotContext>,
    read: &graphit_auth::ProjectReadAdmission<'_>,
    focus: TaskReferenceRecord,
) -> (
    TaskGeneration,
    TaskReferencePage,
    TaskReferencePage,
    TaskReferencesCoverage,
) {
    pages(
        NativeTaskStore::references(original, read, query(focus, 100), limits())
            .await
            .unwrap(),
    )
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn references_actual_writes_reopen_structural_authored_duplicate_literal_scopes_and_resolution()
 {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, "main");
    let issuer = f.issuer(&ctx);
    let (bearer, registered_reference, _run) = f.issue(&issuer, &ctx);
    let grant = issuer
        .verify(
            bearer.expose_for_transport(),
            &registered_reference,
            f.scope(),
            &ctx,
        )
        .unwrap();
    let authority = ProjectRecordAuthority::new(&issuer);
    let read = authority
        .admit_read(&grant, &ctx, ProjectReadModule::Task)
        .unwrap();
    let write = authority
        .admit_write(&grant, &ctx, ProjectWriteOperation::Task)
        .unwrap();
    let empty = NativeTaskStore::create_session(
        ctx.snapshot(),
        &write,
        session_input("empty"),
        AuthoredReferencesField::Sequence(&[]),
        write_limits(),
    )
    .await
    .unwrap();
    let (_, outgoing, incoming, coverage) = refs(
        ctx.snapshot(),
        &read,
        TaskReferenceRecord::Session(empty.id),
    )
    .await;
    assert!(outgoing.complete && outgoing.results.is_empty() && incoming.complete);
    assert!(coverage.inbound_other_sources_not_qualified);
    let parent = NativeTaskStore::create_task(
        ctx.snapshot(),
        &write,
        task_input(empty.id, "parent"),
        AuthoredReferencesField::Omitted,
        write_limits(),
    )
    .await
    .unwrap();
    let dependency = NativeTaskStore::create_task(
        ctx.snapshot(),
        &write,
        task_input(empty.id, "dependency"),
        AuthoredReferencesField::Omitted,
        write_limits(),
    )
    .await
    .unwrap();
    let parent_id = serde_json::to_value(parent.specification.id)
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned();
    let foreign_id: graphit_core::project_identity::ProjectId =
        "01KSH1CRFFG8Z74B5ZS78WW809".parse().unwrap();
    let foreign_text = serde_json::to_value(foreign_id)
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned();
    let mut input = task_input(empty.id, "child");
    input.parent_id = Some(parent.specification.id);
    input.depends_on = vec![dependency.specification.id];
    let entries = [
        candidate("task", &parent_id, "  literal\nrelation "),
        candidate("task", &parent_id, "  literal\nrelation "),
        AuthoredReferenceEntry::Tuple(ReferenceCandidate {
            target_type: "knowledge",
            id: "Wiki",
            relation: "documents",
            scope: Some("user"),
            scope_id: Some("UserLiteral"),
            context: Some("Import@1"),
            field: Some(" body "),
        }),
        candidate("memory", "MemoryOpaque", "supports"),
        candidate("task", "opaque", "unresolved"),
        AuthoredReferenceEntry::Tuple(ReferenceCandidate {
            target_type: "task",
            id: &parent_id,
            relation: "foreign-project",
            scope: Some("project"),
            scope_id: Some(&foreign_text),
            context: None,
            field: None,
        }),
        AuthoredReferenceEntry::Tuple(ReferenceCandidate {
            target_type: "task",
            id: &parent_id,
            relation: "user-target",
            scope: Some("user"),
            scope_id: Some("UserLiteral"),
            context: None,
            field: None,
        }),
    ];
    let child = NativeTaskStore::create_task(
        ctx.snapshot(),
        &write,
        input,
        AuthoredReferencesField::Sequence(&entries),
        write_limits(),
    )
    .await
    .unwrap();
    assert_eq!(child.references.len(), 7);

    let (g, outgoing, _, _) = refs(
        ctx.snapshot(),
        &read,
        TaskReferenceRecord::Task(child.specification.id),
    )
    .await;
    assert_eq!(outgoing.total, 10);
    assert!(outgoing.complete);
    assert_eq!(
        outgoing
            .results
            .iter()
            .map(|e| e.reference.relation.as_str())
            .collect::<Vec<_>>(),
        vec![
            "session",
            "parent",
            "dependency",
            "  literal\nrelation ",
            "  literal\nrelation ",
            "documents",
            "supports",
            "unresolved",
            "foreign-project",
            "user-target"
        ]
    );
    assert_eq!(
        outgoing.results[0].provenance,
        TaskReferenceProvenance::Structural
    );
    assert_eq!(
        outgoing.results[3].provenance,
        TaskReferenceProvenance::Authored
    );
    assert!(
        matches!(outgoing.results[3].target_resolution, TaskReferenceResolution::Task { id, .. } if id == parent.specification.id)
    );
    assert!(
        matches!(outgoing.results[0].target_resolution, TaskReferenceResolution::Session { id, .. } if id == empty.id)
    );
    for i in 5..10 {
        assert_eq!(
            outgoing.results[i].target_resolution,
            TaskReferenceResolution::Unresolved
        );
    }
    assert_eq!(
        outgoing.results[5].reference.field.as_deref(),
        Some(" body ")
    );
    assert!(
        outgoing
            .results
            .iter()
            .all(|e| e.source_snapshot == g && e.source_revision == 1)
    );
    let (_, _, incoming, _) = refs(
        ctx.snapshot(),
        &read,
        TaskReferenceRecord::Task(parent.specification.id),
    )
    .await;
    assert_eq!(incoming.total, 3);
    assert_eq!(
        incoming
            .results
            .iter()
            .map(|e| e.ordinal)
            .collect::<Vec<_>>(),
        vec![1, 3, 4]
    );
    // Recreate actual admissions and reopen the SDK, without a cached observation.
    let fresh_cancel = Cancellation::default();
    let fresh = request(&fresh_cancel);
    let (bearer, _run) = f.issue_registered(&issuer, &fresh, &registered_reference);
    let fresh_grant = issuer
        .verify(
            bearer.expose_for_transport(),
            &registered_reference,
            f.scope(),
            &fresh,
        )
        .unwrap();
    let fresh_read = authority
        .admit_read(&fresh_grant, &fresh, ProjectReadModule::Task)
        .unwrap();
    let (again, outgoing_again, _, _) = refs(
        fresh.snapshot(),
        &fresh_read,
        TaskReferenceRecord::Task(child.specification.id),
    )
    .await;
    assert_eq!(again, g);
    assert_eq!(outgoing_again, outgoing);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn references_input_preflight_entire_batch_bounds_auth_and_no_birth() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, "main");
    admissions!(f, ctx, issuer, authority, grant, read, write);
    let valid = candidate("memory", "opaque", "supports");
    let invalid = [valid, AuthoredReferenceEntry::InvalidShape];
    let invalid_kind = [candidate("unknown", "id", "supports")];
    for field in [
        AuthoredReferencesField::Null,
        AuthoredReferencesField::NonSequence,
        AuthoredReferencesField::Sequence(&invalid),
        AuthoredReferencesField::Sequence(&invalid_kind),
    ] {
        assert!(
            NativeTaskStore::create_session(
                ctx.snapshot(),
                &write,
                session_input("bad"),
                field,
                write_limits()
            )
            .await
            .is_err()
        );
        assert!(!f.project.runtime_root().join("task").exists());
    }
    let mut bounded = write_limits();
    bounded.references.max_entries = NonZeroUsize::new(1).unwrap();
    assert!(
        NativeTaskStore::create_session(
            ctx.snapshot(),
            &write,
            session_input("entries"),
            AuthoredReferencesField::Sequence(&[valid, valid]),
            bounded
        )
        .await
        .is_err()
    );
    bounded = write_limits();
    bounded.references.max_text_bytes = NonZeroUsize::new(1).unwrap();
    assert!(
        NativeTaskStore::create_session(
            ctx.snapshot(),
            &write,
            session_input("text"),
            AuthoredReferencesField::Sequence(&[valid]),
            bounded
        )
        .await
        .is_err()
    );
    let other = Arc::new(SnapshotContext::new(
        Instant::now() + Duration::from_secs(60),
        Cancellation::default(),
    ));
    assert!(matches!(
        NativeTaskStore::create_session(
            &other,
            &write,
            session_input("wrong"),
            AuthoredReferencesField::Omitted,
            write_limits()
        )
        .await,
        Err(TaskStoreError::DifferentRequest)
    ));
    assert_eq!(
        NativeTaskStore::references(
            ctx.snapshot(),
            &read,
            query(
                TaskReferenceRecord::Task(TaskId::new(NonZeroU128::new(1).unwrap())),
                20
            ),
            limits()
        )
        .await
        .unwrap(),
        TaskReferencesRead::NoCorpus
    );
    cancel.cancel();
    assert!(
        NativeTaskStore::create_session(
            ctx.snapshot(),
            &write,
            session_input("cancelled"),
            AuthoredReferencesField::Omitted,
            write_limits()
        )
        .await
        .is_err()
    );
    assert!(
        NativeTaskStore::references(
            ctx.snapshot(),
            &read,
            query(
                TaskReferenceRecord::Task(TaskId::new(NonZeroU128::new(1).unwrap())),
                20
            ),
            limits()
        )
        .await
        .is_err()
    );
    assert!(!f.project.runtime_root().join("task").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn references_follow_every_write_and_omission_preserves_authored_edges() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, "main");
    admissions!(f, ctx, issuer, authority, grant, read, write);
    let session = NativeTaskStore::create_session(
        ctx.snapshot(),
        &write,
        session_input("generations"),
        AuthoredReferencesField::Omitted,
        write_limits(),
    )
    .await
    .unwrap();
    let authored = [candidate("memory", "kept", "supports")];
    let task = NativeTaskStore::create_task(
        ctx.snapshot(),
        &write,
        task_input(session.id, "generations"),
        AuthoredReferencesField::Sequence(&authored),
        write_limits(),
    )
    .await
    .unwrap();
    let focus = TaskReferenceRecord::Task(task.specification.id);
    let outgoing = |page: &TaskReferencePage| {
        page.results
            .iter()
            .map(|edge| (edge.reference.id.clone(), edge.source_revision))
            .collect::<Vec<_>>()
    };
    let (_, out, _, _) = refs(ctx.snapshot(), &read, focus).await;
    assert!(outgoing(&out).contains(&("kept".into(), 1)));
    // A progress note and a comment omit references: the authored edge survives.
    let NoteTarget::Task(noted) = note(
        &ctx,
        &write,
        task.specification.id,
        NoteKind::Progress,
        "Working",
    )
    .await
    else {
        panic!("task")
    };
    note(
        &ctx,
        &write,
        task.specification.id,
        NoteKind::Lesson,
        "Learned",
    )
    .await;
    let (_, out, _, _) = refs(ctx.snapshot(), &read, focus).await;
    assert!(outgoing(&out).contains(&("kept".into(), noted.specification.revision + 1)));
    // An explicit empty list clears authored edges; structural ones remain.
    let cleared = NativeTaskStore::update_task(
        ctx.snapshot(),
        &write,
        task.specification.id,
        TaskPatch::default(),
        AuthoredReferencesField::Sequence(&[]),
        write_limits(),
    )
    .await
    .unwrap();
    assert!(cleared.references.is_empty());
    let (_, out, _, _) = refs(ctx.snapshot(), &read, focus).await;
    assert!(!outgoing(&out).iter().any(|(id, _)| id == "kept"));
    assert!(
        out.results
            .iter()
            .all(|edge| edge.source_revision == cleared.specification.revision)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn references_closed_cursors_bind_pin_focus_direction_limits_and_allow_page_size_change() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, "main");
    admissions!(f, ctx, issuer, authority, grant, read, write);
    let entries = (0..25)
        .map(|_| candidate("memory", "opaque", "duplicate"))
        .collect::<Vec<_>>();
    let session = NativeTaskStore::create_session(
        ctx.snapshot(),
        &write,
        session_input("pages"),
        AuthoredReferencesField::Sequence(&entries),
        write_limits(),
    )
    .await
    .unwrap();
    let focus = TaskReferenceRecord::Session(session.id);
    let (_, first, _, _) = pages(
        NativeTaskStore::references(ctx.snapshot(), &read, query(focus, 20), limits())
            .await
            .unwrap(),
    );
    assert_eq!(first.results.len(), 20);
    assert_eq!(first.total, 25);
    let cursor = first.next_cursor.unwrap();
    let mut next = query(focus, 100);
    next.outgoing_cursor = Some(cursor.clone());
    let (_, second, _, _) = pages(
        NativeTaskStore::references(ctx.snapshot(), &read, next.clone(), limits())
            .await
            .unwrap(),
    );
    assert_eq!(
        second.results.iter().map(|e| e.ordinal).collect::<Vec<_>>(),
        vec![20, 21, 22, 23, 24]
    );
    assert!(second.next_cursor.is_none());
    let mut wrong = query(focus, 20);
    wrong.incoming_cursor = Some(cursor.clone());
    assert!(matches!(
        NativeTaskStore::references(ctx.snapshot(), &read, wrong, limits()).await,
        Err(TaskStoreError::InvalidCursor)
    ));
    let mut encoded = serde_json::to_value(&cursor).unwrap();
    encoded["unknown"] = serde_json::json!(true);
    assert!(serde_json::from_value::<TaskReferencesCursor>(encoded).is_err());
    let mut encoded = serde_json::to_value(&cursor).unwrap();
    encoded["binding"]["pin"]["unknown"] = serde_json::json!(true);
    assert!(serde_json::from_value::<TaskReferencesCursor>(encoded).is_err());
    let mut encoded = serde_json::to_value(&cursor).unwrap();
    encoded["offset"] = serde_json::json!(25);
    let equal = serde_json::from_value(encoded.clone()).unwrap();
    let mut equalq = query(focus, 20);
    equalq.outgoing_cursor = Some(equal);
    let (_, equal, _, _) = pages(
        NativeTaskStore::references(ctx.snapshot(), &read, equalq, limits())
            .await
            .unwrap(),
    );
    assert!(equal.results.is_empty() && equal.complete);
    encoded["offset"] = serde_json::json!(26);
    next.outgoing_cursor = Some(serde_json::from_value(encoded).unwrap());
    assert!(matches!(
        NativeTaskStore::references(ctx.snapshot(), &read, next.clone(), limits()).await,
        Err(TaskStoreError::InvalidCursor)
    ));
    next.outgoing_cursor = Some(cursor.clone());
    NativeTaskStore::create_session(
        ctx.snapshot(),
        &write,
        session_input("advance"),
        AuthoredReferencesField::Omitted,
        write_limits(),
    )
    .await
    .unwrap();
    assert!(matches!(
        NativeTaskStore::references(ctx.snapshot(), &read, next, limits()).await,
        Err(TaskStoreError::InvalidCursor)
    ));
    let other = Fixture::new(&ctx, "main");
    let otherissuer = other.issuer(&ctx);
    let (bearer, reference, _run) = other.issue(&otherissuer, &ctx);
    let othergrant = otherissuer
        .verify(
            bearer.expose_for_transport(),
            &reference,
            other.scope(),
            &ctx,
        )
        .unwrap();
    let otherauthority = ProjectRecordAuthority::new(&otherissuer);
    let otherread = otherauthority
        .admit_read(&othergrant, &ctx, ProjectReadModule::Task)
        .unwrap();
    let mut absent = query(focus, 20);
    absent.outgoing_cursor = Some(cursor);
    assert!(matches!(
        NativeTaskStore::references(ctx.snapshot(), &otherread, absent, limits()).await,
        Err(TaskStoreError::InvalidCursor)
    ));
    assert!(!other.project.runtime_root().join("task").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn references_full_eof_and_named_source_version() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, "feature/records");
    admissions!(f, ctx, issuer, authority, grant, read, write);
    let entries = [candidate("task", "opaque", "incoming-unresolved")];
    let session = NativeTaskStore::create_session(
        ctx.snapshot(),
        &write,
        session_input("named"),
        AuthoredReferencesField::Sequence(&entries),
        write_limits(),
    )
    .await
    .unwrap();
    let focus = TaskReferenceRecord::Session(session.id);
    let (g, _, _, _) = refs(ctx.snapshot(), &read, focus).await;
    assert!(g.physical_branch.is_some());
    assert!(matches!(
        NativeTaskStore::references(
            ctx.snapshot(),
            &read,
            query(
                TaskReferenceRecord::Task(TaskId::new(NonZeroU128::new(1).unwrap())),
                20
            ),
            limits()
        )
        .await,
        Err(TaskStoreError::MissingTask)
    ));
    assert!(matches!(
        NativeTaskStore::references(
            ctx.snapshot(),
            &read,
            query(
                TaskReferenceRecord::Session(SessionId::new(NonZeroU128::new(1).unwrap())),
                20
            ),
            limits()
        )
        .await,
        Err(TaskStoreError::MissingSession)
    ));
    assert!(
        NativeTaskStore::references(ctx.snapshot(), &read, query(focus, 101), limits())
            .await
            .is_err()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn references_incoming_stable_source_order_across_pages_same_actual_pin() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, "main");
    admissions!(f, ctx, issuer, authority, grant, read, write);
    let session = NativeTaskStore::create_session(
        ctx.snapshot(),
        &write,
        session_input("s"),
        AuthoredReferencesField::Omitted,
        write_limits(),
    )
    .await
    .unwrap();
    let focus = NativeTaskStore::create_task(
        ctx.snapshot(),
        &write,
        task_input(session.id, "focus"),
        AuthoredReferencesField::Omitted,
        write_limits(),
    )
    .await
    .unwrap();
    let id = serde_json::to_value(focus.specification.id)
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned();
    let entries = [
        candidate("task", &id, "duplicate"),
        candidate("task", &id, "duplicate"),
    ];
    let mut expected = Vec::new();
    for key in ["one", "two"] {
        let task = NativeTaskStore::create_task(
            ctx.snapshot(),
            &write,
            task_input(session.id, key),
            AuthoredReferencesField::Sequence(&entries),
            write_limits(),
        )
        .await
        .unwrap();
        let source = TaskReferenceRecord::Task(task.specification.id);
        let sid = serde_json::to_value(task.specification.id)
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned();
        expected.push(((0, sid), source, vec![1, 2]));
        let session = NativeTaskStore::create_session(
            ctx.snapshot(),
            &write,
            session_input(key),
            AuthoredReferencesField::Sequence(&entries),
            write_limits(),
        )
        .await
        .unwrap();
        let source = TaskReferenceRecord::Session(session.id);
        let sid = serde_json::to_value(session.id)
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned();
        expected.push(((1, sid), source, vec![0, 1]));
    }
    expected.sort_by(|a, b| a.0.cmp(&b.0));
    let expected = expected
        .into_iter()
        .flat_map(|(_, s, ordinals)| ordinals.into_iter().map(move |ordinal| (s, ordinal)))
        .collect::<Vec<_>>();
    let mut actual = Vec::new();
    let mut q = query(TaskReferenceRecord::Task(focus.specification.id), 2);
    let mut pin = None;
    loop {
        let (g, _, incoming, _) = pages(
            NativeTaskStore::references(ctx.snapshot(), &read, q.clone(), limits())
                .await
                .unwrap(),
        );
        if let Some(pin) = &pin {
            assert_eq!(&g, pin)
        } else {
            pin = Some(g.clone())
        };
        assert_eq!(incoming.total, 8);
        assert!(incoming.complete);
        for e in incoming.results {
            assert_eq!(e.source_snapshot, g);
            actual.push((e.source, e.ordinal));
        }
        if let Some(cursor) = incoming.next_cursor {
            q.incoming_cursor = Some(cursor)
        } else {
            break;
        }
    }
    assert_eq!(actual, expected);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn references_actual_expired_original_denies_before_read_and_cursor_root_and_focus_are_bound()
{
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, "main");
    let issuer = f.issuer(&ctx);
    let (bearer, registered_reference, _run) = f.issue(&issuer, &ctx);
    let grant = issuer
        .verify(
            bearer.expose_for_transport(),
            &registered_reference,
            f.scope(),
            &ctx,
        )
        .unwrap();
    let authority = ProjectRecordAuthority::new(&issuer);
    let read = authority
        .admit_read(&grant, &ctx, ProjectReadModule::Task)
        .unwrap();
    let write = authority
        .admit_write(&grant, &ctx, ProjectWriteOperation::Task)
        .unwrap();
    let entries = (0..21)
        .map(|_| candidate("memory", "id", "supports"))
        .collect::<Vec<_>>();
    let session = NativeTaskStore::create_session(
        ctx.snapshot(),
        &write,
        session_input("binding"),
        AuthoredReferencesField::Sequence(&entries),
        write_limits(),
    )
    .await
    .unwrap();
    let focus = TaskReferenceRecord::Session(session.id);
    let (_, page, _, _) = pages(
        NativeTaskStore::references(ctx.snapshot(), &read, query(focus, 20), limits())
            .await
            .unwrap(),
    );
    let cursor = page.next_cursor.unwrap();
    for kind in 0..4 {
        let mut encoded = serde_json::to_value(&cursor).unwrap();
        match kind {
            0 => {
                encoded["binding"]["root"] = serde_json::to_value(
                    graphit_core::native_path::NativePath::new(f.root.join("other")).unwrap(),
                )
                .unwrap()
            }
            1 => encoded["binding"]["project_version"] = serde_json::json!("other"),
            2 => {
                encoded["binding"]["focus"] = serde_json::to_value(TaskReferenceRecord::Session(
                    SessionId::new(NonZeroU128::new(1).unwrap()),
                ))
                .unwrap()
            }
            _ => encoded["binding"]["pin"]["physical_branch"] = serde_json::json!("other"),
        };
        let altered = serde_json::from_value(encoded).unwrap();
        let mut q = query(focus, 20);
        q.outgoing_cursor = Some(altered);
        assert!(matches!(
            NativeTaskStore::references(ctx.snapshot(), &read, q, limits()).await,
            Err(TaskStoreError::InvalidCursor)
        ));
    }
    let short_cancel = Cancellation::default();
    let deadline = Instant::now() + Duration::from_secs(1);
    let short = request_until(&short_cancel, deadline);
    let (bearer, _run) = f.issue_registered(&issuer, &short, &registered_reference);
    let short_grant = issuer
        .verify(
            bearer.expose_for_transport(),
            &registered_reference,
            f.scope(),
            &short,
        )
        .unwrap();
    let short_read = authority
        .admit_read(&short_grant, &short, ProjectReadModule::Task)
        .unwrap();
    tokio::time::sleep_until(deadline.into()).await;
    assert!(
        NativeTaskStore::references(short.snapshot(), &short_read, query(focus, 20), limits())
            .await
            .is_err()
    );
}
