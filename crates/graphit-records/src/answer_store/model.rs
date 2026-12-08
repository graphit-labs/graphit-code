//! Answer-specific record parts carried by the shared Memory row layout.
use crate::memory_attributes::{MemoryAttributes, MemoryClass};
use graphit_core::project_identity::ProjectId;
use serde::{Deserialize, Serialize};

/// Every stored Answer carries these attributes; they are never exposed as Answer data.
pub const ANSWER_ATTRIBUTES: MemoryAttributes = MemoryAttributes {
    classification: MemoryClass::Fact,
    mandatory: false,
    important: false,
};

/// How an Answer was first written.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AnswerOrigin {
    /// A completed Live search turn.
    Live {
        live_session_id: String,
        turn_id: String,
        project_id: ProjectId,
        project_version: String,
        binding: String,
        model: Option<String>,
        contexts: Vec<String>,
    },
    /// An agent saved it through the Answer tools.
    Agent {
        binding: String,
        session_id: Option<String>,
    },
    /// Written from the command line.
    Cli,
    /// Written by a person in the Graphit UI.
    Ui,
}

/// The USER Answer a PROJECT copy came from.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedFrom {
    pub user_answer_id: String,
    pub user_revision: u64,
    pub shared_by: String,
    pub shared_at: u64,
}

/// The Answer part of a record head (`Memory.extension`). The thread is not stored here: it is
/// rebuilt from the revision annotations.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerHead {
    pub question: String,
    pub origin: AnswerOrigin,
    pub shared_from: Option<SharedFrom>,
    pub turn_count: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnswerIntent {
    Correct,
    Clarify,
    Expand,
    Ask,
    /// A direct edit through the Answer save tool or the CLI.
    Edit,
}

/// A selected passage of the document; `start..end` are byte offsets into the revision the turn
/// was asked on.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerQuote {
    pub text: String,
    pub start: u64,
    pub end: u64,
}

/// One refinement of an Answer: the annotation of the revision it produced.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerTurn {
    pub turn_id: String,
    pub intent: AnswerIntent,
    pub instruction: String,
    pub quote: Option<AnswerQuote>,
    pub reply: String,
    pub binding: Option<String>,
    pub model: Option<String>,
    pub from_revision: u64,
    pub to_revision: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnswerShareAction {
    /// A USER Answer was copied into the project.
    Shared,
    /// A shared Answer was copied back into its sharer's USER scope.
    Unshared,
}

/// The annotation of the revision that records a share or an unshare.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerShare {
    pub action: AnswerShareAction,
    pub by: String,
    pub at: u64,
    /// The project the Answer was shared into or unshared from.
    pub project_id: ProjectId,
    pub project_version: String,
    /// The revision of the copied record in the scope it came from.
    pub source_revision: u64,
}
