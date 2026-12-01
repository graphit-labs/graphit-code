use super::references::{TaskReference, TaskReferenceUpdate};
pub use crate::task_comment::{TaskComment, TaskCommentId, TaskCommentKind};
use crate::{
    gates::TaskStatus,
    task_schedule::TaskSchedule,
    task_spec::{FieldUpdate, TaskId, TaskSpecification},
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::num::NonZeroU128;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SessionId(NonZeroU128);
impl SessionId {
    pub const fn new(value: NonZeroU128) -> Self {
        Self(value)
    }
    pub const fn get(self) -> NonZeroU128 {
        self.0
    }
}
impl Serialize for SessionId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&ulid::Ulid::from(self.0.get()))
    }
}
impl<'de> Deserialize<'de> for SessionId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        crate::task_spec::deserialize_identifier(deserializer).map(Self)
    }
}
/// A Task or Session identifier; the kind is resolved from the stored record.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct RecordId(NonZeroU128);
impl RecordId {
    pub const fn new(value: NonZeroU128) -> Self {
        Self(value)
    }
    pub const fn get(self) -> NonZeroU128 {
        self.0
    }
}
impl Serialize for RecordId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&ulid::Ulid::from(self.0.get()))
    }
}
impl<'de> Deserialize<'de> for RecordId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        crate::task_spec::deserialize_identifier(deserializer).map(Self)
    }
}
impl From<TaskId> for RecordId {
    fn from(id: TaskId) -> Self {
        Self(id.get())
    }
}
impl From<SessionId> for RecordId {
    fn from(id: SessionId) -> Self {
        Self(id.get())
    }
}
pub(crate) fn id(value: NonZeroU128) -> String {
    ulid::Ulid::from(value.get()).to_string()
}

// ---------------------------------------------------------------------------
// Persisted records. Unknown (legacy) fields are ignored so rows written before
// the simplification still decode: fences, leases, idempotency keys, reasons.
// ---------------------------------------------------------------------------

/// Session text, persisted under the `input` key.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct SessionInput {
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub strategy: String,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub id: SessionId,
    pub input: SessionInput,
    pub revision: u64,
    pub references: Vec<TaskReference>,
    pub status: TaskStatus,
    #[serde(default)]
    pub ownership: Ownership,
    pub progress: Option<Progress>,
    pub created_at: u64,
    pub updated_at: u64,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Task {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    pub specification: TaskSpecification,
    pub session_id: SessionId,
    pub parent_id: Option<TaskId>,
    pub depends_on: Vec<TaskId>,
    pub references: Vec<TaskReference>,
    pub status: TaskStatus,
    #[serde(default)]
    pub flagged: bool,
    #[serde(default)]
    pub ownership: Ownership,
    pub progress: Option<Progress>,
    pub created_at: u64,
    pub updated_at: u64,
}
/// Who set the record in progress, and when. Informational only; nothing is exclusive.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Ownership {
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub claimed_at: Option<u64>,
}
/// Server-derived attribution and the initial state, committed together.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Creation<T> {
    pub actor: String,
    pub record: T,
    pub references_update: TaskReferenceUpdate,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgressKind {
    Progress,
    Checkpoint,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProgressObservation {
    pub kind: ProgressKind,
    pub sequence: u64,
    pub observed_at: u64,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    pub observation: ProgressObservation,
    pub summary: String,
    #[serde(default)]
    pub next_step: String,
}
/// Event kinds. `Updated` and `CommentAdded` are written now; the others are
/// decoded from rows written before the simplification and only shown in history.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleKind {
    Updated,
    CommentAdded {},
    Claimed,
    Renewed,
    Progress,
    Released,
    Revised {},
    CheckVerified {},
    CheckSuperseded {},
    LinksUpdated {},
    FlagUpdated {},
    CommitUpdated {},
    Completed,
    Cancelled {},
}
impl LifecycleKind {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Updated => "updated",
            Self::CommentAdded {} => "comment",
            Self::Claimed => "claimed",
            Self::Renewed => "renewed",
            Self::Progress => "progress",
            Self::Released => "released",
            Self::Revised {} => "revised",
            Self::CheckVerified {} => "check_verified",
            Self::CheckSuperseded {} => "check_superseded",
            Self::LinksUpdated {} => "links_updated",
            Self::FlagUpdated {} => "flag_updated",
            Self::CommitUpdated {} => "commit_updated",
            Self::Completed => "completed",
            Self::Cancelled {} => "cancelled",
        }
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LifecycleEvent<T> {
    pub actor: String,
    pub kind: LifecycleKind,
    pub observed_at: u64,
    pub record: T,
    pub references_update: TaskReferenceUpdate,
}

// ---------------------------------------------------------------------------
// Inputs. Last write wins; no revisions, keys, reasons or claims.
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct NewSession {
    pub title: String,
    pub description: String,
    pub strategy: String,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewTask {
    pub session_id: SessionId,
    pub parent_id: Option<TaskId>,
    pub depends_on: Vec<TaskId>,
    pub title: String,
    pub description: String,
    pub task_type: String,
    pub priority: u8,
    pub schedule: Option<TaskSchedule>,
    pub acceptance: Vec<String>,
    /// Full Git object ID associated with this delivery, when applicable.
    pub commit: Option<String>,
}
/// Absent fields keep their value. `FieldUpdate::Set(None)` clears an optional value.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TaskPatch {
    pub title: Option<String>,
    pub description: Option<String>,
    pub task_type: Option<String>,
    pub priority: Option<u8>,
    pub schedule: FieldUpdate<Option<TaskSchedule>>,
    pub acceptance: Option<Vec<String>>,
    pub status: Option<TaskStatus>,
    pub flagged: Option<bool>,
    pub commit: FieldUpdate<Option<String>>,
    pub parent_id: FieldUpdate<Option<TaskId>>,
    pub depends_on: Option<Vec<TaskId>>,
}
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SessionPatch {
    pub title: Option<String>,
    pub description: Option<String>,
    pub strategy: Option<String>,
    pub status: Option<TaskStatus>,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteKind {
    #[default]
    Progress,
    Note,
    Decision,
    Problem,
    Lesson,
    Knowledge,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Note {
    pub kind: NoteKind,
    pub body: String,
    pub next_step: Option<String>,
}

// ---------------------------------------------------------------------------
// Read models.
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TaskSummary {
    pub id: TaskId,
    pub session_id: SessionId,
    pub title: String,
    pub task_type: String,
    pub priority: u8,
    pub status: TaskStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<TaskId>,
    pub depends_on: Vec<TaskId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedule: Option<TaskSchedule>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub flagged: bool,
    pub ready: bool,
    pub created_at: u64,
    pub updated_at: u64,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SessionHead {
    pub id: SessionId,
    pub title: String,
    pub status: TaskStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub completed_tasks: usize,
    /// Progress denominator: linked tasks other than Cancelled.
    pub total_tasks: usize,
    pub updated_at: u64,
    /// The latest progress note of an in-progress session. Session reads fill it so a
    /// Now card needs no further request; published Now observations carry no notes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_step: Option<String>,
}
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogueFilter {
    pub query: Option<String>,
    pub status: Option<TaskStatus>,
    pub session_id: Option<SessionId>,
    pub flagged: Option<bool>,
    pub blocked: Option<bool>,
}
/// Opaque continuation text; it grants no authority and cannot select a branch.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CatalogueCursor(#[serde(with = "graphit_core::opaque_cursor")] Box<CatalogueKey>);
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogueKey {
    pub(crate) corpus_key: String,
    pub(crate) project_id: graphit_core::project_identity::ProjectId,
    pub(crate) project_version: String,
    pub(crate) filter: CatalogueFilter,
    pub(crate) after_created_at: u64,
    pub(crate) after_id: TaskId,
}
impl std::ops::Deref for CatalogueCursor {
    type Target = CatalogueKey;
    fn deref(&self) -> &CatalogueKey {
        &self.0
    }
}
impl CatalogueCursor {
    pub(crate) fn new(key: CatalogueKey) -> Self {
        Self(Box::new(key))
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CataloguePage {
    pub results: Vec<TaskSummary>,
    pub next_cursor: Option<CatalogueCursor>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskGeneration {
    pub version: u64,
    pub physical_branch: Option<String>,
    pub inherited_target: Option<String>,
}
/// A real strict SDK index publication and its recovery identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TaskLexicalIndexPublication {
    pub generation: TaskGeneration,
    pub recovery_key: graphit_data::lance_branch_store::DeltaRecoveryKey,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TaskLexicalIndexCreation {
    NoCorpus,
    Published(TaskLexicalIndexPublication),
}
/// A complete lightweight observation from one SDK pin.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum TaskReadView {
    NoCorpus,
    Published {
        generation: TaskGeneration,
        tasks: Vec<TaskSummary>,
        sessions: Vec<SessionHead>,
    },
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TaskActivityHead {
    pub id: TaskId,
    pub session_id: SessionId,
    pub title: String,
    pub status: TaskStatus,
    pub owner: Option<String>,
    pub claimed_at: Option<u64>,
    pub updated_at: u64,
}
/// All current heads from one pin. Local section failures keep their causes.
#[derive(Debug)]
pub enum TaskHeadObservation {
    NoCorpus,
    Published {
        generation: TaskGeneration,
        tasks: Result<Vec<TaskActivityHead>, Box<super::TaskStoreError>>,
        sessions: Result<Vec<SessionHead>, Box<super::TaskStoreError>>,
    },
}
/// One history entry: who changed what, and when.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub at: u64,
    pub actor: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields_changed: Vec<String>,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TaskRead {
    pub task: Task,
    pub ready: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history: Option<Vec<HistoryEntry>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comments: Option<Vec<TaskComment>>,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SessionRead {
    pub session: Session,
    pub tasks: Vec<TaskSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history: Option<Vec<HistoryEntry>>,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RecordRead {
    Task(Box<TaskRead>),
    Session(Box<SessionRead>),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecordGet {
    pub id: RecordId,
    pub history: bool,
    pub comments: bool,
}
/// Maximum history entries and comments returned inline by a read.
pub const DETAIL_LIMIT: usize = 50;
