//! Compose the approved local PROJECT Now wire from real authenticated head readers.
//!
//! Each corpus has its own SDK pin; this result does not grant authority or promise a
//! cross-corpus transaction.
//!
//! ```
//! use graphit_daemon::project_now::{NowErrorCode, NowLocal, SectionAvailability};
//! fn serialize_observed(now: &NowLocal) -> serde_json::Value {
//!     let _project = now.project_id();
//!     let _time = now.generated_at();
//!     let tasks = now.sections().tasks();
//!     let _metadata = (tasks.availability(), tasks.total(), tasks.has_more(), tasks.error());
//!     serde_json::to_value(now).unwrap()
//! }
//! assert_eq!(serde_json::to_string(&NowErrorCode::Forbidden).unwrap(), "\"forbidden\"");
//! assert_eq!(serde_json::to_string(&SectionAvailability::NoCorpus).unwrap(), "\"no_corpus\"");
//! ```
#![cfg(any(target_os = "linux", target_os = "macos", windows))]

use graphit_auth::{AuthError, Permission, Principal, ProjectSelection, authorize};
use graphit_core::{
    artifact_store::StoreOwner, file_io::SnapshotContext, module_settings::Module,
    project_identity::ProjectId,
};
use graphit_data::knowledge_index::{
    KnowledgeHead, KnowledgeHeadRead, KnowledgeHeadReadLimits, KnowledgeIndexError,
    read_native_knowledge_heads,
};
use graphit_hub::policy::RequestContext;
use graphit_records::{
    gates::TaskStatus,
    memory_store::{
        MemoryActivityHead, MemoryHeadRead, MemoryHeadReadLimits, MemoryId, MemoryStoreError,
        NativeMemoryStore,
    },
    task_spec::TaskId,
    task_store::{
        NativeTaskStore, SessionHead, SessionId, TaskActivityHead, TaskHeadObservation,
        TaskStoreError, TaskStoreReadLimits,
    },
};
use serde::Serialize;
use std::{
    error::Error,
    fmt, io,
    time::{SystemTime, UNIX_EPOCH},
};

const SAFE_COUNT_MAX: u64 = 9_007_199_254_740_991;
const SECTION_ITEMS: usize = 20;

/// Explicit producer limits; none is a display limit or an authority decision.
#[derive(Clone, Copy)]
pub struct ProjectNowLimits {
    pub task: TaskStoreReadLimits,
    pub memory: MemoryHeadReadLimits,
    pub knowledge: KnowledgeHeadReadLimits,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SectionAvailability {
    Available,
    NoCorpus,
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NowErrorCode {
    Forbidden,
    Unavailable,
    InvalidData,
    LimitExceeded,
    CountsUnavailable,
}

/// A read-only, finite wire section. Failed sections cannot retain items or counts.
#[derive(Clone, Debug, Serialize)]
pub struct NowSection<T> {
    availability: SectionAvailability,
    items: Vec<T>,
    total: Option<u64>,
    has_more: Option<bool>,
    error: Option<NowErrorCode>,
}
impl<T> NowSection<T> {
    pub fn availability(&self) -> SectionAvailability {
        self.availability
    }
    pub fn items(&self) -> &[T] {
        &self.items
    }
    pub fn total(&self) -> Option<u64> {
        self.total
    }
    pub fn has_more(&self) -> Option<bool> {
        self.has_more
    }
    pub fn error(&self) -> Option<NowErrorCode> {
        self.error
    }
    fn failed(error: NowErrorCode) -> Self {
        Self {
            availability: SectionAvailability::Failed,
            items: vec![],
            total: None,
            has_more: None,
            error: Some(error),
        }
    }
    fn absent() -> Self {
        Self {
            availability: SectionAvailability::NoCorpus,
            items: vec![],
            total: Some(0),
            has_more: Some(false),
            error: None,
        }
    }
    fn available(items: Vec<T>, total: u64) -> Self {
        let has_more = u128::from(total) > items.len() as u128;
        Self {
            availability: SectionAvailability::Available,
            items,
            total: Some(total),
            has_more: Some(has_more),
            error: None,
        }
    }
}

/// Allowlisted data, deliberately separate from the stored Task object.
#[derive(Clone, Debug, Serialize)]
pub struct NowTask {
    pub id: TaskId,
    pub session_id: SessionId,
    pub title: String,
    pub owner: String,
    pub updated_at: String,
}
#[derive(Clone, Debug, Serialize)]
pub struct NowSession {
    pub id: SessionId,
    pub title: String,
    pub owner: String,
    pub updated_at: String,
    pub completed_tasks: u64,
    pub total_tasks: u64,
}
#[derive(Clone, Debug, Serialize)]
pub struct NowMemory {
    pub id: MemoryId,
    pub title: String,
    pub updated_by: String,
    pub updated_at: String,
}
#[derive(Clone, Debug, Serialize)]
pub struct NowKnowledge {
    pub slug: String,
    pub title: String,
    pub updated_at: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct NowSections {
    tasks: NowSection<NowTask>,
    sessions: NowSection<NowSession>,
    memories: NowSection<NowMemory>,
    knowledge: NowSection<NowKnowledge>,
}
impl NowSections {
    pub fn tasks(&self) -> &NowSection<NowTask> {
        &self.tasks
    }
    pub fn sessions(&self) -> &NowSection<NowSession> {
        &self.sessions
    }
    pub fn memories(&self) -> &NowSection<NowMemory> {
        &self.memories
    }
    pub fn knowledge(&self) -> &NowSection<NowKnowledge> {
        &self.knowledge
    }
}

/// Owned output data. Scope, version, SDK handles and authority stay internal.
#[derive(Clone, Debug, Serialize)]
pub struct NowLocal {
    project_id: ProjectId,
    generated_at: String,
    sections: NowSections,
}
impl NowLocal {
    pub fn project_id(&self) -> ProjectId {
        self.project_id
    }
    pub fn generated_at(&self) -> &str {
        &self.generated_at
    }
    pub fn sections(&self) -> &NowSections {
        &self.sections
    }
}

/// Whole-operation failures retain the local cause, without a serializable wire.
#[derive(Debug)]
pub enum ProjectNowError {
    Request(io::Error),
    Scope(io::Error),
    Clock(io::Error),
}
impl fmt::Display for ProjectNowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Request(_) => "Now original request failed",
            Self::Scope(_) => "Now original project identity failed",
            Self::Clock(_) => "Now observation clock failed",
        })
    }
}
impl Error for ProjectNowError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(match self {
            Self::Request(e) | Self::Scope(e) | Self::Clock(e) => e,
        })
    }
}

struct Observation {
    generated_at: String,
}
impl Observation {
    fn at(time: SystemTime) -> io::Result<Self> {
        Ok(Self {
            generated_at: system_time_ns(time)?,
        })
    }
}
fn system_time_ns(time: SystemTime) -> io::Result<String> {
    let (duration, negative) = match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => (duration, false),
        Err(error) => (error.duration(), true),
    };
    let nanos = i128::try_from(duration.as_nanos())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let value = if negative {
        nanos.checked_neg().ok_or(io::ErrorKind::InvalidData)?
    } else {
        nanos
    };
    Ok(value.to_string())
}
fn milliseconds_ns(time: u64) -> String {
    // Every u64 millisecond value fits in u128 nanoseconds.
    u128::from(time)
        .checked_mul(1_000_000)
        .expect("u64 milliseconds fit in u128 nanoseconds")
        .to_string()
}
fn safe_count(value: usize) -> Result<u64, NowErrorCode> {
    u64::try_from(value)
        .ok()
        .filter(|n| *n <= SAFE_COUNT_MAX)
        .ok_or(NowErrorCode::LimitExceeded)
}
/// In progress with a recorded starter. Nothing expires; starting is not exclusive.
fn active(status: TaskStatus, owner: Option<&String>) -> bool {
    status == TaskStatus::InProgress && owner.is_some()
}

fn auth_code(error: &AuthError) -> NowErrorCode {
    match error {
        AuthError::Denied | AuthError::Expired => NowErrorCode::Forbidden,
        AuthError::Invalid | AuthError::Request | AuthError::Unavailable => {
            NowErrorCode::Unavailable
        }
    }
}
fn task_code(error: &TaskStoreError) -> NowErrorCode {
    match error {
        TaskStoreError::Auth(e) => auth_code(e),
        TaskStoreError::WrongAdmission => NowErrorCode::Forbidden,
        TaskStoreError::Invalid(_)
        | TaskStoreError::MissingSession
        | TaskStoreError::IncompleteCorpus
        | TaskStoreError::VectorDistance(_) => NowErrorCode::InvalidData,
        TaskStoreError::CountsUnavailable => NowErrorCode::CountsUnavailable,
        TaskStoreError::Request(_)
        | TaskStoreError::Arrow(_)
        | TaskStoreError::Json(_)
        | TaskStoreError::Specification(_)
        | TaskStoreError::Reference(_)
        | TaskStoreError::Gate(_)
        | TaskStoreError::Store(_)
        | TaskStoreError::Branch(_)
        | TaskStoreError::Commit(_)
        | TaskStoreError::WriterAcquisition(_)
        | TaskStoreError::MissingTask
        | TaskStoreError::InvalidCursor
        | TaskStoreError::Random(_)
        | TaskStoreError::Confirmed { .. }
        | TaskStoreError::LexicalIndexConfirmed { .. } => NowErrorCode::Unavailable,
    }
}
fn memory_code(error: &MemoryStoreError) -> NowErrorCode {
    match error {
        MemoryStoreError::Auth(e) => auth_code(e),
        MemoryStoreError::WrongAdmission => NowErrorCode::Forbidden,
        MemoryStoreError::Invalid(_)
        | MemoryStoreError::IncompleteCorpus
        | MemoryStoreError::VectorDistance(_) => NowErrorCode::InvalidData,
        MemoryStoreError::Limit(_) => NowErrorCode::LimitExceeded,
        MemoryStoreError::Request(_)
        | MemoryStoreError::Arrow(_)
        | MemoryStoreError::Json(_)
        | MemoryStoreError::References(_)
        | MemoryStoreError::Store(_)
        | MemoryStoreError::Branch(_)
        | MemoryStoreError::Commit(_)
        | MemoryStoreError::WriterAcquisition(_)
        | MemoryStoreError::IdempotencyConflict
        | MemoryStoreError::NotFound
        | MemoryStoreError::RevisionConflict { .. }
        | MemoryStoreError::NoChange
        | MemoryStoreError::LexicalIndexUnavailable(_)
        | MemoryStoreError::IndexConfirmed { .. }
        | MemoryStoreError::UserConfirmed { .. }
        | MemoryStoreError::UserIndexConfirmed { .. }
        | MemoryStoreError::UserEmbeddingConfirmed { .. }
        | MemoryStoreError::EmbeddingConfirmed { .. }
        | MemoryStoreError::Confirmed { .. } => NowErrorCode::Unavailable,
    }
}
fn knowledge_code(error: &KnowledgeIndexError) -> NowErrorCode {
    match error {
        KnowledgeIndexError::Auth(e) => auth_code(e),
        KnowledgeIndexError::InputStream(stream) => {
            let mut cause: Option<&(dyn Error + 'static)> = Some(stream.as_ref());
            while let Some(error) = cause {
                if let Some(index) = error.downcast_ref::<KnowledgeIndexError>() {
                    return knowledge_code(index);
                }
                if let Some(auth) = error.downcast_ref::<AuthError>() {
                    return auth_code(auth);
                }
                cause = error.source();
            }
            NowErrorCode::Unavailable
        }
        KnowledgeIndexError::InvalidField(_) | KnowledgeIndexError::DuplicateSlug => {
            NowErrorCode::InvalidData
        }
        KnowledgeIndexError::LimitExceeded(_) | KnowledgeIndexError::Overflow(_) => {
            NowErrorCode::LimitExceeded
        }
        KnowledgeIndexError::Request(_)
        | KnowledgeIndexError::Projection(_)
        | KnowledgeIndexError::Arrow(_)
        | KnowledgeIndexError::ReferenceSerialization(_)
        | KnowledgeIndexError::Store(_)
        | KnowledgeIndexError::Branch(_)
        | KnowledgeIndexError::WriterAcquisition(_)
        | KnowledgeIndexError::InitialTargetChanged
        | KnowledgeIndexError::PartialDefault { .. } => NowErrorCode::Unavailable,
    }
}

fn check_original(original: &SnapshotContext) -> Result<(), ProjectNowError> {
    original.check().map_err(ProjectNowError::Request)
}
fn project_identity(
    original: &SnapshotContext,
    project: ProjectSelection<'_>,
) -> Result<ProjectId, ProjectNowError> {
    check_original(original)?;
    let outcome = (|| {
        let StoreOwner::Project { project_id } = project.scope.owner() else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        if project.version.scope() != project.scope.owner_root() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(*project_id)
    })();
    check_original(original)?;
    outcome.map_err(ProjectNowError::Scope)
}
fn tasks_section(mut heads: Vec<TaskActivityHead>) -> NowSection<NowTask> {
    heads.retain(|h| active(h.status, h.owner.as_ref()));
    let total = match safe_count(heads.len()) {
        Ok(n) => n,
        Err(e) => return NowSection::failed(e),
    };
    heads.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.id.get().cmp(&b.id.get()))
    });
    let items = heads
        .into_iter()
        .take(SECTION_ITEMS)
        .map(|h| NowTask {
            id: h.id,
            session_id: h.session_id,
            title: h.title,
            owner: h.owner.expect("active owner"),
            updated_at: milliseconds_ns(h.updated_at),
        })
        .collect();
    NowSection::available(items, total)
}
fn sessions_section(mut heads: Vec<SessionHead>) -> NowSection<NowSession> {
    heads.retain(|h| active(h.status, h.owner.as_ref()));
    let total = match safe_count(heads.len()) {
        Ok(n) => n,
        Err(e) => return NowSection::failed(e),
    };
    // Validate the full active section before selecting its display rows.
    if heads
        .iter()
        .any(|h| safe_count(h.completed_tasks).is_err() || safe_count(h.total_tasks).is_err())
    {
        return NowSection::failed(NowErrorCode::LimitExceeded);
    }
    heads.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.id.get().cmp(&b.id.get()))
    });
    let items = heads
        .into_iter()
        .take(SECTION_ITEMS)
        .map(|h| NowSession {
            id: h.id,
            title: h.title,
            owner: h.owner.expect("active owner"),
            updated_at: milliseconds_ns(h.updated_at),
            completed_tasks: safe_count(h.completed_tasks).expect("checked count"),
            total_tasks: safe_count(h.total_tasks).expect("checked count"),
        })
        .collect();
    NowSection::available(items, total)
}
fn memories_section(mut heads: Vec<MemoryActivityHead>) -> NowSection<NowMemory> {
    let total = match safe_count(heads.len()) {
        Ok(n) => n,
        Err(e) => return NowSection::failed(e),
    };
    heads.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    let items = heads
        .into_iter()
        .take(SECTION_ITEMS)
        .map(|h| NowMemory {
            id: h.id,
            title: h.title,
            updated_by: h.updated_by,
            updated_at: milliseconds_ns(h.updated_at),
        })
        .collect();
    NowSection::available(items, total)
}
fn knowledge_section(mut heads: Vec<KnowledgeHead>) -> NowSection<NowKnowledge> {
    let total = match safe_count(heads.len()) {
        Ok(n) => n,
        Err(e) => return NowSection::failed(e),
    };
    heads.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.slug.cmp(&b.slug))
    });
    let items: Result<Vec<_>, _> = heads
        .into_iter()
        .take(SECTION_ITEMS)
        .map(|h| {
            let updated_at = h.updated_at.map(system_time_ns).transpose()?;
            Ok::<_, io::Error>(NowKnowledge {
                slug: h.slug,
                title: h.title,
                updated_at,
            })
        })
        .collect();
    match items {
        Ok(items) => NowSection::available(items, total),
        Err(_) => NowSection::failed(NowErrorCode::LimitExceeded),
    }
}
fn task_sections(
    observation: TaskHeadObservation,
) -> (NowSection<NowTask>, NowSection<NowSession>) {
    match observation {
        TaskHeadObservation::NoCorpus => (NowSection::absent(), NowSection::absent()),
        TaskHeadObservation::Published {
            tasks, sessions, ..
        } => (
            match tasks {
                Ok(heads) => tasks_section(heads),
                Err(e) => NowSection::failed(task_code(&e)),
            },
            match sessions {
                Ok(heads) => sessions_section(heads),
                Err(e) => NowSection::failed(task_code(&e)),
            },
        ),
    }
}

/// Read the principal's selected PROJECT/version. Each module section needs its own
/// read permission; a missing permission fails only that section.
pub async fn read_project_now(
    principal: &Principal,
    request: &RequestContext<'_>,
    limits: ProjectNowLimits,
) -> Result<NowLocal, ProjectNowError> {
    let original = request.snapshot();
    check_original(original)?;
    let project = principal
        .project()
        .map_err(|_| ProjectNowError::Scope(io::ErrorKind::InvalidInput.into()))?;
    let project_id = project_identity(original, project)?;
    let observation = Observation::at(SystemTime::now()).map_err(ProjectNowError::Clock)?;
    let read = |module| authorize(principal, Permission::Read(module));

    tracing::debug!("Task begin");
    let (tasks, sessions) = match read(Module::Task) {
        Err(error) => (
            NowSection::failed(auth_code(&error)),
            NowSection::failed(auth_code(&error)),
        ),
        Ok(()) => {
            let result = NativeTaskStore::observe_heads(original, principal, limits.task).await;
            check_original(original)?;
            match result {
                Ok(heads) => task_sections(heads),
                Err(error) => (
                    NowSection::failed(task_code(&error)),
                    NowSection::failed(task_code(&error)),
                ),
            }
        }
    };
    tracing::debug!("Memory begin");
    let memories = match read(Module::Memory) {
        Err(error) => NowSection::failed(auth_code(&error)),
        Ok(()) => {
            let result = NativeMemoryStore::observe_heads(original, principal, limits.memory).await;
            check_original(original)?;
            match result {
                Ok(MemoryHeadRead::NoCorpus) => NowSection::absent(),
                Ok(MemoryHeadRead::Published { heads, .. }) => memories_section(heads),
                Err(error) => NowSection::failed(memory_code(&error)),
            }
        }
    };
    tracing::debug!("Knowledge begin");
    let knowledge = match read(Module::Knowledge) {
        Err(error) => NowSection::failed(auth_code(&error)),
        Ok(()) => {
            let result = read_native_knowledge_heads(original, principal, limits.knowledge).await;
            check_original(original)?;
            match result {
                Ok(KnowledgeHeadRead::NoCorpus) => NowSection::absent(),
                Ok(KnowledgeHeadRead::Published { heads, .. }) => knowledge_section(heads),
                Err(error) => NowSection::failed(knowledge_code(&error)),
            }
        }
    };
    tracing::debug!("Knowledge end");
    check_original(original)?;
    Ok(NowLocal {
        project_id,
        generated_at: observation.generated_at,
        sections: NowSections {
            tasks,
            sessions,
            memories,
            knowledge,
        },
    })
}

#[cfg(test)]
pub(crate) mod tests;
