//! Lexical, semantic and hybrid Answer search over the shared Memory search machinery.
use super::{ops::Side, types::*};
use crate::{
    corpus::Corpus,
    memory_store::{
        MemoryEmbeddingIdentity, MemoryHybridHit, MemoryHybridQuery, MemoryHybridSearchOptions,
        MemoryHybridSearchRead, MemoryLexicalHit, MemoryLexicalQuery, MemoryLexicalSearchRead,
        MemoryListFilter, MemorySemanticHit, MemorySemanticSearchOptions, MemorySemanticSearchRead,
        MemoryStoreReadLimits, NativeMemoryStore,
    },
    user_memory_store::{
        NativeUserMemoryStore, UserMemoryHybridSearchRead, UserMemoryLexicalSearchRead,
        UserMemorySemanticSearchRead,
    },
};
use graphit_auth::Principal;
use graphit_core::file_io::SnapshotContext;
use std::{num::NonZeroUsize, sync::Arc};

const CORPUS: Corpus = Corpus::Answer;

fn identity_for_answers(identity: &MemoryEmbeddingIdentity) -> Result<(), AnswerStoreError> {
    if identity.corpus() == CORPUS {
        Ok(())
    } else {
        Err(AnswerStoreError::Invalid(
            "embedding recipe is not the Answer recipe",
        ))
    }
}
fn empty() -> AnswerSearch {
    AnswerSearch {
        total: 0,
        hits: Vec::new(),
        semantic_unavailable: None,
    }
}

impl Side {
    pub async fn search_lexical(
        self,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        text: &str,
        top_k: NonZeroUsize,
        limits: MemoryStoreReadLimits,
    ) -> Result<AnswerSearch, AnswerStoreError> {
        let query = MemoryLexicalQuery {
            text: text.to_owned(),
            filter: MemoryListFilter::default(),
            include_deleted_history: false,
            top_k,
        };
        let (total, hits) = match self {
            Self::Project => {
                match NativeMemoryStore::search_lexical_in(
                    CORPUS, original, admission, query, limits,
                )
                .await?
                {
                    MemoryLexicalSearchRead::Published {
                        total_hits, hits, ..
                    } => (total_hits, hits),
                    _ => return Ok(empty()),
                }
            }
            Self::User => {
                match NativeUserMemoryStore::search_lexical_in(
                    CORPUS, original, admission, query, limits,
                )
                .await?
                {
                    UserMemoryLexicalSearchRead::Published {
                        total_hits, hits, ..
                    } => (total_hits, hits),
                    _ => return Ok(empty()),
                }
            }
        };
        Ok(AnswerSearch {
            total,
            hits: hits
                .into_iter()
                .map(|hit| self.lexical_hit(admission, hit))
                .collect::<Result<_, _>>()?,
            semantic_unavailable: None,
        })
    }
    fn lexical_hit(
        self,
        admission: &Principal,
        hit: MemoryLexicalHit,
    ) -> Result<AnswerHit, AnswerStoreError> {
        Ok(AnswerHit {
            score: f64::from(hit.score),
            lexical_score: Some(hit.score),
            distance: None,
            matched_revision: hit.matched.revision,
            answer: self.answer(admission, hit.current)?,
        })
    }
    pub async fn search_semantic(
        self,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        identity: MemoryEmbeddingIdentity,
        vector: &[f32],
        top_k: NonZeroUsize,
        limits: MemoryStoreReadLimits,
    ) -> Result<AnswerSearch, AnswerStoreError> {
        identity_for_answers(&identity)?;
        let options = MemorySemanticSearchOptions {
            filter: MemoryListFilter::default(),
            include_deleted_history: false,
            top_k,
        };
        let (total, hits, unavailable) = match self {
            Self::Project => match NativeMemoryStore::search_semantic_in(
                CORPUS, original, admission, identity, vector, options, limits,
            )
            .await?
            {
                MemorySemanticSearchRead::Published {
                    total_hits, hits, ..
                } => (total_hits, hits, None),
                MemorySemanticSearchRead::Unavailable { reason, .. } => (0, vec![], Some(reason)),
                _ => return Ok(empty()),
            },
            Self::User => match NativeUserMemoryStore::search_semantic_in(
                CORPUS, original, admission, identity, vector, options, limits,
            )
            .await?
            {
                UserMemorySemanticSearchRead::Published {
                    total_hits, hits, ..
                } => (total_hits, hits, None),
                UserMemorySemanticSearchRead::Unavailable { reason, .. } => {
                    (0, vec![], Some(reason))
                }
                _ => return Ok(empty()),
            },
        };
        Ok(AnswerSearch {
            total,
            hits: hits
                .into_iter()
                .map(|hit| self.semantic_hit(admission, hit))
                .collect::<Result<_, _>>()?,
            semantic_unavailable: unavailable,
        })
    }
    fn semantic_hit(
        self,
        admission: &Principal,
        hit: MemorySemanticHit,
    ) -> Result<AnswerHit, AnswerStoreError> {
        Ok(AnswerHit {
            score: 1.0 - f64::from(hit.distance),
            lexical_score: None,
            distance: Some(hit.distance),
            matched_revision: hit.matched_revision.get(),
            answer: self.answer(admission, hit.current)?,
        })
    }
    /// Lexical and semantic ranks fused by RRF (k = 60). Without usable vectors the lexical
    /// ranks still answer and `semantic_unavailable` says why.
    pub async fn search_hybrid(
        self,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        identity: MemoryEmbeddingIdentity,
        text: &str,
        vector: &[f32],
        top_k: NonZeroUsize,
        limits: MemoryStoreReadLimits,
    ) -> Result<AnswerSearch, AnswerStoreError> {
        identity_for_answers(&identity)?;
        let query = MemoryHybridQuery::new_in(
            CORPUS,
            text,
            MemoryHybridSearchOptions {
                filter: MemoryListFilter::default(),
                include_deleted_history: false,
                top_k,
            },
            limits,
        )?;
        let read = match self {
            Self::Project => match NativeMemoryStore::search_hybrid_in(
                CORPUS, original, admission, identity, query, vector, limits,
            )
            .await?
            {
                MemoryHybridSearchRead::Published {
                    total_hits, hits, ..
                } => Ok((total_hits, hits)),
                MemoryHybridSearchRead::Unavailable { reason, .. } => Err(Some(reason)),
                _ => Err(None),
            },
            Self::User => match NativeUserMemoryStore::search_hybrid_in(
                CORPUS, original, admission, identity, query, vector, limits,
            )
            .await?
            {
                UserMemoryHybridSearchRead::Published {
                    total_hits, hits, ..
                } => Ok((total_hits, hits)),
                UserMemoryHybridSearchRead::Unavailable { reason, .. } => Err(Some(reason)),
                _ => Err(None),
            },
        };
        match read {
            Ok((total, hits)) => Ok(AnswerSearch {
                total,
                hits: hits
                    .into_iter()
                    .map(|hit| self.hybrid_hit(admission, hit))
                    .collect::<Result<_, _>>()?,
                semantic_unavailable: None,
            }),
            Err(None) => Ok(empty()),
            Err(Some(reason)) => {
                let mut lexical = self
                    .search_lexical(original, admission, text, top_k, limits)
                    .await?;
                lexical.semantic_unavailable = Some(reason);
                Ok(lexical)
            }
        }
    }
    fn hybrid_hit(
        self,
        admission: &Principal,
        hit: MemoryHybridHit,
    ) -> Result<AnswerHit, AnswerStoreError> {
        let matched = hit
            .lexical
            .map(|l| l.matched_revision)
            .or(hit.semantic.map(|s| s.matched_revision))
            .map_or(hit.current.revision, |r| r.get());
        Ok(AnswerHit {
            score: hit.score,
            lexical_score: hit.lexical.map(|l| l.score),
            distance: hit.semantic.map(|s| s.distance),
            matched_revision: matched,
            answer: self.answer(admission, hit.current)?,
        })
    }
}
