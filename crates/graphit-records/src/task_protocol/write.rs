use super::*;
use crate::{
    gates::TaskStatus,
    reference_projection::AuthoredReferencesField,
    task_spec::{FieldUpdate, TaskId},
    task_store::*,
};
use graphit_auth::Principal;
use graphit_core::file_io::SnapshotContext;
use std::sync::Arc;

fn forbid(present: bool, message: &'static str) -> Result<(), TaskStoreError> {
    if present {
        Err(TaskStoreError::Invalid(message))
    } else {
        Ok(())
    }
}
fn task_patch(input: &SaveInput) -> Result<TaskPatch, TaskStoreError> {
    forbid(input.strategy.is_some(), "strategy applies to sessions")?;
    forbid(
        input.session_id.is_some(),
        "a task cannot move to another session",
    )?;
    Ok(TaskPatch {
        title: input.title.clone(),
        description: input.description.clone(),
        task_type: input.task_type.clone(),
        priority: input.priority,
        schedule: input.schedule,
        acceptance: input.acceptance.clone(),
        status: input.status,
        flagged: input.flagged,
        commit: input.commit.clone(),
        parent_id: input.parent_id,
        depends_on: input.depends_on.clone(),
    })
}
fn session_patch(input: &SaveInput) -> Result<SessionPatch, TaskStoreError> {
    forbid(
        input.session_id.is_some()
            || !matches!(input.parent_id, FieldUpdate::Keep)
            || input.depends_on.is_some()
            || input.task_type.is_some()
            || input.priority.is_some()
            || !matches!(input.schedule, FieldUpdate::Keep)
            || input.acceptance.is_some()
            || input.flagged.is_some()
            || !matches!(input.commit, FieldUpdate::Keep),
        "only title, description, strategy, status and references apply to sessions",
    )?;
    Ok(SessionPatch {
        title: input.title.clone(),
        description: input.description.clone(),
        strategy: input.strategy.clone(),
        status: input.status,
    })
}
fn new_task(input: SaveInput) -> Result<NewTask, TaskStoreError> {
    forbid(input.strategy.is_some(), "strategy applies to sessions")?;
    // Restating the starting state is accepted; another status comes after creation.
    forbid(
        input
            .status
            .is_some_and(|status| status != TaskStatus::Open),
        "a new task starts open; save another status after creating it",
    )?;
    forbid(
        input.flagged == Some(true),
        "a new task starts unflagged; flag it after creating it",
    )?;
    let set = |update| match update {
        FieldUpdate::Set(value) => value,
        FieldUpdate::Keep => None,
    };
    Ok(NewTask {
        session_id: input.session_id.ok_or(TaskStoreError::Invalid(
            "session_id is required to create a task",
        ))?,
        parent_id: match input.parent_id {
            FieldUpdate::Set(parent) => parent,
            FieldUpdate::Keep => None,
        },
        depends_on: input.depends_on.unwrap_or_default(),
        title: input.title.unwrap_or_default(),
        description: input.description.unwrap_or_default(),
        task_type: input.task_type.unwrap_or_else(|| "task".into()),
        priority: input.priority.unwrap_or(2),
        schedule: match input.schedule {
            FieldUpdate::Set(schedule) => schedule,
            FieldUpdate::Keep => None,
        },
        acceptance: input.acceptance.unwrap_or_default(),
        commit: set(input.commit),
    })
}

/// Dispatches classified native writes without recreating authority.
pub async fn execute_write(
    mut request: WriteRequest,
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    limits: TaskStoreWriteLimits,
) -> Result<WriteResponse, TaskStoreError> {
    original.check()?;
    if !request
        .accepted_permissions()
        .iter()
        .any(|permission| admission.has(*permission))
    {
        return Err(graphit_auth::AuthError::Denied.into());
    }
    let references = request.take_references();
    let entries = reference_entries(&references, original, limits.references)?;
    let authored = || match &references {
        FieldUpdate::Keep => AuthoredReferencesField::Omitted,
        FieldUpdate::Set(serde_json::Value::Null) => AuthoredReferencesField::Null,
        FieldUpdate::Set(serde_json::Value::Array(_)) => {
            AuthoredReferencesField::Sequence(&entries)
        }
        FieldUpdate::Set(_) => AuthoredReferencesField::NonSequence,
    };
    let saved = |id: RecordId, status: TaskStatus| WriteResponse::Saved { id, status };
    Ok(match request {
        WriteRequest::Save(input) => match (input.id, input.kind) {
            (None, None) => {
                return Err(TaskStoreError::Invalid(
                    "kind is required to create a record",
                ));
            }
            (None, Some(RecordKind::Session)) => {
                session_patch(&input)?;
                forbid(
                    input
                        .status
                        .is_some_and(|status| status != TaskStatus::Open),
                    "a new session starts open; save another status after creating it",
                )?;
                let session = Box::pin(NativeTaskStore::create_session(
                    original,
                    admission,
                    NewSession {
                        title: input.title.unwrap_or_default(),
                        description: input.description.unwrap_or_default(),
                        strategy: input.strategy.unwrap_or_default(),
                    },
                    authored(),
                    limits,
                ))
                .await?;
                saved(session.id.into(), session.status)
            }
            (None, Some(RecordKind::Task)) => {
                let task = Box::pin(NativeTaskStore::create_task(
                    original,
                    admission,
                    new_task(*input)?,
                    authored(),
                    limits,
                ))
                .await?;
                saved(task.specification.id.into(), task.status)
            }
            (Some(id), kind) => {
                // Without `kind`, a field that only fits a session selects the session.
                let patch = match task_patch(&input) {
                    Err(_) if kind.is_none() => None,
                    patch => (kind != Some(RecordKind::Session))
                        .then_some(patch)
                        .transpose()?,
                };
                if let Some(patch) = patch {
                    let task = Box::pin(NativeTaskStore::update_task(
                        original,
                        admission,
                        TaskId::new(id.get()),
                        patch,
                        authored(),
                        limits,
                    ))
                    .await;
                    match task {
                        Ok(task) => return Ok(saved(id, task.status)),
                        Err(TaskStoreError::MissingTask) if kind.is_none() => {}
                        Err(error) => return Err(error),
                    }
                }
                let session = Box::pin(NativeTaskStore::update_session(
                    original,
                    admission,
                    SessionId::new(id.get()),
                    session_patch(&input)?,
                    authored(),
                    limits,
                ))
                .await?;
                saved(id, session.status)
            }
        },
        WriteRequest::Note(input) => {
            Box::pin(NativeTaskStore::add_note(
                original,
                admission,
                input.id,
                Note {
                    kind: input.kind,
                    body: input.body,
                    next_step: input.next_step,
                },
                authored(),
                limits,
            ))
            .await?;
            WriteResponse::Noted { id: input.id }
        }
    })
}

fn reference_entries<'a>(
    field: &'a FieldUpdate<serde_json::Value>,
    original: &SnapshotContext,
    limits: TaskReferencesInputLimits,
) -> Result<Vec<crate::reference_projection::AuthoredReferenceEntry<'a>>, TaskStoreError> {
    use crate::reference_projection::{AuthoredReferenceEntry as Entry, ReferenceCandidate};
    original.check()?;
    let FieldUpdate::Set(serde_json::Value::Array(values)) = field else {
        return Ok(Vec::new());
    };
    if values.len() > limits.max_entries.get() {
        return Err(TaskStoreError::Invalid("reference input entry limit"));
    }
    let mut bytes = 0usize;
    let mut entries = Vec::new();
    for value in values {
        original.check()?;
        let candidate = (|| {
            let entry = value.as_object()?;
            if entry
                .keys()
                .any(|k| !matches!(k.as_str(), "target" | "relation" | "field"))
            {
                return None;
            }
            let target = entry.get("target")?.as_object()?;
            if target
                .keys()
                .any(|k| !matches!(k.as_str(), "type" | "id" | "scope" | "scope_id" | "context"))
            {
                return None;
            }
            let optional = |map: &'a serde_json::Map<String, serde_json::Value>,
                            key|
             -> Option<Option<&'a str>> {
                match map.get(key) {
                    None => Some(None),
                    Some(v) => v.as_str().map(Some),
                }
            };
            Some(ReferenceCandidate {
                target_type: target.get("type")?.as_str()?,
                id: target.get("id")?.as_str()?,
                scope: optional(target, "scope")?,
                scope_id: optional(target, "scope_id")?,
                context: optional(target, "context")?,
                relation: entry.get("relation")?.as_str()?,
                field: optional(entry, "field")?,
            })
        })();
        if let Some(c) = candidate {
            for text in [
                Some(c.target_type),
                Some(c.id),
                c.scope,
                c.scope_id,
                c.context,
                Some(c.relation),
                c.field,
            ]
            .into_iter()
            .flatten()
            {
                bytes = bytes
                    .checked_add(text.len())
                    .filter(|n| *n <= limits.max_text_bytes.get())
                    .ok_or(TaskStoreError::Invalid("reference input text byte limit"))?;
            }
            entries.push(Entry::Tuple(c));
        } else {
            entries.push(Entry::InvalidShape);
        }
    }
    original.check()?;
    Ok(entries)
}
