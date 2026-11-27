use crate::{
    gates::TaskStatus,
    task_schedule::TaskSchedule,
    task_spec::{FieldUpdate, TaskId},
    task_store::*,
};
use serde::{Deserialize, Serialize, Serializer};
use std::num::NonZeroUsize;

pub const DEFAULT_LIMIT: usize = 20;
pub const MAX_LIMIT: usize = 100;
/// Search ranks at most this many hits before paging.
pub const SEARCH_TOP_K: usize = 200;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordKind {
    Task,
    Session,
}

fn keep<T>(value: &FieldUpdate<T>) -> bool {
    matches!(value, FieldUpdate::Keep)
}
fn serialize_update<T: Serialize, S: Serializer>(
    value: &FieldUpdate<T>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match value {
        FieldUpdate::Keep => serializer.serialize_none(),
        FieldUpdate::Set(value) => value.serialize(serializer),
    }
}

/// List or search tasks (default) or sessions. `text` switches to ranked search.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FindInput {
    pub kind: Option<RecordKind>,
    pub text: Option<String>,
    #[serde(default)]
    pub mode: TaskSearchMode,
    pub status: Option<TaskStatus>,
    pub session_id: Option<SessionId>,
    pub blocked: Option<bool>,
    pub flagged: Option<bool>,
    pub limit: Option<NonZeroUsize>,
    pub cursor: Option<String>,
}
impl FindInput {
    pub fn limit(&self) -> NonZeroUsize {
        self.limit
            .map(|limit| limit.min(NonZeroUsize::new(MAX_LIMIT).expect("nonzero")))
            .unwrap_or(NonZeroUsize::new(DEFAULT_LIMIT).expect("nonzero"))
    }
    /// The ranked-search query for a task find with `text`; None otherwise.
    pub fn search_query(&self) -> Result<Option<TaskLexicalQuery>, TaskStoreError> {
        let Some(text) = &self.text else {
            return Ok(None);
        };
        if self.kind == Some(RecordKind::Session) {
            return Ok(None);
        }
        let page_size = self.limit();
        Ok(Some(TaskLexicalQuery {
            mode: self.mode,
            text: text.clone(),
            filter: TaskSearchFilter {
                status: self.status,
                session_id: self.session_id,
                flagged: self.flagged,
                blocked: self.blocked,
            },
            page_size,
            top_k: NonZeroUsize::new(SEARCH_TOP_K.max(page_size.get())).expect("nonzero"),
            cursor: self.cursor.clone().map(opaque).transpose()?,
        }))
    }
}
pub(super) fn opaque<T: serde::de::DeserializeOwned>(text: String) -> Result<T, TaskStoreError> {
    serde_json::from_value(serde_json::Value::String(text))
        .map_err(|_| TaskStoreError::InvalidCursor)
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GetInput {
    pub id: RecordId,
    #[serde(default)]
    pub history: bool,
    #[serde(default)]
    pub comments: bool,
}

/// Create (no `id`; `kind` required) or update (`id`) a Task or Session.
/// Absent fields keep their value; `null` clears an optional one.
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveInput {
    pub id: Option<RecordId>,
    pub kind: Option<RecordKind>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub strategy: Option<String>,
    pub session_id: Option<SessionId>,
    #[serde(
        default,
        skip_serializing_if = "keep",
        serialize_with = "serialize_update"
    )]
    pub parent_id: FieldUpdate<Option<TaskId>>,
    pub depends_on: Option<Vec<TaskId>>,
    pub task_type: Option<String>,
    pub priority: Option<u8>,
    #[serde(
        default,
        skip_serializing_if = "keep",
        serialize_with = "serialize_update"
    )]
    pub schedule: FieldUpdate<Option<TaskSchedule>>,
    pub acceptance: Option<Vec<String>>,
    pub flagged: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "keep",
        serialize_with = "serialize_update"
    )]
    pub commit: FieldUpdate<Option<String>>,
    pub status: Option<TaskStatus>,
    #[serde(
        default,
        skip_serializing_if = "keep",
        serialize_with = "serialize_update"
    )]
    pub references: FieldUpdate<serde_json::Value>,
}

/// Progress (default; overwrites the current progress) or a Task comment.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoteInput {
    pub id: RecordId,
    pub body: String,
    #[serde(default)]
    pub kind: NoteKind,
    pub next_step: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "keep",
        serialize_with = "serialize_update"
    )]
    pub references: FieldUpdate<serde_json::Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(
    tag = "operation",
    content = "input",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum ReadRequest {
    Find(FindInput),
    Get(GetInput),
    SessionHeads,
}

impl ReadRequest {
    /// The ranked task search this request performs, if any. Hosts run semantic
    /// and hybrid modes themselves because they need an embedding model.
    pub fn search(&self) -> Result<Option<TaskLexicalQuery>, TaskStoreError> {
        match self {
            Self::Find(find) => find.search_query(),
            _ => Ok(None),
        }
    }
    /// True when the search needs an embedding model.
    pub fn semantic(&self) -> bool {
        self.search()
            .ok()
            .flatten()
            .is_some_and(|query| query.mode != TaskSearchMode::Fts)
    }
}

/// Native writes only; inputs cannot choose an actor, scope, branch or admission class.
#[derive(Serialize, Deserialize)]
#[serde(
    tag = "operation",
    content = "input",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum WriteRequest {
    Save(Box<SaveInput>),
    Note(NoteInput),
}
impl WriteRequest {
    pub(super) fn take_references(&mut self) -> FieldUpdate<serde_json::Value> {
        match self {
            Self::Save(input) => std::mem::take(&mut input.references),
            Self::Note(input) => std::mem::take(&mut input.references),
        }
    }
    /// The admission a host requests for this write.
    pub fn required_operation(&self) -> graphit_auth::ProjectWriteOperation {
        use graphit_auth::ProjectWriteOperation as Op;
        match self {
            Self::Save(_) => Op::Task,
            Self::Note(_) => Op::OwnTask,
        }
    }
    /// Every admission class that may perform this write.
    pub fn accepts(&self, operation: graphit_auth::ProjectWriteOperation) -> bool {
        use graphit_auth::ProjectWriteOperation as Op;
        match self {
            Self::Save(_) => matches!(operation, Op::Task | Op::CoordinateTask),
            Self::Note(_) => matches!(operation, Op::OwnTask | Op::Task | Op::CoordinateTask),
        }
    }
}
