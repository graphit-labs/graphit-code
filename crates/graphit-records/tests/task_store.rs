#[path = "task_store/fixture.rs"]
mod fixture;
use fixture::*;
use graphit_auth::{AuthError, Permission, ProjectSelection};
use graphit_core::module_settings::Module;
use graphit_core::{file_io::SnapshotContext, file_lock::Cancellation};
use graphit_hub::{native::Role, policy::RequestContext};
use graphit_records::{
    gates::TaskStatus,
    reference_projection::AuthoredReferencesField,
    task_spec::{FieldUpdate, TaskId},
    task_store::*,
};
use std::{
    num::{NonZeroU128, NonZeroUsize},
    sync::Arc,
    time::{Duration, Instant},
};

pub(crate) fn session_input(key: &str) -> NewSession {
    NewSession {
        title: format!("Session {key}"),
        description: "Current demand".into(),
        strategy: "Implement actual product".into(),
    }
}
pub(crate) fn task_input(session: SessionId, key: &str) -> NewTask {
    NewTask {
        session_id: session,
        parent_id: None,
        depends_on: vec![],
        title: format!("Task {key}"),
        description: "Actual work".into(),
        task_type: "feature".into(),
        priority: 2,
        schedule: None,
        acceptance: vec!["System produces the requested result".into()],
        commit: None,
    }
}
pub(crate) fn status(status: TaskStatus) -> TaskPatch {
    TaskPatch {
        status: Some(status),
        ..TaskPatch::default()
    }
}
/// Set a task's status through the ordinary save path.
pub(crate) async fn set_status(
    ctx: &RequestContext<'_>,
    write: &graphit_auth::Principal,
    id: TaskId,
    next: TaskStatus,
) -> Task {
    NativeTaskStore::update_task(
        ctx.snapshot(),
        write,
        id,
        status(next),
        AuthoredReferencesField::Omitted,
        write_limits(),
    )
    .await
    .unwrap()
}
pub(crate) async fn note(
    ctx: &RequestContext<'_>,
    write: &graphit_auth::Principal,
    id: impl Into<RecordId>,
    kind: NoteKind,
    body: &str,
) -> NoteTarget {
    NativeTaskStore::add_note(
        ctx.snapshot(),
        write,
        id.into(),
        Note {
            kind,
            body: body.into(),
            next_step: None,
        },
        AuthoredReferencesField::Omitted,
        write_limits(),
    )
    .await
    .unwrap()
}
pub(crate) async fn get(
    ctx: &RequestContext<'_>,
    read: &graphit_auth::Principal,
    id: impl Into<RecordId>,
) -> RecordRead {
    NativeTaskStore::read_record(
        ctx.snapshot(),
        read,
        RecordGet {
            id: id.into(),
            history: true,
            comments: true,
        },
        read_limits(),
    )
    .await
    .unwrap()
    .unwrap()
}
pub(crate) fn task_read(read: RecordRead) -> TaskRead {
    match read {
        RecordRead::Task(read) => *read,
        RecordRead::Session(_) => panic!("expected a task"),
    }
}
/// The installation owner in the fixture project; `$read` and `$write` are the same principal.
macro_rules! admissions {
    ($f:ident,$issuer:ident,$read:ident,$write:ident) => {
        let $issuer = $f.issuer();
        let $read = $f.principal(&$issuer);
        let $write = $read.clone();
    };
}

fn uri(f: &Fixture) -> String {
    url::Url::from_file_path(f.project.runtime_root().join("task/index.lance"))
        .unwrap()
        .to_string()
}
async fn version(f: &Fixture) -> u64 {
    let dataset = lance::dataset::builder::DatasetBuilder::from_uri(uri(f))
        .load()
        .await
        .unwrap();
    dataset.version().version
}
/// Rewrite selected columns of one physical row, as an older binary would have written it.
async fn replace_row(
    f: &Fixture,
    key: &str,
    text: &[(&str, Option<&str>)],
    numbers: &[(&str, Option<u64>)],
) {
    use arrow_array::{RecordBatch, StringArray, UInt64Array};
    use arrow_schema::Schema;
    use futures::TryStreamExt;
    use graphit_data::lance_branch_store::LanceBranchStore;
    let dataset = lance::dataset::builder::DatasetBuilder::from_uri(uri(f))
        .load()
        .await
        .unwrap();
    let schema = Arc::new(Schema::from(dataset.schema()));
    let store = LanceBranchStore::open(&uri(f), schema, None).await.unwrap();
    let pin = store.capture_target(None).await.unwrap();
    let mut scan = pin.scan();
    scan.filter(&format!("row_key = '{key}'")).unwrap();
    let mut stream = scan.try_into_stream().await.unwrap();
    let batch = stream.try_next().await.unwrap().unwrap();
    assert_eq!(batch.num_rows(), 1);
    let schema = batch.schema();
    let mut columns = batch.columns().to_vec();
    for (name, value) in text {
        columns[schema.index_of(name).unwrap()] = Arc::new(StringArray::from(vec![*value]));
    }
    for (name, value) in numbers {
        columns[schema.index_of(name).unwrap()] = Arc::new(UInt64Array::from(vec![*value]));
    }
    let patch = RecordBatch::try_new(schema, columns).unwrap();
    pin.prepare_merge(vec![patch], vec!["row_key".into()])
        .await
        .unwrap()
        .commit()
        .await
        .unwrap();
}
async fn replace_current_text(f: &Fixture, key: &str, changes: &[(&str, &str)]) {
    let text: Vec<_> = changes.iter().map(|(n, v)| (*n, Some(*v))).collect();
    replace_row(f, key, &text, &[]).await;
}
async fn payload(f: &Fixture, key: &str) -> serde_json::Value {
    use futures::TryStreamExt;
    let dataset = lance::dataset::builder::DatasetBuilder::from_uri(uri(f))
        .load()
        .await
        .unwrap();
    let mut scan = dataset.scan();
    scan.filter(&format!("row_key = '{key}'")).unwrap();
    scan.project(&["payload"]).unwrap();
    let batch = scan
        .try_into_stream()
        .await
        .unwrap()
        .try_next()
        .await
        .unwrap()
        .unwrap();
    let text = batch
        .column(0)
        .as_any()
        .downcast_ref::<arrow_array::StringArray>()
        .unwrap()
        .value(0)
        .to_owned();
    serde_json::from_str(&text).unwrap()
}
/// The private fields behind an opaque cursor string.
pub(crate) fn fields(cursor: &impl serde::Serialize) -> serde_json::Value {
    let text = serde_json::to_value(cursor).unwrap();
    graphit_core::opaque_cursor::decode(text.as_str().unwrap()).unwrap()
}
pub(crate) fn opaque(fields: &serde_json::Value) -> serde_json::Value {
    serde_json::Value::String(graphit_core::opaque_cursor::encode(fields))
}
fn ulid(id: impl serde::Serialize) -> String {
    serde_json::to_value(id)
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dates_dependencies_catalogue_and_session_heads() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, "main");
    admissions!(f, issuer, read, write);
    assert_eq!(
        NativeTaskStore::read_view(ctx.snapshot(), &read, read_limits())
            .await
            .unwrap(),
        TaskReadView::NoCorpus
    );
    assert!(!f.project.runtime_root().join("task").exists());
    let session = NativeTaskStore::create_session(
        ctx.snapshot(),
        &write,
        session_input("session"),
        AuthoredReferencesField::Omitted,
        write_limits(),
    )
    .await
    .unwrap();
    // No idempotency keys: a repeated create is a second record.
    let second = NativeTaskStore::create_session(
        ctx.snapshot(),
        &write,
        session_input("session"),
        AuthoredReferencesField::Omitted,
        write_limits(),
    )
    .await
    .unwrap();
    assert_ne!(session.id, second.id);
    let mut tasks = vec![];
    for (i, schedule) in [
        "null",
        r#"{"start_date":"2028-02-29"}"#,
        r#"{"start_date":"2026-01-31","end_date":"2026-02-02","due_date":"2026-02-05"}"#,
        r#"{"due_date":"2026-12-31"}"#,
    ]
    .iter()
    .enumerate()
    {
        let mut input = task_input(session.id, &format!("t{i}"));
        input.schedule = serde_json::from_str(schedule).unwrap();
        if let Some(previous) = tasks.first() {
            input.depends_on.push(*previous);
        }
        let task = NativeTaskStore::create_task(
            ctx.snapshot(),
            &write,
            input.clone(),
            AuthoredReferencesField::Omitted,
            write_limits(),
        )
        .await
        .unwrap();
        assert_eq!(task.specification.schedule, input.schedule);
        tasks.push(task.specification.id);
        let read = task_read(get(&ctx, &read, task.specification.id).await);
        assert_eq!(read.task, task);
        assert_eq!(read.ready, i == 0);
        let history = read.history.unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].kind, "created");
        assert_eq!(history[0].actor.len(), 26);
    }
    let TaskReadView::Published {
        generation,
        tasks: heads,
        sessions,
    } = NativeTaskStore::read_view(ctx.snapshot(), &read, read_limits())
        .await
        .unwrap()
    else {
        panic!("published view")
    };
    assert!(generation.version > 1);
    assert_eq!(heads.len(), 4);
    assert_eq!(sessions.len(), 2);
    let head = sessions.iter().find(|s| s.id == session.id).unwrap();
    assert_eq!((head.completed_tasks, head.total_tasks), (0, 4));
    assert_eq!(heads.iter().filter(|t| t.ready).count(), 1);
    let first = NativeTaskStore::catalogue(
        ctx.snapshot(),
        &read,
        read_limits(),
        CatalogueFilter::default(),
        NonZeroUsize::new(2).unwrap(),
        None,
    )
    .await
    .unwrap();
    assert_eq!(first.results.len(), 2);
    // The cursor is an opaque string on the wire.
    let wire = serde_json::to_value(first.next_cursor.as_ref().unwrap()).unwrap();
    assert!(wire.is_string());
    let cursor: CatalogueCursor = serde_json::from_value(wire).unwrap();
    let second = NativeTaskStore::catalogue(
        ctx.snapshot(),
        &read,
        read_limits(),
        CatalogueFilter::default(),
        NonZeroUsize::new(2).unwrap(),
        Some(&cursor),
    )
    .await
    .unwrap();
    assert_eq!(second.results.len(), 2);
    assert!(second.next_cursor.is_none());
    assert!(
        first
            .results
            .iter()
            .all(|x| !second.results.iter().any(|y| x.id == y.id))
    );
    let blocked = NativeTaskStore::catalogue(
        ctx.snapshot(),
        &read,
        read_limits(),
        CatalogueFilter {
            blocked: Some(true),
            ..CatalogueFilter::default()
        },
        NonZeroUsize::new(10).unwrap(),
        None,
    )
    .await
    .unwrap();
    assert_eq!(blocked.results.len(), 3);
    assert!(serde_json::from_value::<CatalogueCursor>(serde_json::json!("not-a-cursor")).is_err());
    let RecordRead::Session(read_session) = get(&ctx, &read, session.id).await else {
        panic!("session")
    };
    assert_eq!(read_session.session, session);
    assert_eq!(
        read_session.tasks.iter().map(|t| t.id).collect::<Vec<_>>(),
        tasks
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn last_write_wins_status_notes_comments_and_history() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, "main");
    admissions!(f, issuer, read, write);
    let session = NativeTaskStore::create_session(
        ctx.snapshot(),
        &write,
        session_input("lww"),
        AuthoredReferencesField::Omitted,
        write_limits(),
    )
    .await
    .unwrap();
    let first = NativeTaskStore::create_task(
        ctx.snapshot(),
        &write,
        task_input(session.id, "first"),
        AuthoredReferencesField::Omitted,
        write_limits(),
    )
    .await
    .unwrap();
    let mut dependent = task_input(session.id, "dependent");
    dependent.depends_on = vec![first.specification.id];
    dependent.acceptance = vec![];
    let dependent = NativeTaskStore::create_task(
        ctx.snapshot(),
        &write,
        dependent,
        AuthoredReferencesField::Omitted,
        write_limits(),
    )
    .await
    .unwrap();
    // Zero acceptance items are valid; a blocked task can still be started.
    assert!(dependent.specification.checks.is_empty());
    assert!(!task_read(get(&ctx, &read, dependent.specification.id).await).ready);

    // Starting records the actor; nothing is exclusive.
    let started = set_status(&ctx, &write, first.specification.id, TaskStatus::InProgress).await;
    assert_eq!(started.status, TaskStatus::InProgress);
    assert_eq!(started.ownership.owner.as_deref().map(str::len), Some(26));
    assert!(started.ownership.claimed_at.is_some());
    assert_eq!(started.specification.revision, 2);

    // An unchanged patch publishes nothing.
    let before = version(&f).await;
    let same = set_status(&ctx, &write, first.specification.id, TaskStatus::InProgress).await;
    assert_eq!(same, started);
    assert_eq!(version(&f).await, before);

    // Field edits, acceptance replacement and clearing optional values.
    let edited = NativeTaskStore::update_task(
        ctx.snapshot(),
        &write,
        first.specification.id,
        TaskPatch {
            title: Some("  Renamed  ".into()),
            priority: Some(4),
            acceptance: Some(vec!["One".into(), "Two".into()]),
            flagged: Some(true),
            commit: FieldUpdate::Set(Some("a".repeat(40))),
            schedule: FieldUpdate::Set(
                serde_json::from_str(r#"{"due_date":"2027-01-01"}"#).unwrap(),
            ),
            ..TaskPatch::default()
        },
        AuthoredReferencesField::Omitted,
        write_limits(),
    )
    .await
    .unwrap();
    assert_eq!(edited.specification.title, "Renamed");
    assert_eq!(
        edited.specification.acceptance().collect::<Vec<_>>(),
        ["One", "Two"]
    );
    assert!(edited.flagged);
    let cleared = NativeTaskStore::update_task(
        ctx.snapshot(),
        &write,
        first.specification.id,
        TaskPatch {
            commit: FieldUpdate::Set(None),
            schedule: FieldUpdate::Set(None),
            flagged: Some(false),
            ..TaskPatch::default()
        },
        AuthoredReferencesField::Omitted,
        write_limits(),
    )
    .await
    .unwrap();
    assert_eq!(cleared.commit, None);
    assert_eq!(cleared.specification.schedule, None);
    for invalid in [
        TaskPatch {
            title: Some(" ".into()),
            ..TaskPatch::default()
        },
        TaskPatch {
            priority: Some(5),
            ..TaskPatch::default()
        },
        TaskPatch {
            commit: FieldUpdate::Set(Some("abc".into())),
            ..TaskPatch::default()
        },
        TaskPatch {
            acceptance: Some(vec![" ".into()]),
            ..TaskPatch::default()
        },
    ] {
        assert!(matches!(
            NativeTaskStore::update_task(
                ctx.snapshot(),
                &write,
                first.specification.id,
                invalid,
                AuthoredReferencesField::Omitted,
                write_limits(),
            )
            .await,
            Err(TaskStoreError::Invalid(_))
        ));
    }

    // Progress overwrites in place and writes no event; comments append.
    let NoteTarget::Task(progressed) = note(
        &ctx,
        &write,
        first.specification.id,
        NoteKind::Progress,
        "Halfway",
    )
    .await
    else {
        panic!("task")
    };
    let NoteTarget::Task(progressed) = note(
        &ctx,
        &write,
        progressed.specification.id,
        NoteKind::Progress,
        "Almost",
    )
    .await
    else {
        panic!("task")
    };
    assert_eq!(progressed.progress.as_ref().unwrap().summary, "Almost");
    assert_eq!(
        progressed.progress.as_ref().unwrap().observation.sequence,
        2
    );
    note(
        &ctx,
        &write,
        first.specification.id,
        NoteKind::Decision,
        "  **literal**\n",
    )
    .await;
    note(
        &ctx,
        &write,
        first.specification.id,
        NoteKind::Note,
        "Second",
    )
    .await;
    assert!(matches!(
        NativeTaskStore::add_note(
            ctx.snapshot(),
            &write,
            first.specification.id.into(),
            Note {
                kind: NoteKind::Note,
                body: " \n".into(),
                next_step: None,
            },
            AuthoredReferencesField::Omitted,
            write_limits(),
        )
        .await,
        Err(TaskStoreError::Invalid(_))
    ));

    // A first progress note starts an open task.
    let NoteTarget::Task(auto) = note(
        &ctx,
        &write,
        dependent.specification.id,
        NoteKind::Progress,
        "Starting",
    )
    .await
    else {
        panic!("task")
    };
    assert_eq!(auto.status, TaskStatus::InProgress);

    // Completion is ungated; it makes dependents ready only while they are open.
    let done = set_status(&ctx, &write, first.specification.id, TaskStatus::Completed).await;
    assert_eq!(done.ownership, Ownership::default());
    let reopened = set_status(&ctx, &write, dependent.specification.id, TaskStatus::Open).await;
    assert_eq!(reopened.ownership, Ownership::default());
    assert!(task_read(get(&ctx, &read, dependent.specification.id).await).ready);

    let read_first = task_read(get(&ctx, &read, first.specification.id).await);
    let comments = read_first.comments.unwrap();
    assert_eq!(
        comments
            .iter()
            .map(|c| (c.kind, c.body.as_str(), c.sequence.get()))
            .collect::<Vec<_>>(),
        [
            (TaskCommentKind::Decision, "  **literal**\n", 1),
            (TaskCommentKind::Note, "Second", 2)
        ]
    );
    let history = read_first.history.unwrap();
    let kinds: Vec<_> = history.iter().map(|h| h.kind.as_str()).collect();
    assert_eq!(
        kinds,
        [
            "created", "updated", "updated", "updated", "comment", "comment", "updated"
        ]
    );
    assert_eq!(history[1].fields_changed, ["status", "owner"]);
    assert!(history[2].fields_changed.contains(&"acceptance".to_owned()));
    assert!(history[4].fields_changed.contains(&"progress".to_owned()));
    assert_eq!(history[6].fields_changed, ["status", "owner"]);

    // Sessions: progress notes only, status edits, and lean reads.
    let NoteTarget::Session(checkpoint) =
        note(&ctx, &write, session.id, NoteKind::Progress, "Checkpoint").await
    else {
        panic!("session")
    };
    assert_eq!(checkpoint.status, TaskStatus::InProgress);
    assert!(matches!(
        NativeTaskStore::add_note(
            ctx.snapshot(),
            &write,
            session.id.into(),
            Note {
                kind: NoteKind::Decision,
                body: "Not for sessions".into(),
                next_step: None,
            },
            AuthoredReferencesField::Omitted,
            write_limits(),
        )
        .await,
        Err(TaskStoreError::Invalid(_))
    ));
    let closed = NativeTaskStore::update_session(
        ctx.snapshot(),
        &write,
        session.id,
        SessionPatch {
            strategy: Some("Revised".into()),
            status: Some(TaskStatus::Completed),
            ..SessionPatch::default()
        },
        AuthoredReferencesField::Omitted,
        write_limits(),
    )
    .await
    .unwrap();
    assert_eq!(closed.status, TaskStatus::Completed);
    assert_eq!(closed.input.strategy, "Revised");
    assert!(matches!(
        NativeTaskStore::create_task(
            ctx.snapshot(),
            &write,
            task_input(session.id, "late"),
            AuthoredReferencesField::Omitted,
            write_limits(),
        )
        .await,
        Err(TaskStoreError::Invalid("closed session"))
    ));
    let RecordRead::Session(read_session) = get(&ctx, &read, session.id).await else {
        panic!("session")
    };
    assert_eq!(
        read_session
            .history
            .unwrap()
            .iter()
            .map(|h| h.kind.as_str())
            .collect::<Vec<_>>(),
        ["created", "updated", "updated"]
    );
    assert!(matches!(
        NativeTaskStore::update_task(
            ctx.snapshot(),
            &write,
            TaskId::new(session.id.get()),
            status(TaskStatus::Open),
            AuthoredReferencesField::Omitted,
            write_limits(),
        )
        .await,
        Err(TaskStoreError::MissingTask)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn links_reject_missing_cycles_duplicates_and_cross_session_parents() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, "main");
    admissions!(f, issuer, read, write);
    let mut sessions = vec![];
    for key in ["a", "b"] {
        sessions.push(
            NativeTaskStore::create_session(
                ctx.snapshot(),
                &write,
                session_input(key),
                AuthoredReferencesField::Omitted,
                write_limits(),
            )
            .await
            .unwrap()
            .id,
        );
    }
    let create = |input: NewTask| {
        let ctx = &ctx;
        let write = &write;
        async move {
            NativeTaskStore::create_task(
                ctx.snapshot(),
                write,
                input,
                AuthoredReferencesField::Omitted,
                write_limits(),
            )
            .await
        }
    };
    let a = create(task_input(sessions[0], "a")).await.unwrap();
    let mut b = task_input(sessions[0], "b");
    b.depends_on = vec![a.specification.id];
    let b = create(b).await.unwrap();
    let mut other = task_input(sessions[1], "other");
    other.parent_id = Some(a.specification.id);
    assert!(create(other).await.is_err());
    let mut duplicate = task_input(sessions[0], "dup");
    duplicate.depends_on = vec![a.specification.id, a.specification.id];
    assert!(matches!(
        create(duplicate).await,
        Err(TaskStoreError::Invalid("duplicate dependency"))
    ));
    let mut missing = task_input(sessions[0], "missing");
    missing.depends_on = vec![TaskId::new(NonZeroU128::new(7).unwrap())];
    assert!(matches!(
        create(missing).await,
        Err(TaskStoreError::MissingTask)
    ));
    let cycle = NativeTaskStore::update_task(
        ctx.snapshot(),
        &write,
        a.specification.id,
        TaskPatch {
            depends_on: Some(vec![b.specification.id]),
            ..TaskPatch::default()
        },
        AuthoredReferencesField::Omitted,
        write_limits(),
    )
    .await;
    assert!(matches!(cycle, Err(TaskStoreError::Gate(_))));
    let parented = NativeTaskStore::update_task(
        ctx.snapshot(),
        &write,
        b.specification.id,
        TaskPatch {
            parent_id: FieldUpdate::Set(Some(a.specification.id)),
            depends_on: Some(vec![]),
            ..TaskPatch::default()
        },
        AuthoredReferencesField::Omitted,
        write_limits(),
    )
    .await
    .unwrap();
    assert_eq!(parented.parent_id, Some(a.specification.id));
    assert!(parented.depends_on.is_empty());
    let _ = read;
}

/// Rows written before the simplification carry fences, leases, idempotency keys,
/// required reasons and evidence-gated test checks. They must keep decoding.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn legacy_rows_with_fences_leases_keys_and_test_checks_still_decode() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, "main");
    admissions!(f, issuer, read, write);
    let session = NativeTaskStore::create_session(
        ctx.snapshot(),
        &write,
        session_input("legacy"),
        AuthoredReferencesField::Omitted,
        write_limits(),
    )
    .await
    .unwrap();
    let task = NativeTaskStore::create_task(
        ctx.snapshot(),
        &write,
        task_input(session.id, "legacy"),
        AuthoredReferencesField::Omitted,
        write_limits(),
    )
    .await
    .unwrap();
    let started = set_status(&ctx, &write, task.specification.id, TaskStatus::InProgress).await;
    note(
        &ctx,
        &write,
        task.specification.id,
        NoteKind::Note,
        "Legacy comment",
    )
    .await;
    let task_id = ulid(task.specification.id);
    let session_id = ulid(session.id);
    let owner = started.ownership.owner.clone().unwrap();
    let claimed_at = started.ownership.claimed_at.unwrap();

    // Task head: fence, lease, idempotency key and a passed test check with evidence.
    let key = format!("task/{task_id}");
    let mut legacy = payload(&f, &key).await;
    let record = &mut legacy["record"];
    record["fence"] = serde_json::json!(vec![7u8; 32]);
    let task_record = &mut record["record"];
    task_record["idempotency_key"] = "legacy-task-key".into();
    task_record["ownership"] = serde_json::json!({
        "owner": owner, "claim_epoch": 3, "claimed_at": claimed_at,
        "heartbeat_at": claimed_at, "lease_expires_at": claimed_at + 60_000
    });
    let checks = &mut task_record["specification"]["checks"];
    checks[0]["verification"] = serde_json::Value::Null;
    checks[0]["supersession"] = serde_json::Value::Null;
    checks.as_array_mut().unwrap().push(serde_json::json!({
        "id": "01ARZ3NDEKTSV4RRFFQ69G5FAV", "kind": "test", "text": "Run the suite",
        "status": "passed", "supersession": null,
        "verification": {"evidence": "cargo test: ok", "verified_by": owner, "occurred_at": claimed_at}
    }));
    let legacy_search = serde_json::json!({
        "title": "Task legacy",
        "description": "Actual work",
        "check_text": ["System produces the requested result", "Run the suite"],
        "evidence": ["cargo test: ok"],
    });
    let checks_column = r#"[{"kind":"acceptance","status":"pending","evidence":null},{"kind":"test","status":"passed","evidence":"cargo test: ok"}]"#;
    replace_row(
        &f,
        &key,
        &[
            ("payload", Some(&legacy.to_string())),
            ("idempotency_key", Some("legacy-task-key")),
            ("checks", Some(checks_column)),
            ("public_search", Some(&legacy_search.to_string())),
        ],
        &[
            ("claim_epoch", Some(3)),
            ("heartbeat_at", Some(claimed_at)),
            ("lease_expires_at", Some(claimed_at + 60_000)),
        ],
    )
    .await;

    // Session head and its creation: idempotency key inside the input.
    for key in [
        format!("session/{session_id}"),
        format!("session_creation/{session_id}"),
    ] {
        let mut legacy = payload(&f, &key).await;
        let pointer = "/record/record/input";
        legacy
            .pointer_mut(pointer)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert("idempotency_key".into(), "legacy-session-key".into());
        replace_row(
            &f,
            &key,
            &[
                ("payload", Some(&legacy.to_string())),
                ("idempotency_key", Some("legacy-session-key")),
            ],
            &[],
        )
        .await;
    }

    // A legacy lifecycle event with a required reason, and a keyed comment.
    let event_key = format!("task_event/{task_id}/2");
    let mut legacy = payload(&f, &event_key).await;
    legacy["record"]["kind"] = serde_json::json!({"revised": {"reason": "Legacy reason"}});
    replace_row(
        &f,
        &event_key,
        &[("payload", Some(&legacy.to_string()))],
        &[],
    )
    .await;
    let comment_key = format!("task_comment/{task_id}/1");
    let mut legacy = payload(&f, &comment_key).await;
    legacy["record"]["record"]["idempotency_key"] = "legacy-comment-key".into();
    replace_row(
        &f,
        &comment_key,
        &[
            ("payload", Some(&legacy.to_string())),
            ("idempotency_key", Some("legacy-comment-key")),
        ],
        &[],
    )
    .await;

    let read_task = task_read(get(&ctx, &read, task.specification.id).await);
    assert_eq!(read_task.task.status, TaskStatus::InProgress);
    assert_eq!(
        read_task.task.ownership.owner.as_deref(),
        Some(owner.as_str())
    );
    assert_eq!(
        read_task
            .task
            .specification
            .acceptance()
            .collect::<Vec<_>>(),
        ["System produces the requested result", "Run the suite"]
    );
    assert_eq!(read_task.comments.unwrap()[0].body, "Legacy comment");
    assert_eq!(read_task.history.unwrap()[1].kind, "revised");
    let RecordRead::Session(read_session) = get(&ctx, &read, session.id).await else {
        panic!("session")
    };
    assert_eq!(read_session.session.input.title, "Session legacy");
    let page = NativeTaskStore::catalogue(
        ctx.snapshot(),
        &read,
        read_limits(),
        CatalogueFilter::default(),
        NonZeroUsize::new(10).unwrap(),
        None,
    )
    .await
    .unwrap();
    assert_eq!(page.results[0].owner.as_deref(), Some(owner.as_str()));

    // A new write over the legacy row drops the obsolete fields.
    let done = set_status(&ctx, &write, task.specification.id, TaskStatus::Completed).await;
    assert_eq!(done.ownership, Ownership::default());
    let rewritten = payload(&f, &format!("task/{task_id}")).await;
    assert!(rewritten["record"].get("fence").is_none());
    assert!(
        rewritten["record"]["record"]
            .get("idempotency_key")
            .is_none()
    );
    assert!(
        rewritten["record"]["record"]["specification"]["checks"][1]
            .get("verification")
            .is_none()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn write_own_task_notes_any_task_but_not_session_progress() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, "main");
    admissions!(f, issuer, read, write);
    let session = NativeTaskStore::create_session(
        ctx.snapshot(),
        &write,
        session_input("notes"),
        AuthoredReferencesField::Omitted,
        write_limits(),
    )
    .await
    .unwrap();
    let task = NativeTaskStore::create_task(
        ctx.snapshot(),
        &write,
        task_input(session.id, "noted"),
        AuthoredReferencesField::Omitted,
        write_limits(),
    )
    .await
    .unwrap();
    let scribe = f.role(
        &issuer,
        Role::Scribe,
        &[Permission::Read(Module::Task), Permission::WriteOwnTask],
    );
    assert!(matches!(
        note(
            &ctx,
            &scribe,
            task.specification.id,
            NoteKind::Decision,
            "Use X"
        )
        .await,
        NoteTarget::Comment { .. }
    ));
    let progress = |principal| {
        NativeTaskStore::add_note(
            ctx.snapshot(),
            principal,
            session.id.into(),
            Note {
                kind: NoteKind::Progress,
                body: "Checkpoint".into(),
                next_step: None,
            },
            AuthoredReferencesField::Omitted,
            write_limits(),
        )
    };
    assert!(matches!(
        progress(&scribe).await,
        Err(TaskStoreError::Auth(AuthError::Denied))
    ));
    assert!(matches!(
        progress(&write).await.unwrap(),
        NoteTarget::Session(_)
    ));
    let _ = read;
}

#[path = "task_store/catalogue_filters.rs"]
mod catalogue_filters;
#[path = "task_store/embeddings.rs"]
mod embeddings;
#[path = "task_store/lexical_index.rs"]
mod lexical_index;
#[path = "task_store/lexical_search.rs"]
mod lexical_search;
#[path = "task_store/reference_backlinks.rs"]
mod reference_backlinks;
#[path = "task_store/references.rs"]
mod references;
