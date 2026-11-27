//! Read one Task or Session, with optional recent history and comments.
use super::{NativeTaskStore, TaskStoreError, TaskStoreReadLimits, model::*, native, read, rows};
use futures::TryStreamExt;
use graphit_auth::ProjectReadAdmission;
use graphit_core::file_io::SnapshotContext;
use graphit_data::{lance_branch_store::BranchSnapshot, lance_module_store::StoreError};
use lance::dataset::scanner::ColumnOrdering;
use std::sync::Arc;

/// Newest rows first, at most `limit`.
async fn newest_rows(
    pin: &BranchSnapshot,
    filter: &str,
    limit: usize,
    original: &Arc<SnapshotContext>,
    limits: TaskStoreReadLimits,
    before: impl Fn() -> Result<(), TaskStoreError>,
) -> Result<Vec<rows::Row>, TaskStoreError> {
    before()?;
    let count = i64::try_from(limit).map_err(|_| TaskStoreError::Invalid("detail limit"))?;
    let mut scan = pin.scan();
    scan.filter(filter)
        .map_err(StoreError::from)?
        .order_by(Some(vec![ColumnOrdering::desc_nulls_last(
            "revision".into(),
        )]))
        .map_err(StoreError::from)?
        .limit(Some(count), None)
        .map_err(StoreError::from)?
        .batch_size(limits.batch_rows.get() as usize);
    let mut stream = crate::storage::read(original, scan.try_into_stream())
        .await?
        .map_err(StoreError::from)?;
    let mut found = Vec::new();
    loop {
        before()?;
        let next = crate::storage::read(original, stream.try_next())
            .await?
            .map_err(StoreError::from)?;
        let Some(batch) = next else { break };
        for row in 0..batch.num_rows() {
            found.push(rows::decode(&batch, row, original)?);
        }
    }
    before()?;
    Ok(found)
}

fn changed<T: PartialEq>(out: &mut Vec<String>, name: &str, before: &T, after: &T) {
    if before != after {
        out.push(name.to_owned());
    }
}
fn task_changes(before: &Task, after: &Task) -> Vec<String> {
    let (b, a) = (&before.specification, &after.specification);
    let mut out = Vec::new();
    changed(&mut out, "title", &b.title, &a.title);
    changed(&mut out, "description", &b.description, &a.description);
    changed(&mut out, "task_type", &b.task_type, &a.task_type);
    changed(&mut out, "priority", &b.priority, &a.priority);
    changed(&mut out, "schedule", &b.schedule, &a.schedule);
    changed(&mut out, "acceptance", &b.checks, &a.checks);
    changed(&mut out, "status", &before.status, &after.status);
    changed(
        &mut out,
        "owner",
        &before.ownership.owner,
        &after.ownership.owner,
    );
    changed(&mut out, "flagged", &before.flagged, &after.flagged);
    changed(&mut out, "commit", &before.commit, &after.commit);
    changed(&mut out, "parent_id", &before.parent_id, &after.parent_id);
    changed(
        &mut out,
        "depends_on",
        &before.depends_on,
        &after.depends_on,
    );
    changed(
        &mut out,
        "references",
        &before.references,
        &after.references,
    );
    changed(&mut out, "progress", &before.progress, &after.progress);
    out
}
fn session_changes(before: &Session, after: &Session) -> Vec<String> {
    let mut out = Vec::new();
    changed(&mut out, "title", &before.input.title, &after.input.title);
    changed(
        &mut out,
        "description",
        &before.input.description,
        &after.input.description,
    );
    changed(
        &mut out,
        "strategy",
        &before.input.strategy,
        &after.input.strategy,
    );
    changed(&mut out, "status", &before.status, &after.status);
    changed(
        &mut out,
        "owner",
        &before.ownership.owner,
        &after.ownership.owner,
    );
    changed(
        &mut out,
        "references",
        &before.references,
        &after.references,
    );
    changed(&mut out, "progress", &before.progress, &after.progress);
    out
}
/// Oldest first. `events` arrive newest first, at most DETAIL_LIMIT + 1.
fn entries<T>(
    creation: Option<Creation<T>>,
    mut events: Vec<LifecycleEvent<T>>,
    created_at: impl Fn(&T) -> u64,
    diff: impl Fn(&T, &T) -> Vec<String>,
) -> Vec<HistoryEntry> {
    events.reverse();
    let complete = events.len() <= DETAIL_LIMIT;
    let mut out = Vec::new();
    let mut prior = None;
    if complete && let Some(creation) = &creation {
        out.push(HistoryEntry {
            at: created_at(&creation.record),
            actor: creation.actor.clone(),
            kind: "created".into(),
            fields_changed: vec![],
        });
        prior = Some(&creation.record);
    }
    for event in &events {
        out.push(HistoryEntry {
            at: event.observed_at,
            actor: event.actor.clone(),
            kind: event.kind.name().into(),
            fields_changed: prior.map(|p| diff(p, &event.record)).unwrap_or_default(),
        });
        prior = Some(&event.record);
    }
    let skip = out.len().saturating_sub(DETAIL_LIMIT);
    out.drain(..skip);
    out
}

impl NativeTaskStore {
    /// Read a Task or Session by identifier. A Session includes its task heads.
    pub async fn read_record(
        original: &Arc<SnapshotContext>,
        admission: &ProjectReadAdmission<'_>,
        input: RecordGet,
        limits: TaskStoreReadLimits,
    ) -> Result<Option<RecordRead>, TaskStoreError> {
        let Some(capture) = native::read_pin(original, admission).await? else {
            return Ok(None);
        };
        let pin = &capture.pin;
        let before = || native::check_read(original, admission);
        let id = super::model::id(input.id.get());
        let mut found = read::exact_rows(
            pin,
            &format!("kind IN ('task','session') AND record_id = '{id}'"),
            original,
            limits,
            before,
        )
        .await?;
        if found.len() > 1 {
            return Err(TaskStoreError::Invalid("duplicate record head"));
        }
        let Some(head) = found.pop() else {
            return Ok(None);
        };
        let summaries = read::head_summaries(pin, original, limits, before).await?;
        let read = match head {
            rows::Row::Task(stored) => {
                let task = stored.record;
                let ready = summaries
                    .iter()
                    .any(|s| s.id == task.specification.id && s.ready);
                let history = if input.history {
                    let mut creation = None;
                    let mut events = Vec::new();
                    for row in newest_rows(
                        pin,
                        &format!("record_id = '{id}' AND kind IN ('task_creation','task_event')"),
                        DETAIL_LIMIT + 2,
                        original,
                        limits,
                        before,
                    )
                    .await?
                    {
                        match row {
                            rows::Row::TaskCreation(c) => creation = Some(c),
                            rows::Row::TaskEvent(e) => events.push(e),
                            _ => return Err(TaskStoreError::Invalid("task history row")),
                        }
                    }
                    events.truncate(DETAIL_LIMIT + 1);
                    Some(entries(creation, events, |t| t.created_at, task_changes))
                } else {
                    None
                };
                let comments = if input.comments {
                    let mut comments = Vec::new();
                    for row in newest_rows(
                        pin,
                        &format!("record_id = '{id}' AND kind = 'task_comment'"),
                        DETAIL_LIMIT,
                        original,
                        limits,
                        before,
                    )
                    .await?
                    {
                        let rows::Row::TaskComment(comment) = row else {
                            return Err(TaskStoreError::Invalid("task comment row"));
                        };
                        comments.push(comment.record);
                    }
                    comments.reverse();
                    Some(comments)
                } else {
                    None
                };
                RecordRead::Task(Box::new(TaskRead {
                    task,
                    ready,
                    history,
                    comments,
                }))
            }
            rows::Row::Session(stored) => {
                let session = stored.record;
                let mut tasks: Vec<_> = summaries
                    .into_iter()
                    .filter(|t| t.session_id == session.id)
                    .collect();
                tasks.sort_unstable_by(|a, b| {
                    a.created_at
                        .cmp(&b.created_at)
                        .then_with(|| a.id.get().cmp(&b.id.get()))
                });
                let history = if input.history {
                    let mut creation = None;
                    let mut events = Vec::new();
                    for row in newest_rows(
                        pin,
                        &format!(
                            "record_id = '{id}' AND kind IN ('session_creation','session_event')"
                        ),
                        DETAIL_LIMIT + 2,
                        original,
                        limits,
                        before,
                    )
                    .await?
                    {
                        match row {
                            rows::Row::SessionCreation(c) => creation = Some(c),
                            rows::Row::SessionEvent(e) => events.push(e),
                            _ => return Err(TaskStoreError::Invalid("session history row")),
                        }
                    }
                    events.truncate(DETAIL_LIMIT + 1);
                    Some(entries(creation, events, |s| s.created_at, session_changes))
                } else {
                    None
                };
                RecordRead::Session(Box::new(SessionRead {
                    session,
                    tasks,
                    history,
                }))
            }
            _ => return Err(TaskStoreError::Invalid("record head kind")),
        };
        before()?;
        Ok(Some(read))
    }
}
