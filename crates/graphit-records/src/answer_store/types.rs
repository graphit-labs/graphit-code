//! The public Answer data: documents, their history and thread, inputs and errors. Memory
//! attributes and tags never appear here.
use super::model::{AnswerOrigin, AnswerQuote, AnswerShare, AnswerTurn, SharedFrom};
use crate::memory_store::{
    MemoryEmbeddingUnavailable, MemoryId, MemoryReference, MemoryStoreError,
};
use graphit_core::project_identity::ProjectId;
use serde::Serialize;
use std::{
    error::Error,
    fmt,
    num::{NonZeroU64, NonZeroUsize},
};

/// An Answer's id: a ULID shared by its USER original and its PROJECT copy.
pub type AnswerId = MemoryId;

/// Largest markdown document of one revision.
pub const MAX_DOCUMENT_BYTES: usize = 256 * 1024;
/// Largest question an Answer records.
pub const MAX_QUESTION_BYTES: usize = 16 * 1024;
/// Longest title, in characters.
pub const MAX_TITLE_CHARS: usize = 120;

/// Where an Answer lives: the caller's private USER scope or a project version.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AnswerScope {
    User,
    Project {
        project_id: ProjectId,
        version: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Answer {
    pub id: AnswerId,
    pub scope: AnswerScope,
    pub revision: u64,
    pub title: String,
    pub question: String,
    /// Markdown.
    pub document: String,
    pub origin: AnswerOrigin,
    pub shared_from: Option<SharedFrom>,
    /// Refinements and edits so far.
    pub turn_count: u64,
    pub references: Vec<MemoryReference>,
    pub reference_generation: u64,
    pub created_by: String,
    pub updated_by: String,
    pub created_at: u64,
    pub updated_at: u64,
}

/// An Answer without its document and references, for lists.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct AnswerSummary {
    pub id: AnswerId,
    pub scope: AnswerScope,
    pub revision: u64,
    pub title: String,
    pub question: String,
    pub origin: AnswerOrigin,
    pub shared_from: Option<SharedFrom>,
    pub turn_count: u64,
    pub created_by: String,
    pub updated_by: String,
    pub created_at: u64,
    pub updated_at: u64,
}
impl From<&Answer> for AnswerSummary {
    fn from(a: &Answer) -> Self {
        Self {
            id: a.id,
            scope: a.scope.clone(),
            revision: a.revision,
            title: a.title.clone(),
            question: a.question.clone(),
            origin: a.origin.clone(),
            shared_from: a.shared_from.clone(),
            turn_count: a.turn_count,
            created_by: a.created_by.clone(),
            updated_by: a.updated_by.clone(),
            created_at: a.created_at,
            updated_at: a.updated_at,
        }
    }
}

/// What one revision did.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AnswerChange {
    Created,
    /// A refinement or a direct edit.
    Turn {
        turn: Box<AnswerTurn>,
    },
    /// Shared into or unshared from a project.
    Share {
        share: Box<AnswerShare>,
    },
    /// A change without an Answer annotation (references only).
    Updated,
    Deleted {
        reason: String,
    },
}
/// One revision with its author and the document it produced.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct AnswerRevision {
    pub revision: u64,
    pub by: String,
    pub at: u64,
    pub change: AnswerChange,
    pub title: String,
    pub document: String,
}
/// The conversation around an Answer, rebuilt from its revisions: the question first, then
/// every refinement, edit, share and unshare.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AnswerThreadEntry {
    Question {
        revision: u64,
        by: String,
        at: u64,
        question: String,
        origin: AnswerOrigin,
    },
    Turn {
        revision: u64,
        by: String,
        at: u64,
        turn: Box<AnswerTurn>,
    },
    Share {
        revision: u64,
        by: String,
        at: u64,
        share: Box<AnswerShare>,
    },
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AnswerGetOptions {
    pub history: bool,
    pub thread: bool,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct AnswerDetail {
    pub answer: Answer,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revisions: Option<Vec<AnswerRevision>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread: Option<Vec<AnswerThreadEntry>>,
}
/// Complete history, including a deleted Answer's.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct AnswerHistory {
    pub answer: Answer,
    pub deleted: bool,
    pub revisions: Vec<AnswerRevision>,
}

/// A new Answer. Without a title, it is derived from the question.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewAnswer {
    pub question: String,
    pub document: String,
    pub title: Option<String>,
    pub origin: AnswerOrigin,
    pub references: Option<Vec<MemoryReference>>,
}
/// A change of the document: all of it, or the quoted passage of the current revision.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AnswerEdit {
    Document(String),
    Replacement { quote: AnswerQuote, text: String },
}
/// A direct edit (the save tool's update): a new revision annotated as an `Edit` turn.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EditAnswer {
    pub expected_revision: NonZeroU64,
    pub edit: Option<AnswerEdit>,
    /// Why; the turn's instruction.
    pub note: Option<String>,
    pub references: Option<Vec<MemoryReference>>,
    /// Retrying with the same id returns the revision it already produced.
    pub turn_id: Option<String>,
    pub binding: Option<String>,
    pub model: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AnswerPage {
    pub offset: usize,
    pub limit: NonZeroUsize,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct AnswerList {
    pub answers: Vec<AnswerSummary>,
    pub total: usize,
    pub next_offset: Option<usize>,
}

/// One search hit: lexical score, semantic distance or both (hybrid, scored by RRF).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AnswerHit {
    pub answer: Answer,
    pub score: f64,
    pub lexical_score: Option<f32>,
    pub distance: Option<f32>,
    /// The revision that matched; earlier than the current one for archived matches.
    pub matched_revision: u64,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AnswerSearch {
    pub total: usize,
    pub hits: Vec<AnswerHit>,
    /// Set when the semantic part could not run (no vectors yet, or another model's).
    pub semantic_unavailable: Option<MemoryEmbeddingUnavailable>,
}

/// Whether the caller's USER Answer is still private or was shared into a project.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AnswerShareState {
    Private,
    Shared {
        project_id: ProjectId,
        project_version: String,
        shared_at: u64,
    },
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AnswerShareFilter {
    #[default]
    All,
    Private,
    Shared,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct UserAnswerShare {
    pub answer: AnswerSummary,
    #[serde(flatten)]
    pub state: AnswerShareState,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ProjectAnswerShare {
    pub answer: AnswerSummary,
    pub shared_by: String,
    pub shared_at: u64,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct AnswerShares {
    pub mine: Vec<UserAnswerShare>,
    pub mine_total: usize,
    pub project: Vec<ProjectAnswerShare>,
    pub project_total: usize,
}

#[derive(Debug)]
pub enum AnswerStoreError {
    NotFound,
    RevisionConflict {
        expected: u64,
        actual: u64,
    },
    /// The quoted passage no longer matches the document (`answer_changed`).
    QuoteMismatch,
    /// Only the user who shared an Answer may unshare it.
    NotSharer,
    /// The id already names an unrelated Answer in the destination scope.
    Conflict,
    Invalid(&'static str),
    Limit(&'static str),
    Store(MemoryStoreError),
}
impl fmt::Display for AnswerStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str("Answer not found"),
            Self::RevisionConflict { expected, actual } => write!(
                f,
                "Answer changed: expected revision {expected}, current revision {actual}"
            ),
            Self::QuoteMismatch => f.write_str("the quoted passage no longer matches the Answer"),
            Self::NotSharer => f.write_str("only the user who shared this Answer may unshare it"),
            Self::Conflict => f.write_str("another Answer with this id exists in the destination"),
            Self::Invalid(reason) => write!(f, "invalid Answer input: {reason}"),
            Self::Limit(reason) => write!(f, "Answer limit exceeded: {reason}"),
            Self::Store(error) => error.fmt(f),
        }
    }
}
impl Error for AnswerStoreError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Store(error) => Some(error),
            _ => None,
        }
    }
}
impl From<MemoryStoreError> for AnswerStoreError {
    fn from(error: MemoryStoreError) -> Self {
        match error {
            MemoryStoreError::NotFound => Self::NotFound,
            MemoryStoreError::RevisionConflict { expected, actual } => {
                Self::RevisionConflict { expected, actual }
            }
            MemoryStoreError::IdempotencyConflict => Self::Conflict,
            MemoryStoreError::Limit(reason) => Self::Limit(reason),
            error => Self::Store(error),
        }
    }
}
impl From<graphit_auth::AuthError> for AnswerStoreError {
    fn from(error: graphit_auth::AuthError) -> Self {
        Self::Store(MemoryStoreError::Auth(error))
    }
}
