//! Explicit Graphit Task selection; it supplies data, never authority.
use super::*;
use graphit_records::{
    task_protocol::RecordView,
    task_spec::TaskId,
    task_store::{NativeTaskStore, RecordGet, RecordRead, SessionId, TaskStoreReadLimits},
};
use serde::Deserialize;
use std::collections::HashSet;

/// Caller-selected Graphit identifiers, unrelated to a host or MCP session.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TaskContextSelection {
    pub session_id: SessionId,
    #[serde(default)]
    pub task_ids: Vec<TaskId>,
}
impl TaskContextSelection {
    pub fn validate(&self, original: &RequestContext<'_>) -> Result<(), HookContextError> {
        original.remaining().map_err(HookContextError::Request)?;
        if self.task_ids.len() > original.content_limits().max_collection_entries {
            return Err(HookContextError::InvalidTaskSelection);
        }
        let mut seen = HashSet::new();
        seen.try_reserve(self.task_ids.len())
            .map_err(|_| HookContextError::Instruction(InstructionError::Allocation))?;
        for id in &self.task_ids {
            original
                .snapshot()
                .check()
                .map_err(HookContextError::Request)?;
            if !seen.insert(*id) {
                return Err(HookContextError::InvalidTaskSelection);
            }
        }
        Ok(())
    }
}

#[derive(Serialize)]
pub(super) struct TaskContext {
    session: RecordView,
    tasks: Vec<RecordView>,
}
async fn record(
    original: &RequestContext<'_>,
    admission: &ProjectReadAdmission<'_>,
    id: graphit_records::task_store::RecordId,
    limits: TaskStoreReadLimits,
) -> Result<Option<RecordRead>, HookContextError> {
    NativeTaskStore::read_record(
        original.snapshot(),
        admission,
        RecordGet {
            id,
            history: false,
            comments: false,
        },
        limits,
    )
    .await
    .map_err(|e| HookContextError::Task(Box::new(e)))
}
pub(super) async fn read(
    original: &RequestContext<'_>,
    selection: &TaskContextSelection,
    admission: &ProjectReadAdmission<'_>,
    limits: TaskStoreReadLimits,
) -> Result<TaskContext, HookContextError> {
    let session = match record(original, admission, selection.session_id.into(), limits).await? {
        Some(session @ RecordRead::Session(_)) => session,
        _ => return Err(HookContextError::MissingTaskSession),
    };
    let mut tasks = Vec::new();
    tasks
        .try_reserve_exact(selection.task_ids.len())
        .map_err(|_| HookContextError::Instruction(InstructionError::Allocation))?;
    for id in &selection.task_ids {
        let Some(RecordRead::Task(detail)) =
            record(original, admission, (*id).into(), limits).await?
        else {
            return Err(HookContextError::MissingTask);
        };
        if detail.task.session_id != selection.session_id {
            return Err(HookContextError::TaskSessionMismatch);
        }
        tasks.push(RecordRead::Task(detail).into());
    }
    Ok(TaskContext {
        session: session.into(),
        tasks,
    })
}
