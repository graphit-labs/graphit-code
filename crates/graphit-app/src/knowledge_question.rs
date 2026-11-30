//! One authorized PROJECT corpus turned into the prompt an agent answers.
use graphit_auth::{AuthError, Permission, Principal, authorize};
use graphit_core::file_io::SnapshotContext;
use graphit_data::knowledge_index::{
    KnowledgeDocument, KnowledgeGeneration, KnowledgeHead, KnowledgeIndexError,
    KnowledgeIndexReadLimits,
};
use graphit_data::knowledge_search::{
    KnowledgeSearchError, KnowledgeSearchRead, KnowledgeSelectedDocuments,
    KnowledgeSelectedDocumentsState, capture_native_knowledge_search,
};
use serde::Serialize;
use std::{collections::TryReserveError, error::Error, fmt, io, num::NonZeroUsize, sync::Arc};

#[derive(Clone, Copy)]
pub struct KnowledgeQuestionLimits {
    pub read: KnowledgeIndexReadLimits,
    pub max_query_bytes: NonZeroUsize,
    pub max_selected_pages: NonZeroUsize,
    pub max_prompt_bytes: NonZeroUsize,
}

/// A question with nothing to answer from.
pub enum KnowledgeQuestionResult {
    NoCorpus,
    PublishedEmpty { generation: KnowledgeGeneration },
    EmptySelection { generation: KnowledgeGeneration },
}

pub enum KnowledgeQuestionError {
    Request(io::Error),
    Auth(AuthError),
    Data(Box<KnowledgeIndexError>),
    Search(Box<KnowledgeSearchError>),
    Encoding(serde_json::Error),
    Instruction(Box<graphit_runtime::instructions::InstructionError>),
    Allocation(TryReserveError),
    Limit(&'static str),
    InvalidSelection,
    InvalidQuestion,
}
impl KnowledgeQuestionError {
    fn kind(&self) -> &'static str {
        match self {
            Self::Request(_) => "request",
            Self::Auth(_) => "authorization",
            Self::Data(_) => "corpus",
            Self::Search(_) => "selected pages",
            Self::Encoding(_) => "prompt encoding",
            Self::Instruction(_) => "instruction rendering",
            Self::Allocation(_) => "allocation",
            Self::Limit(_) => "limit",
            Self::InvalidSelection => "page selection",
            Self::InvalidQuestion => "question",
        }
    }
}
impl fmt::Debug for KnowledgeQuestionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.kind())
    }
}
impl fmt::Display for KnowledgeQuestionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "knowledge question: {}", self.kind())
    }
}
impl Error for KnowledgeQuestionError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Request(e) => Some(e),
            Self::Auth(e) => Some(e),
            Self::Data(e) => Some(e.as_ref()),
            Self::Search(e) => Some(e.as_ref()),
            Self::Encoding(e) => Some(e),
            Self::Instruction(e) => Some(e.as_ref()),
            Self::Allocation(e) => Some(e),
            _ => None,
        }
    }
}

/// The bounds of one question: pages read, query and selection sizes, and the prompt.
pub(crate) fn question_limits() -> KnowledgeQuestionLimits {
    let positive = |value| NonZeroUsize::new(value).expect("positive limit");
    KnowledgeQuestionLimits {
        read: KnowledgeIndexReadLimits {
            content: graphit_data::knowledge_index::KnowledgeIndexContentLimits {
                max_identifier_bytes: positive(4096),
            },
            batch_rows: std::num::NonZeroU32::new(128).expect("positive batch"),
        },
        max_query_bytes: positive(64 * 1024),
        max_selected_pages: positive(4096),
        max_prompt_bytes: positive(1024 * 1024),
    }
}

pub(crate) fn check_read(
    original: &Arc<SnapshotContext>,
    read: &Principal,
) -> Result<(), KnowledgeQuestionError> {
    original.check().map_err(KnowledgeQuestionError::Request)?;
    authorize(
        read,
        Permission::Read(graphit_core::module_settings::Module::Knowledge),
    )
    .map_err(KnowledgeQuestionError::Auth)
}

#[derive(Serialize)]
struct Prompt<'a> {
    instruction: &'a str,
    question: &'a str,
    pages: Vec<PromptPage<'a>>,
}
#[derive(Serialize)]
struct PromptPage<'a> {
    slug: &'a str,
    title: &'a str,
    body: &'a str,
}

struct PromptWriter<'a> {
    original: &'a SnapshotContext,
    bytes: Vec<u8>,
    limit: usize,
    first: Option<KnowledgeQuestionError>,
}
impl PromptWriter<'_> {
    fn terminal(&mut self, error: KnowledgeQuestionError) -> io::Error {
        if self.first.is_none() {
            self.first = Some(error);
        }
        // Serde transports the terminal signal; the original typed cause stays here.
        io::ErrorKind::InvalidData.into()
    }
    fn check(&mut self) -> io::Result<()> {
        if self.first.is_some() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if let Err(e) = self.original.check() {
            return Err(self.terminal(KnowledgeQuestionError::Request(e)));
        }
        Ok(())
    }
}
impl io::Write for PromptWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.check()?;
        let Some(end) = self.bytes.len().checked_add(bytes.len()) else {
            return Err(self.terminal(KnowledgeQuestionError::Limit("prompt bytes")));
        };
        if end > self.limit {
            return Err(self.terminal(KnowledgeQuestionError::Limit("prompt bytes")));
        }
        if let Err(e) = self.bytes.try_reserve(bytes.len()) {
            return Err(self.terminal(KnowledgeQuestionError::Allocation(e)));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        // All-or-error writes, including empty input. Never retry persistent cancellation.
        self.write(bytes).map(|_| ())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.check()
    }
}
fn question_instruction_limits() -> graphit_runtime::instructions::InstructionLimits {
    use graphit_runtime::instructions::InstructionLimits;
    InstructionLimits {
        max_templates: NonZeroUsize::new(16).unwrap(),
        max_template_bytes: NonZeroUsize::new(256 * 1024).unwrap(),
        max_values: NonZeroUsize::new(1).unwrap(),
        max_variable_bytes: NonZeroUsize::new(256).unwrap(),
        max_output_bytes: NonZeroUsize::new(65_536).unwrap(),
        fuel: std::num::NonZeroU64::new(10_000).unwrap(),
        recursion: NonZeroUsize::new(32).unwrap(),
    }
}

pub(crate) fn capture_question_instruction(
    issuer: &graphit_auth::RoleIssuer,
    paths: &graphit_core::project_paths::ProjectPaths,
    original: &graphit_hub::policy::RequestContext<'_>,
) -> io::Result<String> {
    use graphit_runtime::{
        instructions::{InstructionValue, InstructionVariable},
        policy_instructions::{FeatureJob, FeatureTransport, feature_prompt},
    };
    // The Ask job text, shared with the `ask-docs` MCP prompt.
    let set = feature_prompt(FeatureTransport::Cli);
    crate::instruction_overrides::InstructionSources::capture_project(issuer, paths, original)?
        .render(
            set.entry(),
            set.candidates(),
            &[InstructionVariable {
                name: "job",
                value: InstructionValue::Text(FeatureJob::AskDocs.name()),
            }],
            question_instruction_limits(),
            original,
        )
        .map(|value| value.into_body())
        .map_err(io::Error::other)
}

fn encode_prompt(
    original: &SnapshotContext,
    query: &str,
    documents: &[KnowledgeDocument],
    limit: usize,
    instruction: &str,
) -> Result<String, KnowledgeQuestionError> {
    original.check().map_err(KnowledgeQuestionError::Request)?;
    let mut pages = Vec::new();
    pages
        .try_reserve_exact(documents.len())
        .map_err(KnowledgeQuestionError::Allocation)?;
    for document in documents {
        original.check().map_err(KnowledgeQuestionError::Request)?;
        pages.push(PromptPage {
            slug: &document.slug,
            title: &document.title,
            body: &document.body,
        });
    }
    let prompt = Prompt {
        instruction,
        question: query,
        pages,
    };
    let mut writer = PromptWriter {
        original,
        bytes: Vec::new(),
        limit,
        first: None,
    };
    if let Err(e) = serde_json::to_writer(&mut writer, &prompt) {
        return Err(writer
            .first
            .take()
            .unwrap_or(KnowledgeQuestionError::Encoding(e)));
    }
    original.check().map_err(KnowledgeQuestionError::Request)?;
    // Only serde_json writes this private buffer, so successful encoding is UTF-8.
    Ok(String::from_utf8(writer.bytes).expect("successful JSON encoding is UTF-8"))
}

/// Authorized data and prompt prepared once, before a caller can launch a child.
enum Preparation {
    NoCorpus,
    PublishedEmpty { generation: KnowledgeGeneration },
    EmptySelection { generation: KnowledgeGeneration },
    Ready(Box<PreparedKnowledgeExecution>),
}
struct PreparedKnowledgeExecution {
    documents: Vec<KnowledgeDocument>,
    prompt: String,
}
pub(crate) struct PreparedDocumentaryQuestion<'n, 'r> {
    original: &'n Arc<SnapshotContext>,
    read: &'r Principal,
    preparation: Preparation,
}
/// Moving these observed fields drops bodies and summaries before native execution.
fn provided_heads(documents: Vec<KnowledgeDocument>) -> Vec<KnowledgeHead> {
    documents
        .into_iter()
        .map(|document| KnowledgeHead {
            slug: document.slug,
            title: document.title,
            updated_at: document.updated_at,
            source_path: None,
        })
        .collect()
}
pub(crate) enum DocumentaryQuestionContent {
    Empty(KnowledgeQuestionResult),
    Ready {
        documents: Vec<KnowledgeHead>,
        prompt: String,
    },
}
impl PreparedDocumentaryQuestion<'_, '_> {
    pub(crate) fn documents(&self) -> Option<&[KnowledgeDocument]> {
        match &self.preparation {
            Preparation::Ready(ready) => Some(&ready.documents),
            _ => None,
        }
    }
    /// Recheck the same authorized read immediately before the caller runs the selected CLI.
    pub(crate) fn into_execution(
        self,
    ) -> Result<DocumentaryQuestionContent, KnowledgeQuestionError> {
        check_read(self.original, self.read)?;
        Ok(match self.preparation {
            Preparation::NoCorpus => {
                DocumentaryQuestionContent::Empty(KnowledgeQuestionResult::NoCorpus)
            }
            Preparation::PublishedEmpty { generation } => {
                DocumentaryQuestionContent::Empty(KnowledgeQuestionResult::PublishedEmpty {
                    generation,
                })
            }
            Preparation::EmptySelection { generation } => {
                DocumentaryQuestionContent::Empty(KnowledgeQuestionResult::EmptySelection {
                    generation,
                })
            }
            Preparation::Ready(ready) => {
                let PreparedKnowledgeExecution { documents, prompt } = *ready;
                DocumentaryQuestionContent::Ready {
                    documents: provided_heads(documents),
                    prompt,
                }
            }
        })
    }
}
pub(crate) async fn prepare_documentary_question<'n, 'r>(
    original: &'n Arc<SnapshotContext>,
    read: &'r Principal,
    query: &str,
    selected_slugs: &[&str],
    limits: KnowledgeQuestionLimits,
    instruction: &str,
) -> Result<PreparedDocumentaryQuestion<'n, 'r>, KnowledgeQuestionError> {
    check_read(original, read)?;
    original
        .required_deadline()
        .map_err(KnowledgeQuestionError::Request)?;
    let preparation =
        prepare_corpus(original, read, query, selected_slugs, limits, instruction).await?;
    Ok(PreparedDocumentaryQuestion {
        original,
        read,
        preparation,
    })
}
async fn prepare_corpus(
    original: &Arc<SnapshotContext>,
    read: &Principal,
    query: &str,
    selected_slugs: &[&str],
    limits: KnowledgeQuestionLimits,
    instruction: &str,
) -> Result<Preparation, KnowledgeQuestionError> {
    check_read(original, read)?;
    if query.trim().is_empty() {
        return Err(KnowledgeQuestionError::InvalidQuestion);
    }
    if query.len() > limits.max_query_bytes.get() {
        return Err(KnowledgeQuestionError::Limit("query bytes"));
    }
    if selected_slugs.len() > limits.max_selected_pages.get() {
        return Err(KnowledgeQuestionError::Limit("selected pages"));
    }
    let mut selection = Vec::new();
    selection
        .try_reserve_exact(selected_slugs.len())
        .map_err(KnowledgeQuestionError::Allocation)?;
    selection.extend_from_slice(selected_slugs);
    selection.sort_unstable();
    if selection.iter().any(|s| s.is_empty()) || selection.windows(2).any(|s| s[0] == s[1]) {
        return Err(KnowledgeQuestionError::InvalidSelection);
    }
    let capture = match capture_native_knowledge_search(original, read, limits.read)
        .await
        .map_err(selection_error)?
    {
        KnowledgeSearchRead::NoCorpus => return Ok(Preparation::NoCorpus),
        KnowledgeSearchRead::Published(capture) => capture,
    };
    let selected = capture
        .read_selected_documents(original, read, &selection)
        .await
        .map_err(selection_error)?;
    selected_preparation(original, read, query, selected, limits, instruction)
}
fn selection_error(error: KnowledgeSearchError) -> KnowledgeQuestionError {
    match error {
        KnowledgeSearchError::InvalidQuery(_) => KnowledgeQuestionError::InvalidSelection,
        KnowledgeSearchError::Data(error) => KnowledgeQuestionError::Data(Box::new(error)),
        error => KnowledgeQuestionError::Search(Box::new(error)),
    }
}
fn selected_preparation(
    original: &Arc<SnapshotContext>,
    read: &Principal,
    query: &str,
    selected: KnowledgeSelectedDocuments,
    limits: KnowledgeQuestionLimits,
    instruction: &str,
) -> Result<Preparation, KnowledgeQuestionError> {
    check_read(original, read)?;
    if query.trim().is_empty() {
        return Err(KnowledgeQuestionError::InvalidQuestion);
    }
    if query.len() > limits.max_query_bytes.get() {
        return Err(KnowledgeQuestionError::Limit("query bytes"));
    }
    let KnowledgeSelectedDocuments {
        generation,
        state,
        documents,
    } = selected;
    if documents.len() > limits.max_selected_pages.get() {
        return Err(KnowledgeQuestionError::Limit("selected pages"));
    }
    match state {
        KnowledgeSelectedDocumentsState::PublishedEmpty => {
            return Ok(Preparation::PublishedEmpty { generation });
        }
        KnowledgeSelectedDocumentsState::EmptySelection => {
            return Ok(Preparation::EmptySelection { generation });
        }
        KnowledgeSelectedDocumentsState::Selected => (),
    }
    let prompt = encode_prompt(
        original,
        query,
        &documents,
        limits.max_prompt_bytes.get(),
        instruction,
    )?;
    check_read(original, read)?;
    Ok(Preparation::Ready(Box::new(PreparedKnowledgeExecution {
        documents,
        prompt,
    })))
}
/// Consume only documents selected by the authorized search capture, without reopening latest.
pub(crate) fn prepare_selected_documentary_question<'n, 'r>(
    original: &'n Arc<SnapshotContext>,
    read: &'r Principal,
    query: &str,
    selected: KnowledgeSelectedDocuments,
    limits: KnowledgeQuestionLimits,
    instruction: &str,
) -> Result<PreparedDocumentaryQuestion<'n, 'r>, KnowledgeQuestionError> {
    Ok(PreparedDocumentaryQuestion {
        original,
        read,
        preparation: selected_preparation(original, read, query, selected, limits, instruction)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use graphit_core::file_lock::Cancellation;
    use std::{
        io::Write,
        time::{Duration, Instant},
    };
    fn original() -> SnapshotContext {
        SnapshotContext::new(
            Instant::now() + Duration::from_secs(10),
            Cancellation::default(),
        )
    }
    #[test]
    fn serde_cancel_and_empty_write_preserve_original_cause_without_retry() {
        let original = original();
        original.cancellation().cancel();
        let mut writer = PromptWriter {
            original: &original,
            bytes: Vec::new(),
            limit: 100,
            first: None,
        };
        assert!(serde_json::to_writer(&mut writer, &"literal").is_err());
        assert!(
            matches!(writer.first, Some(KnowledgeQuestionError::Request(ref e)) if e.kind() == io::ErrorKind::Interrupted)
        );
        assert!(writer.bytes.is_empty());
        assert!(writer.write_all(&[]).is_err());
        assert!(writer.flush().is_err());
    }
    #[test]
    fn serde_escaped_bytes_use_exact_limit_and_first_failure_is_sticky() {
        let original = original();
        let text = "a\n\"β";
        let expected = b"\"a\\n\\\"\xce\xb2\"";
        let mut writer = PromptWriter {
            original: &original,
            bytes: Vec::new(),
            limit: expected.len(),
            first: None,
        };
        serde_json::to_writer(&mut writer, &text).unwrap();
        assert_eq!(writer.bytes, expected);
        let mut writer = PromptWriter {
            original: &original,
            bytes: Vec::new(),
            limit: expected.len() - 1,
            first: None,
        };
        assert!(serde_json::to_writer(&mut writer, &text).is_err());
        original.cancellation().cancel();
        assert!(writer.flush().is_err());
        assert!(matches!(
            writer.first,
            Some(KnowledgeQuestionError::Limit("prompt bytes"))
        ));
    }
}
