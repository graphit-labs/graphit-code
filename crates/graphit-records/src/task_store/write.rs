//! Task and Session writes: create, update and notes. Last write wins.
use super::{
    NativeTaskStore, TaskStoreError, TaskStoreWriteLimits, model::*, native, read, references, rows,
};
use crate::{
    gates::TaskStatus,
    reference_projection::AuthoredReferencesField,
    task_spec::{
        CheckId, CheckKind, CheckRecord, CheckStatus, FieldUpdate, TaskId, TaskSpecification,
    },
};
use graphit_auth::{ProjectWriteAdmission, ProjectWriteOperation};
use graphit_core::{file_io::SnapshotContext, file_lock::FileLock};
use graphit_data::{lance_branch_store::BranchSnapshot, lance_module_store::LanceModuleStore};
use std::{collections::HashSet, num::NonZeroU128, sync::Arc};

pub(super) fn fresh() -> Result<NonZeroU128, TaskStoreError> {
    NonZeroU128::new(ulid::Ulid::generate().into())
        .ok_or(TaskStoreError::Invalid("generated identifier"))
}
pub(super) fn now() -> Result<u64, TaskStoreError> {
    crate::storage::now_millis()
}
pub(super) fn actor(admission: &ProjectWriteAdmission<'_>) -> Result<String, TaskStoreError> {
    Ok(admission.task_actor()?.identifier().to_string())
}
pub(super) struct WritePin {
    pub pin: BranchSnapshot,
    read_limits: super::TaskStoreReadLimits,
    _lock: Option<FileLock>,
}
pub(super) async fn acquire(
    original: &Arc<SnapshotContext>,
    admission: &ProjectWriteAdmission<'_>,
    limits: TaskStoreWriteLimits,
    allow_birth: bool,
) -> Result<WritePin, TaskStoreError> {
    native::check_write(original, admission)?;
    let project = admission.project()?;
    let selected = native::selection(admission.record_storage().await?, project.scope)?;
    acquire_selected(original, admission, limits, allow_birth, true, selected).await
}
/// A pin that is materialized only once there is something to write.
pub(super) async fn acquire_unmaterialized(
    original: &Arc<SnapshotContext>,
    admission: &ProjectWriteAdmission<'_>,
    limits: TaskStoreWriteLimits,
) -> Result<WritePin, TaskStoreError> {
    native::check_write(original, admission)?;
    let project = admission.project()?;
    let selected = native::selection(admission.record_storage().await?, project.scope)?;
    acquire_selected(original, admission, limits, false, false, selected).await
}
pub(super) async fn materialize(
    capture: WritePin,
    original: &Arc<SnapshotContext>,
    admission: &ProjectWriteAdmission<'_>,
) -> Result<WritePin, TaskStoreError> {
    native::check_write(original, admission)?;
    let pin = capture.pin.materialize().await?;
    native::check_write(original, admission)?;
    Ok(WritePin { pin, ..capture })
}
pub(super) async fn acquire_selected(
    original: &Arc<SnapshotContext>,
    admission: &ProjectWriteAdmission<'_>,
    limits: TaskStoreWriteLimits,
    allow_birth: bool,
    materialize: bool,
    selected: native::Selection,
) -> Result<WritePin, TaskStoreError> {
    native::check_write(original, admission)?;
    let project = admission.project()?;
    let (path, uri) = match selected {
        native::Selection::Remote(storage) => {
            storage.check()?;
            let branch = project.version.lance_branch();
            let pin = native::remote_pin(
                original,
                &storage,
                (!branch.is_empty()).then_some(branch.as_str()),
                allow_birth,
            )
            .await?
            .ok_or(TaskStoreError::MissingSession)?;
            native::check_write(original, admission)?;
            let pin = if materialize {
                pin.materialize().await?
            } else {
                pin
            };
            native::check_write(original, admission)?;
            storage.check()?;
            return Ok(WritePin {
                pin,
                read_limits: limits.read,
                _lock: None,
            });
        }
        native::Selection::Local { path, uri } => (path, uri),
    };
    let lock_path = path.clone();
    let request = Arc::clone(original);
    let lock = tokio::task::spawn_blocking(move || {
        crate::storage::local_writer_lock(&request, &lock_path)
    })
    .await
    .map_err(TaskStoreError::WriterAcquisition)??;
    native::check_write(original, admission)?;
    if !graphit_core::local_files::directory_exists(&path)? {
        if !allow_birth {
            return Err(TaskStoreError::MissingSession);
        }
        std::fs::create_dir_all(
            path.parent()
                .ok_or(TaskStoreError::Invalid("corpus parent"))?,
        )?;
        native::check_write(original, admission)?;
        LanceModuleStore::create(
            &uri,
            rows::schema(),
            vec![arrow_array::RecordBatch::new_empty(rows::schema())],
        )
        .await?;
        native::check_write(original, admission)?;
    }
    let branch = project.version.lance_branch();
    let pin = crate::storage::read(
        original,
        BranchSnapshot::capture_observed(
            &uri,
            (!branch.is_empty()).then_some(branch.as_str()),
            None,
        ),
    )
    .await??;
    rows::validate_schema(pin.schema())?;
    native::check_write(original, admission)?;
    let pin = if materialize {
        pin.materialize().await?
    } else {
        pin
    };
    native::check_write(original, admission)?;
    Ok(WritePin {
        pin,
        read_limits: limits.read,
        _lock: Some(lock),
    })
}
/// Publish one strict SDK commit. Once committed, the write is reported as done.
pub(super) async fn commit(
    mut capture: WritePin,
    original: &Arc<SnapshotContext>,
    admission: &ProjectWriteAdmission<'_>,
    rows: Vec<rows::Row>,
) -> Result<(), TaskStoreError> {
    let before = || {
        native::check_write(original, admission)?;
        Ok::<_, TaskStoreError>(())
    };
    before()?;
    let batch = rows::batch_for(&rows, capture.pin.schema())?;
    let index =
        super::lexical_index::initialize(&mut capture.pin, original, capture.read_limits, &before)
            .await?;
    let result = async {
        before()?;
        let pending = capture
            .pin
            .prepare_merge(vec![batch], vec!["row_key".into()])
            .await?;
        before()?;
        pending.commit().await?;
        Ok(())
    }
    .await;
    super::lexical_index::preserve_publication(result, index)
}

fn required(value: &str, field: &'static str) -> Result<String, TaskStoreError> {
    let value = value.trim();
    if value.is_empty() {
        return Err(TaskStoreError::Invalid(field));
    }
    Ok(value.to_owned())
}
fn commit_id(commit: Option<&str>) -> Result<(), TaskStoreError> {
    if let Some(commit) = commit {
        graphit_core::git_record_event::validate_commit_id(commit).map_err(|_| {
            TaskStoreError::Invalid("commit must be a full lowercase Git object ID")
        })?;
    }
    Ok(())
}
fn priority(priority: u8) -> Result<u8, TaskStoreError> {
    if priority > 4 {
        return Err(TaskStoreError::Invalid("priority must be 0..=4"));
    }
    Ok(priority)
}
fn acceptance(items: &[String]) -> Result<Vec<CheckRecord>, TaskStoreError> {
    items
        .iter()
        .map(|text| {
            Ok(CheckRecord {
                id: CheckId::new(fresh()?),
                kind: CheckKind::Acceptance,
                text: required(text, "blank acceptance item")?,
                status: CheckStatus::Pending,
            })
        })
        .collect()
}
fn dependencies(depends_on: &[TaskId]) -> Result<(), TaskStoreError> {
    let mut unique = HashSet::new();
    if depends_on.iter().any(|d| !unique.insert(*d)) {
        return Err(TaskStoreError::Invalid("duplicate dependency"));
    }
    Ok(())
}
/// Moving into InProgress records who started it; leaving it clears that.
fn transition(
    status: &mut TaskStatus,
    ownership: &mut Ownership,
    next: TaskStatus,
    actor: &str,
    at: u64,
) {
    if next == TaskStatus::InProgress {
        if *status != TaskStatus::InProgress || ownership.owner.as_deref() != Some(actor) {
            *ownership = Ownership {
                owner: Some(actor.to_owned()),
                claimed_at: Some(at),
            };
        }
    } else {
        *ownership = Ownership::default();
    }
    *status = next;
}
fn bump(revision: &mut u64, updated_at: &mut u64, at: u64) -> Result<(), TaskStoreError> {
    *revision = revision
        .checked_add(1)
        .ok_or(TaskStoreError::Invalid("revision overflow"))?;
    *updated_at = at.max(*updated_at);
    Ok(())
}
fn progress(
    current: Option<&Progress>,
    kind: ProgressKind,
    note: &Note,
    at: u64,
) -> Result<Progress, TaskStoreError> {
    Ok(Progress {
        observation: ProgressObservation {
            kind,
            sequence: current
                .map_or(0, |p| p.observation.sequence)
                .checked_add(1)
                .ok_or(TaskStoreError::Invalid("progress sequence overflow"))?,
            observed_at: at,
        },
        summary: required(&note.body, "blank note body")?,
        next_step: note
            .next_step
            .as_deref()
            .map(str::trim)
            .unwrap_or_default()
            .to_owned(),
    })
}

struct Context {
    project_id: graphit_core::project_identity::ProjectId,
    version: String,
    references: references::TaskReferenceUpdate,
}
fn context(
    original: &Arc<SnapshotContext>,
    admission: &ProjectWriteAdmission<'_>,
    allowed: &[ProjectWriteOperation],
    authored: AuthoredReferencesField<'_, '_>,
    limits: TaskStoreWriteLimits,
) -> Result<Context, TaskStoreError> {
    native::require_operation(admission, allowed)?;
    native::check_write(original, admission)?;
    let project = admission.project()?;
    let project_id = native::project_id(project.scope)?;
    Ok(Context {
        project_id,
        version: project.version.version().to_owned(),
        references: references::authored(original, project_id, authored, limits.references)?,
    })
}
const EDIT: &[ProjectWriteOperation] = &[
    ProjectWriteOperation::Task,
    ProjectWriteOperation::CoordinateTask,
];
const NOTE: &[ProjectWriteOperation] = &[
    ProjectWriteOperation::OwnTask,
    ProjectWriteOperation::Task,
    ProjectWriteOperation::CoordinateTask,
];

async fn head(
    capture: &WritePin,
    original: &Arc<SnapshotContext>,
    admission: &ProjectWriteAdmission<'_>,
    kinds: &str,
    id: NonZeroU128,
    limits: TaskStoreWriteLimits,
) -> Result<Option<rows::Row>, TaskStoreError> {
    let filter = format!(
        "kind IN ({kinds}) AND record_id = '{}'",
        super::model::id(id)
    );
    let mut found = read::exact_rows(&capture.pin, &filter, original, limits.read, || {
        native::check_write(original, admission)
    })
    .await?;
    if found.len() > 1 {
        return Err(TaskStoreError::Invalid("duplicate record head"));
    }
    Ok(found.pop())
}
fn task_rows(
    task: &Task,
    event: Option<(String, LifecycleKind, u64)>,
    context: &Context,
) -> Vec<rows::Row> {
    let mut out = vec![rows::Row::Task(rows::Stored {
        record: task.clone(),
    })];
    if let Some((actor, kind, at)) = event {
        out.push(rows::Row::TaskEvent(LifecycleEvent {
            actor,
            kind,
            observed_at: at,
            record: task.clone(),
            references_update: context.references.clone(),
        }));
    }
    out.push(rows::Row::ReferenceProjection(references::task_projection(
        task,
        context.project_id,
        &context.version,
    )));
    out
}
fn session_rows(
    session: &Session,
    event: Option<(String, LifecycleKind, u64)>,
    context: &Context,
) -> Vec<rows::Row> {
    let mut out = vec![rows::Row::Session(rows::Stored {
        record: session.clone(),
    })];
    if let Some((actor, kind, at)) = event {
        out.push(rows::Row::SessionEvent(LifecycleEvent {
            actor,
            kind,
            observed_at: at,
            record: session.clone(),
            references_update: context.references.clone(),
        }));
    }
    out.push(rows::Row::ReferenceProjection(
        references::session_projection(session, context.project_id, &context.version),
    ));
    out
}

/// Either kind of record, as returned by a note.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NoteTarget {
    Task(Task),
    Comment { task: Task, comment: TaskComment },
    Session(Session),
}

impl NativeTaskStore {
    pub async fn create_session(
        original: &Arc<SnapshotContext>,
        admission: &ProjectWriteAdmission<'_>,
        input: NewSession,
        authored: AuthoredReferencesField<'_, '_>,
        limits: TaskStoreWriteLimits,
    ) -> Result<Session, TaskStoreError> {
        let context = context(original, admission, EDIT, authored, limits)?;
        let session_input = SessionInput {
            title: required(&input.title, "blank title")?,
            description: input.description.trim().to_owned(),
            strategy: input.strategy.trim().to_owned(),
        };
        let capture = acquire(original, admission, limits, true).await?;
        let at = now()?;
        let session = Session {
            id: SessionId::new(fresh()?),
            input: session_input,
            revision: 1,
            references: context.references.initial(),
            status: TaskStatus::Open,
            ownership: Ownership::default(),
            progress: None,
            created_at: at,
            updated_at: at,
        };
        let creation = Creation {
            actor: actor(admission)?,
            record: session.clone(),
            references_update: context.references.clone(),
        };
        let mut rows = session_rows(&session, None, &context);
        rows.push(rows::Row::SessionCreation(creation));
        commit(capture, original, admission, rows).await?;
        Ok(session)
    }

    pub async fn create_task(
        original: &Arc<SnapshotContext>,
        admission: &ProjectWriteAdmission<'_>,
        input: NewTask,
        authored: AuthoredReferencesField<'_, '_>,
        limits: TaskStoreWriteLimits,
    ) -> Result<Task, TaskStoreError> {
        let context = context(original, admission, EDIT, authored, limits)?;
        commit_id(input.commit.as_deref())?;
        dependencies(&input.depends_on)?;
        let specification = TaskSpecification {
            id: TaskId::new(fresh()?),
            revision: 1,
            title: required(&input.title, "blank title")?,
            description: input.description.trim().to_owned(),
            task_type: required(&input.task_type, "blank task_type")?,
            priority: priority(input.priority)?,
            schedule: input.schedule,
            checks: acceptance(&input.acceptance)?,
        };
        specification.validate(original)?;
        let capture = acquire(original, admission, limits, false).await?;
        match head(
            &capture,
            original,
            admission,
            "'session'",
            input.session_id.get(),
            limits,
        )
        .await?
        {
            Some(rows::Row::Session(session))
                if matches!(
                    session.record.status,
                    TaskStatus::Open | TaskStatus::InProgress
                ) => {}
            Some(rows::Row::Session(_)) => return Err(TaskStoreError::Invalid("closed session")),
            _ => return Err(TaskStoreError::MissingSession),
        }
        let at = now()?;
        let task = Task {
            commit: input.commit,
            specification,
            session_id: input.session_id,
            parent_id: input.parent_id,
            depends_on: input.depends_on,
            references: context.references.initial(),
            status: TaskStatus::Open,
            flagged: false,
            ownership: Ownership::default(),
            progress: None,
            created_at: at,
            updated_at: at,
        };
        read::validate_relations(&capture.pin, &task, original, limits.read, || {
            native::check_write(original, admission)
        })
        .await?;
        let creation = Creation {
            actor: actor(admission)?,
            record: task.clone(),
            references_update: context.references.clone(),
        };
        let mut rows = task_rows(&task, None, &context);
        rows.push(rows::Row::TaskCreation(creation));
        commit(capture, original, admission, rows).await?;
        Ok(task)
    }

    /// Apply the present fields. An unchanged patch writes nothing.
    pub async fn update_task(
        original: &Arc<SnapshotContext>,
        admission: &ProjectWriteAdmission<'_>,
        id: TaskId,
        patch: TaskPatch,
        authored: AuthoredReferencesField<'_, '_>,
        limits: TaskStoreWriteLimits,
    ) -> Result<Task, TaskStoreError> {
        let context = context(original, admission, EDIT, authored, limits)?;
        if let FieldUpdate::Set(commit) = &patch.commit {
            commit_id(commit.as_deref())?;
        }
        if let Some(depends_on) = &patch.depends_on {
            dependencies(depends_on)?;
        }
        let capture = acquire(original, admission, limits, false).await?;
        let Some(rows::Row::Task(stored)) =
            head(&capture, original, admission, "'task'", id.get(), limits).await?
        else {
            return Err(TaskStoreError::MissingTask);
        };
        let prior = stored.record;
        let mut task = prior.clone();
        let spec = &mut task.specification;
        if let Some(title) = &patch.title {
            spec.title = required(title, "blank title")?;
        }
        if let Some(description) = &patch.description {
            spec.description = description.trim().to_owned();
        }
        if let Some(task_type) = &patch.task_type {
            spec.task_type = required(task_type, "blank task_type")?;
        }
        if let Some(value) = patch.priority {
            spec.priority = priority(value)?;
        }
        if let FieldUpdate::Set(schedule) = patch.schedule {
            spec.schedule = schedule;
        }
        if let Some(items) = &patch.acceptance {
            let trimmed: Vec<_> = items.iter().map(|item| item.trim()).collect();
            if !spec.acceptance().eq(trimmed.iter().copied()) {
                spec.checks = acceptance(items)?;
            }
        }
        if let Some(flagged) = patch.flagged {
            task.flagged = flagged;
        }
        if let FieldUpdate::Set(commit) = patch.commit {
            task.commit = commit;
        }
        if let FieldUpdate::Set(parent) = patch.parent_id {
            task.parent_id = parent;
        }
        if let Some(depends_on) = patch.depends_on {
            task.depends_on = depends_on;
        }
        context.references.apply(&mut task.references);
        let actor = actor(admission)?;
        let at = now()?;
        if let Some(status) = patch.status
            && (status != task.status
                || status == TaskStatus::InProgress
                    && task.ownership.owner.as_deref() != Some(&actor))
        {
            transition(&mut task.status, &mut task.ownership, status, &actor, at);
        }
        if task == prior {
            return Ok(task);
        }
        if task.parent_id != prior.parent_id || task.depends_on != prior.depends_on {
            read::validate_relations(&capture.pin, &task, original, limits.read, || {
                native::check_write(original, admission)
            })
            .await?;
        }
        bump(&mut task.specification.revision, &mut task.updated_at, at)?;
        task.specification.validate(original)?;
        let at = task.updated_at;
        let rows = task_rows(&task, Some((actor, LifecycleKind::Updated, at)), &context);
        commit(capture, original, admission, rows).await?;
        Ok(task)
    }

    /// Apply the present fields. An unchanged patch writes nothing.
    pub async fn update_session(
        original: &Arc<SnapshotContext>,
        admission: &ProjectWriteAdmission<'_>,
        id: SessionId,
        patch: SessionPatch,
        authored: AuthoredReferencesField<'_, '_>,
        limits: TaskStoreWriteLimits,
    ) -> Result<Session, TaskStoreError> {
        let context = context(original, admission, EDIT, authored, limits)?;
        let capture = acquire(original, admission, limits, false).await?;
        let Some(rows::Row::Session(stored)) =
            head(&capture, original, admission, "'session'", id.get(), limits).await?
        else {
            return Err(TaskStoreError::MissingSession);
        };
        let prior = stored.record;
        let mut session = prior.clone();
        if let Some(title) = &patch.title {
            session.input.title = required(title, "blank title")?;
        }
        if let Some(description) = &patch.description {
            session.input.description = description.trim().to_owned();
        }
        if let Some(strategy) = &patch.strategy {
            session.input.strategy = strategy.trim().to_owned();
        }
        context.references.apply(&mut session.references);
        let actor = actor(admission)?;
        let at = now()?;
        if let Some(status) = patch.status
            && (status != session.status
                || status == TaskStatus::InProgress
                    && session.ownership.owner.as_deref() != Some(&actor))
        {
            transition(
                &mut session.status,
                &mut session.ownership,
                status,
                &actor,
                at,
            );
        }
        if session == prior {
            return Ok(session);
        }
        bump(&mut session.revision, &mut session.updated_at, at)?;
        let at = session.updated_at;
        let rows = session_rows(
            &session,
            Some((actor, LifecycleKind::Updated, at)),
            &context,
        );
        commit(capture, original, admission, rows).await?;
        Ok(session)
    }

    /// Record progress (overwrites the current progress) or append a Task comment.
    /// The first progress note on an open record moves it to InProgress.
    pub async fn add_note(
        original: &Arc<SnapshotContext>,
        admission: &ProjectWriteAdmission<'_>,
        id: RecordId,
        note: Note,
        authored: AuthoredReferencesField<'_, '_>,
        limits: TaskStoreWriteLimits,
    ) -> Result<NoteTarget, TaskStoreError> {
        let context = context(original, admission, NOTE, authored, limits)?;
        if note.body.trim().is_empty() {
            return Err(TaskStoreError::Invalid("blank note body"));
        }
        let capture = acquire(original, admission, limits, false).await?;
        let actor = actor(admission)?;
        let at = now()?;
        match head(
            &capture,
            original,
            admission,
            "'task','session'",
            id.get(),
            limits,
        )
        .await?
        {
            Some(rows::Row::Task(stored)) => {
                let mut task = stored.record;
                context.references.apply(&mut task.references);
                let mut rows = Vec::new();
                let mut added = None;
                let kind = if note.kind == NoteKind::Progress {
                    task.progress = Some(progress(
                        task.progress.as_ref(),
                        ProgressKind::Progress,
                        &note,
                        at,
                    )?);
                    let started = task.status == TaskStatus::Open;
                    if started {
                        transition(
                            &mut task.status,
                            &mut task.ownership,
                            TaskStatus::InProgress,
                            &actor,
                            at,
                        );
                    }
                    started.then_some(LifecycleKind::Updated)
                } else {
                    Some(LifecycleKind::CommentAdded {})
                };
                bump(&mut task.specification.revision, &mut task.updated_at, at)?;
                if note.kind != NoteKind::Progress {
                    let sequence = read::count_rows(
                        &capture.pin,
                        &format!(
                            "kind = 'task_comment' AND record_id = '{}'",
                            super::model::id(id.get())
                        ),
                        original,
                        limits.read,
                    )
                    .await?
                    .checked_add(1)
                    .and_then(std::num::NonZeroU64::new)
                    .ok_or(TaskStoreError::Invalid("comment sequence overflow"))?;
                    let comment = TaskComment {
                        id: TaskCommentId::new(fresh()?),
                        task_id: task.specification.id,
                        session_id: task.session_id,
                        sequence,
                        kind: match note.kind {
                            NoteKind::Decision => TaskCommentKind::Decision,
                            NoteKind::Problem => TaskCommentKind::Problem,
                            NoteKind::Lesson => TaskCommentKind::Lesson,
                            NoteKind::Knowledge => TaskCommentKind::Knowledge,
                            NoteKind::Note | NoteKind::Progress => TaskCommentKind::Note,
                        },
                        body: note.body,
                        actor: actor.clone(),
                        at: task.updated_at,
                        revision: task.specification.revision,
                    };
                    comment.validate().map_err(TaskStoreError::Invalid)?;
                    added = Some(comment.clone());
                    rows.push(rows::Row::TaskComment(rows::StoredComment {
                        record: comment,
                        references_update: context.references.clone(),
                    }));
                }
                let at = task.updated_at;
                rows.extend(task_rows(
                    &task,
                    kind.map(|kind| (actor, kind, at)),
                    &context,
                ));
                commit(capture, original, admission, rows).await?;
                Ok(match added {
                    Some(comment) => NoteTarget::Comment { task, comment },
                    None => NoteTarget::Task(task),
                })
            }
            Some(rows::Row::Session(stored)) => {
                if note.kind != NoteKind::Progress {
                    return Err(TaskStoreError::Invalid(
                        "a session note must be a progress note",
                    ));
                }
                let mut session = stored.record;
                context.references.apply(&mut session.references);
                session.progress = Some(progress(
                    session.progress.as_ref(),
                    ProgressKind::Checkpoint,
                    &note,
                    at,
                )?);
                let started = session.status == TaskStatus::Open;
                if started {
                    transition(
                        &mut session.status,
                        &mut session.ownership,
                        TaskStatus::InProgress,
                        &actor,
                        at,
                    );
                }
                bump(&mut session.revision, &mut session.updated_at, at)?;
                let at = session.updated_at;
                let rows = session_rows(
                    &session,
                    started.then_some((actor, LifecycleKind::Updated, at)),
                    &context,
                );
                commit(capture, original, admission, rows).await?;
                Ok(NoteTarget::Session(session))
            }
            _ => Err(TaskStoreError::MissingTask),
        }
    }
}
