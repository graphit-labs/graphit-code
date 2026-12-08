//! Answers: persisted, refinable markdown documents (Live search turns, agent saves) stored
//! in their own corpus.
//!
//! An Answer reuses the Memory row machinery through [`crate::corpus::Corpus::Answer`]: the
//! Answer-specific head lives in the record's extension and every refinement, edit, share or
//! unshare is the annotation of its revision. [`NativeUserAnswerStore`] serves the caller's
//! private USER Answers; [`NativeAnswerStore`] the shared PROJECT Answers of the selected
//! project version (one Lance branch per version, like Memory). Neither exposes Memory
//! attributes or tags.
mod convert;
pub mod model;
mod ops;
mod search;
mod share;
mod types;

pub use convert::{splice, title_from_question, verify_quote};
pub use types::*;

use crate::{
    corpus::Corpus,
    memory_store::{
        MemoryEmbeddingCorpusRead, MemoryEmbeddingIdentity, MemoryLexicalIndexOperation,
        MemoryLexicalIndexOutcome, MemoryReferencesQuery, MemoryReferencesRead, MemoryStoreError,
        MemoryStoreReadLimits, MemoryStoreWriteLimits, NativeMemoryStore,
    },
    user_memory_store::{
        NativeUserMemoryStore, UserMemoryEmbeddingCorpusRead, UserMemoryLexicalIndexOutcome,
        UserMemoryReferencesQuery, UserMemoryReferencesRead,
    },
};
use graphit_auth::Principal;
use graphit_core::file_io::SnapshotContext;
use model::AnswerTurn;
use ops::Side;
use std::{
    num::{NonZeroU64, NonZeroUsize},
    sync::Arc,
};

/// Shared Answers of the principal's selected project version. Reads need `Read(Answer)`,
/// writes `MutateModule(Answer)`.
pub struct NativeAnswerStore;
/// The principal's private USER Answers. Reads need `ReadUser` and `Read(Answer)`, writes
/// `MutateUser` and `MutateModule(Answer)`.
pub struct NativeUserAnswerStore;

macro_rules! facade {
    ($store:ident, $side:expr, $references_query:ty, $references_read:ty, $embeddings:ty, $lexical:ty, $memory:ident) => {
        impl $store {
            /// Save a Live search turn (or any keyed write) once: a repeated `key` with the same
            /// input returns the Answer it created.
            pub async fn capture(
                original: &Arc<SnapshotContext>,
                admission: &Principal,
                key: String,
                input: NewAnswer,
                limits: MemoryStoreWriteLimits,
            ) -> Result<Answer, AnswerStoreError> {
                if key.trim().is_empty() {
                    return Err(AnswerStoreError::Invalid("blank Answer capture key"));
                }
                $side
                    .create(original, admission, Some(key), input, limits)
                    .await
            }
            /// A new Answer with a fresh id.
            pub async fn create(
                original: &Arc<SnapshotContext>,
                admission: &Principal,
                input: NewAnswer,
                limits: MemoryStoreWriteLimits,
            ) -> Result<Answer, AnswerStoreError> {
                $side.create(original, admission, None, input, limits).await
            }
            /// A direct edit of the current revision: the whole document or the quoted passage
            /// (verified against that revision), recorded as an `Edit` turn.
            pub async fn edit(
                original: &Arc<SnapshotContext>,
                admission: &Principal,
                id: AnswerId,
                input: EditAnswer,
                limits: MemoryStoreWriteLimits,
            ) -> Result<Answer, AnswerStoreError> {
                $side.edit(original, admission, id, input, limits).await
            }
            /// Commit one refinement: `turn` (its `from_revision` is `expected_revision`) and
            /// the document it produced. Retrying the same turn returns its revision.
            pub async fn refine(
                original: &Arc<SnapshotContext>,
                admission: &Principal,
                id: AnswerId,
                expected_revision: NonZeroU64,
                turn: AnswerTurn,
                document: String,
                limits: MemoryStoreWriteLimits,
            ) -> Result<Answer, AnswerStoreError> {
                $side
                    .turn(
                        original,
                        admission,
                        id,
                        expected_revision,
                        turn,
                        Some(document),
                        None,
                        limits,
                    )
                    .await
            }
            /// Tombstone the Answer at `expected_revision`; its history stays readable.
            pub async fn delete(
                original: &Arc<SnapshotContext>,
                admission: &Principal,
                id: AnswerId,
                expected_revision: NonZeroU64,
                limits: MemoryStoreWriteLimits,
            ) -> Result<Answer, AnswerStoreError> {
                $side
                    .delete(original, admission, id, expected_revision, limits)
                    .await
            }
            /// A live Answer, with its revisions and rebuilt thread when asked.
            pub async fn get(
                original: &Arc<SnapshotContext>,
                admission: &Principal,
                id: AnswerId,
                options: AnswerGetOptions,
                limits: MemoryStoreReadLimits,
            ) -> Result<Option<AnswerDetail>, AnswerStoreError> {
                $side.get(original, admission, id, options, limits).await
            }
            /// Every revision, including a deleted Answer's.
            pub async fn history(
                original: &Arc<SnapshotContext>,
                admission: &Principal,
                id: AnswerId,
                limits: MemoryStoreReadLimits,
            ) -> Result<Option<AnswerHistory>, AnswerStoreError> {
                $side.history(original, admission, id, limits).await
            }
            /// Live Answers, most recently updated first.
            pub async fn list(
                original: &Arc<SnapshotContext>,
                admission: &Principal,
                page: AnswerPage,
                limits: MemoryStoreReadLimits,
            ) -> Result<AnswerList, AnswerStoreError> {
                $side.list(original, admission, page, limits).await
            }
            pub async fn search_lexical(
                original: &Arc<SnapshotContext>,
                admission: &Principal,
                text: &str,
                top_k: NonZeroUsize,
                limits: MemoryStoreReadLimits,
            ) -> Result<AnswerSearch, AnswerStoreError> {
                $side
                    .search_lexical(original, admission, text, top_k, limits)
                    .await
            }
            /// `identity` must use the Answer document recipe.
            pub async fn search_semantic(
                original: &Arc<SnapshotContext>,
                admission: &Principal,
                identity: MemoryEmbeddingIdentity,
                vector: &[f32],
                top_k: NonZeroUsize,
                limits: MemoryStoreReadLimits,
            ) -> Result<AnswerSearch, AnswerStoreError> {
                $side
                    .search_semantic(original, admission, identity, vector, top_k, limits)
                    .await
            }
            /// `identity` must use the Answer document recipe.
            pub async fn search_hybrid(
                original: &Arc<SnapshotContext>,
                admission: &Principal,
                identity: MemoryEmbeddingIdentity,
                text: &str,
                vector: &[f32],
                top_k: NonZeroUsize,
                limits: MemoryStoreReadLimits,
            ) -> Result<AnswerSearch, AnswerStoreError> {
                $side
                    .search_hybrid(original, admission, identity, text, vector, top_k, limits)
                    .await
            }
            // The passthroughs below keep the Memory store's types and errors: they feed the
            // shared reference, embedding and full-text machinery.
            /// Typed references from Answers (`outgoing`) and to a target (`incoming`).
            pub async fn references(
                original: &Arc<SnapshotContext>,
                admission: &Principal,
                query: $references_query,
                limits: MemoryStoreReadLimits,
            ) -> Result<$references_read, MemoryStoreError> {
                $memory::references_in(Corpus::Answer, original, admission, query, limits).await
            }
            /// Capture the Answer documents for embedding; attach the vectors with the Memory
            /// store's `attach_embeddings`, which follows the capture's corpus.
            pub async fn capture_embeddings(
                original: &Arc<SnapshotContext>,
                admission: &Principal,
                identity: MemoryEmbeddingIdentity,
                limits: MemoryStoreReadLimits,
            ) -> Result<$embeddings, MemoryStoreError> {
                $memory::capture_embeddings_in(
                    Corpus::Answer,
                    original,
                    admission,
                    identity,
                    limits,
                )
                .await
            }
            /// Create or refresh the Answer full-text index.
            pub async fn maintain_lexical_index(
                original: &Arc<SnapshotContext>,
                admission: &Principal,
                operation: MemoryLexicalIndexOperation,
                limits: MemoryStoreWriteLimits,
            ) -> Result<$lexical, MemoryStoreError> {
                $memory::maintain_lexical_index_in(
                    Corpus::Answer,
                    original,
                    admission,
                    operation,
                    limits,
                )
                .await
            }
        }
    };
}
facade!(
    NativeAnswerStore,
    Side::Project,
    MemoryReferencesQuery,
    MemoryReferencesRead,
    MemoryEmbeddingCorpusRead,
    MemoryLexicalIndexOutcome,
    NativeMemoryStore
);
facade!(
    NativeUserAnswerStore,
    Side::User,
    UserMemoryReferencesQuery,
    UserMemoryReferencesRead,
    UserMemoryEmbeddingCorpusRead,
    UserMemoryLexicalIndexOutcome,
    NativeUserMemoryStore
);

impl NativeUserAnswerStore {
    /// Share the caller's USER Answer `id` (at `expected_revision`) with the project: copy it
    /// with its whole history and actors into the project's current version, add the share
    /// revision, then tombstone the USER original. `user` and `project` are the same caller
    /// admitted to its USER scope and to the project. Retrying completes an interrupted share
    /// and returns the shared Answer.
    pub async fn share(
        original: &Arc<SnapshotContext>,
        user: &Principal,
        project: &Principal,
        id: AnswerId,
        expected_revision: NonZeroU64,
        limits: MemoryStoreWriteLimits,
    ) -> Result<Answer, AnswerStoreError> {
        share::share(original, user, project, id, expected_revision, limits).await
    }
    /// The caller's USER Answers with their share state (deleted ones only when shared) and,
    /// with a project admission, the project's shared Answers with who shared them and when.
    pub async fn shares(
        original: &Arc<SnapshotContext>,
        user: &Principal,
        project: Option<&Principal>,
        filter: AnswerShareFilter,
        page: AnswerPage,
        limits: MemoryStoreReadLimits,
    ) -> Result<AnswerShares, AnswerStoreError> {
        share::shares(original, user, project, filter, page, limits).await
    }
}
impl NativeAnswerStore {
    /// Move the shared Answer `id` (at `expected_revision`) back into the caller's USER scope:
    /// only the user who shared it may. Copies the whole project history (including others'
    /// revisions), adds the unshare revision, then tombstones it on the current version's
    /// branch. Retrying completes an interrupted unshare and returns the USER Answer.
    pub async fn unshare(
        original: &Arc<SnapshotContext>,
        user: &Principal,
        project: &Principal,
        id: AnswerId,
        expected_revision: NonZeroU64,
        limits: MemoryStoreWriteLimits,
    ) -> Result<Answer, AnswerStoreError> {
        share::unshare(original, user, project, id, expected_revision, limits).await
    }
}
