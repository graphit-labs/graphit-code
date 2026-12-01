use super::{NativeTaskStore, TaskStoreError, TaskStoreReadLimits, model::*, native, rows};
use crate::{gates, task_schedule::TaskSchedule};
use futures::TryStreamExt;
use graphit_auth::Principal;
use graphit_core::file_io::SnapshotContext;
use graphit_data::{lance_branch_store::BranchSnapshot, lance_module_store::StoreError};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

pub(super) async fn exact_rows(
    pin: &BranchSnapshot,
    filter: &str,
    original: &Arc<SnapshotContext>,
    limits: TaskStoreReadLimits,
    before: impl Fn() -> Result<(), TaskStoreError>,
) -> Result<Vec<rows::Row>, TaskStoreError> {
    before()?;
    let mut scan = pin.scan();
    scan.filter(filter)
        .map_err(StoreError::from)?
        .batch_size(limits.batch_rows.get() as usize);
    let mut stream = crate::storage::read(original, scan.try_into_stream())
        .await?
        .map_err(StoreError::from)?;
    before()?;
    let mut output = Vec::new();
    loop {
        before()?;
        let next = crate::storage::read(original, stream.try_next())
            .await?
            .map_err(StoreError::from)?;
        before()?;
        let Some(batch) = next else {
            break;
        };
        for row in 0..batch.num_rows() {
            original.check()?;
            output.push(rows::decode(&batch, row, original)?);
        }
    }
    before()?;
    Ok(output)
}

/// Copy each in-progress session's latest progress note into its head. Only those
/// session rows are decoded, so the other heads stay payload-free.
async fn add_progress(
    sessions: &mut [SessionHead],
    pin: &BranchSnapshot,
    original: &Arc<SnapshotContext>,
    limits: TaskStoreReadLimits,
    before: impl Fn() -> Result<(), TaskStoreError>,
) -> Result<(), TaskStoreError> {
    let filter = "kind = 'session' AND status = 'in_progress'";
    for row in exact_rows(pin, filter, original, limits, before).await? {
        let rows::Row::Session(stored) = row else {
            return Err(TaskStoreError::Invalid("session projection"));
        };
        let session = stored.record;
        if let (Some(progress), Some(head)) = (
            session.progress,
            sessions.iter_mut().find(|head| head.id == session.id),
        ) {
            head.progress_summary = Some(progress.summary);
            head.next_step = Some(progress.next_step).filter(|step| !step.is_empty());
        }
    }
    Ok(())
}

/// A projected head; the wrapper keeps call sites uniform.
pub(super) struct Projected {
    pub(super) summary: TaskSummary,
}
pub(super) fn identifier<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, TaskStoreError> {
    Ok(T::deserialize(
        serde::de::value::BorrowedStrDeserializer::<serde_json::Error>::new(text),
    )?)
}
pub(super) fn project(
    batch: &arrow_array::RecordBatch,
    row: usize,
) -> Result<Projected, TaskStoreError> {
    let text = |name| rows::required(batch, name, row);
    let optional_id = |name| rows::text(batch, name, row)?.map(identifier).transpose();
    let date = |name| {
        rows::text(batch, name, row)?
            .map(|s| {
                s.parse()
                    .map_err(|_| TaskStoreError::Invalid("calendar projection"))
            })
            .transpose()
    };
    let (start, end, due) = (date("start_date")?, date("end_date")?, date("due_date")?);
    let schedule = if start.is_none() && end.is_none() && due.is_none() {
        None
    } else {
        Some(
            TaskSchedule::new(start, end, due)
                .map_err(|_| TaskStoreError::Invalid("calendar projection"))?,
        )
    };
    let summary = TaskSummary {
        id: identifier(text("record_id")?)?,
        session_id: identifier(text("session_id")?)?,
        title: text("title")?.into(),
        task_type: text("task_type")?.into(),
        priority: u8::try_from(rows::number(batch, "priority", row)?)
            .map_err(|_| TaskStoreError::Invalid("priority"))?,
        status: identifier(text("status")?)?,
        parent_id: optional_id("parent_id")?,
        depends_on: serde_json::from_str(text("dependencies")?)?,
        schedule,
        owner: rows::ownership(batch, row)?.owner,
        flagged: rows::boolean(batch, "flagged", row)?,
        ready: false,
        created_at: rows::number(batch, "created_at", row)?,
        updated_at: rows::number(batch, "updated_at", row)?,
    };
    super::canonical(&summary.title)?;
    super::canonical(&summary.task_type)?;
    if summary.priority > 4
        || rows::number(batch, "revision", row)? == 0
        || summary.updated_at < summary.created_at
    {
        return Err(TaskStoreError::Invalid("task projection"));
    }
    Ok(Projected { summary })
}
fn with_graph<T>(
    tasks: &[Projected],
    evaluate: impl FnOnce(&gates::GateGraph<'_>, &[String]) -> Result<T, TaskStoreError>,
) -> Result<T, TaskStoreError> {
    let ids: Vec<_> = tasks.iter().map(|t| id(t.summary.id.get())).collect();
    let sessions: Vec<_> = tasks
        .iter()
        .map(|t| id(t.summary.session_id.get()))
        .collect();
    let parents: Vec<_> = tasks
        .iter()
        .map(|t| t.summary.parent_id.map(|p| id(p.get())))
        .collect();
    let deps: Vec<Vec<_>> = tasks
        .iter()
        .map(|t| t.summary.depends_on.iter().map(|d| id(d.get())).collect())
        .collect();
    let dep_refs: Vec<Vec<_>> = deps
        .iter()
        .map(|d| d.iter().map(String::as_str).collect())
        .collect();
    let facts: Vec<_> = tasks
        .iter()
        .enumerate()
        .map(|(i, t)| gates::TaskFact {
            id: &ids[i],
            session_id: &sessions[i],
            parent_id: parents[i].as_deref(),
            status: t.summary.status,
            dependencies: &dep_refs[i],
        })
        .collect();
    let graph = gates::GateGraph::new(&facts)?;
    evaluate(&graph, &ids)
}
pub(super) fn ready(tasks: &mut [Projected]) -> Result<(), TaskStoreError> {
    let ready = with_graph(tasks, |graph, ids| {
        ids.iter()
            .map(|id| graph.ready(id).map_err(TaskStoreError::from))
            .collect::<Result<Vec<_>, _>>()
    })?;
    for (task, is_ready) in tasks.iter_mut().zip(ready) {
        task.summary.ready = is_ready;
    }
    Ok(())
}

async fn scan_tasks(
    pin: &BranchSnapshot,
    original: &Arc<SnapshotContext>,
    limits: TaskStoreReadLimits,
    before: impl Fn() -> Result<(), TaskStoreError>,
) -> Result<Vec<Projected>, TaskStoreError> {
    before()?;
    let mut scan = pin.scan();
    scan.filter("kind = 'task'")
        .map_err(StoreError::from)?
        .project(rows::COLUMNS)
        .map_err(StoreError::from)?
        .batch_size(limits.batch_rows.get() as usize);
    let mut stream = crate::storage::read(original, scan.try_into_stream())
        .await?
        .map_err(StoreError::from)?;
    before()?;
    let mut tasks = Vec::new();
    loop {
        before()?;
        let next = crate::storage::read(original, stream.try_next())
            .await?
            .map_err(StoreError::from)?;
        before()?;
        let Some(batch) = next else { break };
        for row in 0..batch.num_rows() {
            original.check()?;
            tasks.push(project(&batch, row)?);
        }
    }
    before()?;
    Ok(tasks)
}
pub(super) fn project_task(task: &Task) -> Projected {
    Projected {
        summary: TaskSummary {
            id: task.specification.id,
            session_id: task.session_id,
            title: task.specification.title.clone(),
            task_type: task.specification.task_type.clone(),
            priority: task.specification.priority,
            status: task.status,
            parent_id: task.parent_id,
            depends_on: task.depends_on.clone(),
            schedule: task.specification.schedule,
            owner: task.ownership.owner.clone(),
            flagged: task.flagged,
            ready: false,
            created_at: task.created_at,
            updated_at: task.updated_at,
        },
    }
}
pub(super) async fn head_summaries(
    pin: &BranchSnapshot,
    original: &Arc<SnapshotContext>,
    limits: TaskStoreReadLimits,
    before: impl Fn() -> Result<(), TaskStoreError>,
) -> Result<Vec<TaskSummary>, TaskStoreError> {
    let mut projected = scan_tasks(pin, original, limits, &before).await?;
    ready(&mut projected)?;
    before()?;
    Ok(projected.into_iter().map(|p| p.summary).collect())
}
pub(super) async fn validate_relations(
    pin: &BranchSnapshot,
    task: &Task,
    original: &Arc<SnapshotContext>,
    limits: TaskStoreReadLimits,
    before: impl Fn() -> Result<(), TaskStoreError>,
) -> Result<(), TaskStoreError> {
    let mut tasks = scan_tasks(pin, original, limits, &before).await?;
    for related in task.depends_on.iter().copied().chain(task.parent_id) {
        let found = tasks
            .iter()
            .find(|t| t.summary.id == related)
            .ok_or(TaskStoreError::MissingTask)?;
        if task.parent_id == Some(related) && found.summary.session_id != task.session_id {
            return Err(TaskStoreError::Invalid("parent belongs to another session"));
        }
    }
    if let Some(existing) = tasks
        .iter_mut()
        .find(|t| t.summary.id == task.specification.id)
    {
        *existing = project_task(task);
    } else {
        tasks.push(project_task(task));
    }
    with_graph(&tasks, |_, _| Ok(()))?;
    before()
}

impl NativeTaskStore {
    /// Observe every task/session head from one pin, returning only after EOF.
    pub async fn read_view(
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        limits: TaskStoreReadLimits,
    ) -> Result<TaskReadView, TaskStoreError> {
        let Some(capture) = native::read_pin(original, admission).await? else {
            return Ok(TaskReadView::NoCorpus);
        };
        let before = || {
            native::check_read(original, admission)?;
            Ok::<_, TaskStoreError>(())
        };
        before()?;
        let mut scan = capture.pin.scan();
        let columns: Vec<_> = std::iter::once("kind")
            .chain(rows::COLUMNS.iter().copied())
            .collect();
        scan.filter("kind IN ('task', 'session')")
            .map_err(StoreError::from)?
            .project(&columns)
            .map_err(StoreError::from)?
            .batch_size(limits.batch_rows.get() as usize);
        let mut stream = crate::storage::read(original, scan.try_into_stream())
            .await?
            .map_err(StoreError::from)?;
        before()?;
        let mut tasks = Vec::new();
        let mut sessions = Vec::new();
        loop {
            before()?;
            let next = crate::storage::read(original, stream.try_next())
                .await?
                .map_err(StoreError::from)?;
            before()?;
            let Some(batch) = next else {
                break;
            };
            for row in 0..batch.num_rows() {
                original.check()?;
                if rows::required(&batch, "kind", row)? == "task" {
                    tasks.push(project(&batch, row)?);
                } else {
                    sessions.push(SessionHead {
                        id: identifier(rows::required(&batch, "record_id", row)?)?,
                        title: rows::required(&batch, "title", row)?.into(),
                        status: identifier(rows::required(&batch, "status", row)?)?,
                        owner: rows::ownership(&batch, row)?.owner,
                        completed_tasks: 0,
                        total_tasks: 0,
                        updated_at: rows::number(&batch, "updated_at", row)?,
                        progress_summary: None,
                        next_step: None,
                    });
                }
            }
        }
        before()?;
        ready(&mut tasks)?;
        let mut session_ids = HashSet::new();
        for s in &sessions {
            super::canonical(&s.title)?;
            if !session_ids.insert(s.id) {
                return Err(TaskStoreError::Invalid("session projection"));
            }
        }
        for task in &tasks {
            if !session_ids.contains(&task.summary.session_id) {
                return Err(TaskStoreError::MissingSession);
            }
        }
        let mut counts: HashMap<SessionId, (usize, usize)> = HashMap::new();
        for task in &tasks {
            if task.summary.status == gates::TaskStatus::Cancelled {
                continue;
            }
            let count = counts.entry(task.summary.session_id).or_default();
            count.0 += 1;
            count.1 += usize::from(task.summary.status == gates::TaskStatus::Completed);
        }
        for session in &mut sessions {
            let (total, completed) = counts.get(&session.id).copied().unwrap_or_default();
            session.total_tasks = total;
            session.completed_tasks = completed;
        }
        add_progress(&mut sessions, &capture.pin, original, limits, before).await?;
        tasks.sort_unstable_by(|a, b| {
            b.summary
                .created_at
                .cmp(&a.summary.created_at)
                .then_with(|| b.summary.id.get().cmp(&a.summary.id.get()))
        });
        sessions.sort_unstable_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| b.id.get().cmp(&a.id.get()))
        });
        before()?;
        Ok(TaskReadView::Published {
            generation: TaskGeneration {
                version: capture.pin.version(),
                physical_branch: capture.pin.physical_branch().map(str::to_owned),
                inherited_target: capture.pin.inherited_target().map(str::to_owned),
            },
            tasks: tasks.into_iter().map(|t| t.summary).collect(),
            sessions,
        })
    }
    pub async fn session_heads(
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        limits: TaskStoreReadLimits,
    ) -> Result<Vec<SessionHead>, TaskStoreError> {
        match Self::read_view(original, admission, limits).await? {
            TaskReadView::NoCorpus => Ok(vec![]),
            TaskReadView::Published { sessions, .. } => Ok(sessions),
        }
    }
}

/// Count rows matching a filter without decoding payloads.
pub(super) async fn count_rows(
    pin: &BranchSnapshot,
    filter: &str,
    original: &Arc<SnapshotContext>,
    limits: TaskStoreReadLimits,
) -> Result<u64, TaskStoreError> {
    let mut scan = pin.scan();
    scan.filter(filter)
        .map_err(StoreError::from)?
        .project(&["row_key"])
        .map_err(StoreError::from)?
        .batch_size(limits.batch_rows.get() as usize);
    let mut stream = crate::storage::read(original, scan.try_into_stream())
        .await?
        .map_err(StoreError::from)?;
    let mut count = 0u64;
    while let Some(batch) = crate::storage::read(original, stream.try_next())
        .await?
        .map_err(StoreError::from)?
    {
        original.check()?;
        count += batch.num_rows() as u64;
    }
    Ok(count)
}
