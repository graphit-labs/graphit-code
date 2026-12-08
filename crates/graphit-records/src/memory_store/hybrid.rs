//! Complete logical Memory rank fusion over a single authenticated native pin.
use super::{
    Memory, MemoryEmbeddingIdentity, MemoryEmbeddingUnavailable, MemoryGeneration, MemoryId,
    MemoryListFilter, MemoryMatchLocation, MemoryStoreError, MemoryStoreReadLimits,
    NativeMemoryStore,
    embeddings::{
        SourceOwner,
        query::{EmbeddingScan, Score},
    },
    history,
    lexical_search::{self, RankedLexicalMatch},
    native, nonblank,
};
use crate::corpus::Corpus;
use graphit_auth::Principal;
use graphit_core::{embedding_coverage::EmbeddingCoverage, file_io::SnapshotContext, rank::rrf};
use graphit_data::lance_branch_store::JsonFtsIndexState;
use serde::Serialize;
use std::{
    num::{NonZeroU64, NonZeroUsize},
    sync::Arc,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MemoryHybridSearchOptions {
    pub filter: MemoryListFilter,
    pub include_deleted_history: bool,
    pub top_k: NonZeroUsize,
}

/// Prepared literal input only; it contains neither authority nor a captured pin.
#[derive(Debug)]
pub struct MemoryHybridQuery {
    corpus: Corpus,
    expanded: String,
    options: MemoryHybridSearchOptions,
}
impl MemoryHybridQuery {
    pub fn new(
        text: &str,
        options: MemoryHybridSearchOptions,
        limits: MemoryStoreReadLimits,
    ) -> Result<Self, MemoryStoreError> {
        Self::new_in(Corpus::Memory, text, options, limits)
    }
    /// A query over `corpus`, whose lexical paths it expands.
    pub fn new_in(
        corpus: Corpus,
        text: &str,
        options: MemoryHybridSearchOptions,
        limits: MemoryStoreReadLimits,
    ) -> Result<Self, MemoryStoreError> {
        if let Some(tag) = &options.filter.tag {
            nonblank(tag)?;
        }
        Ok(Self {
            corpus,
            expanded: lexical_search::expand(corpus, text, limits.max_query_bytes.get())?,
            options,
        })
    }
    pub fn corpus(&self) -> Corpus {
        self.corpus
    }
    pub(crate) fn into_parts(
        self,
        limits: MemoryStoreReadLimits,
    ) -> Result<(String, MemoryHybridSearchOptions), MemoryStoreError> {
        self.check(limits)?;
        Ok((self.expanded, self.options))
    }
    pub(crate) fn check(&self, limits: MemoryStoreReadLimits) -> Result<(), MemoryStoreError> {
        if self.expanded.len() > limits.max_query_bytes.get() {
            return Err(MemoryStoreError::Limit("lexical expansion bytes"));
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct MemoryHybridLexicalMatch {
    pub matched_revision: NonZeroU64,
    pub location: MemoryMatchLocation,
    pub score: f32,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct MemoryHybridSemanticMatch {
    pub matched_revision: NonZeroU64,
    pub location: MemoryMatchLocation,
    pub distance: f32,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MemoryHybridHit {
    pub current: Memory,
    pub lexical: Option<MemoryHybridLexicalMatch>,
    pub semantic: Option<MemoryHybridSemanticMatch>,
    pub score: f64,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum MemoryHybridSearchRead {
    NoCorpus,
    PublishedEmpty {
        generation: MemoryGeneration,
    },
    Unavailable {
        generation: MemoryGeneration,
        reason: MemoryEmbeddingUnavailable,
    },
    Published {
        generation: MemoryGeneration,
        total_hits: usize,
        hits: Vec<MemoryHybridHit>,
    },
}
pub(crate) struct Fused {
    pub(crate) id: MemoryId,
    pub(crate) lexical: Option<MemoryHybridLexicalMatch>,
    pub(crate) semantic: Option<MemoryHybridSemanticMatch>,
    pub(crate) score: f64,
}
/// The shared reciprocal rank fusion (k = 60) of the lexical and semantic rankings.
pub(crate) fn fuse(
    lexical: Vec<RankedLexicalMatch>,
    semantic: Vec<Score>,
    before: impl Fn() -> Result<(), MemoryStoreError>,
) -> Result<Vec<Fused>, MemoryStoreError> {
    enum Match {
        Lexical(MemoryHybridLexicalMatch),
        Semantic(MemoryHybridSemanticMatch),
    }
    let mut lexical_list = Vec::with_capacity(lexical.len());
    for matched in lexical {
        before()?;
        lexical_list.push((
            matched.id,
            Match::Lexical(MemoryHybridLexicalMatch {
                matched_revision: matched.matched_revision,
                location: matched.location,
                score: matched.score,
            }),
        ));
    }
    let mut semantic_list = Vec::with_capacity(semantic.len());
    for matched in semantic {
        before()?;
        semantic_list.push((
            matched.id,
            Match::Semantic(MemoryHybridSemanticMatch {
                matched_revision: matched.revision,
                location: if matched.current {
                    MemoryMatchLocation::Current
                } else {
                    MemoryMatchLocation::Archived {
                        revision: matched.revision,
                    }
                },
                distance: matched.distance,
            }),
        ));
    }
    let ranked = rrf::fuse([lexical_list, semantic_list])
        .into_iter()
        .map(|mut fused| Fused {
            id: fused.id,
            lexical: match fused.take(0) {
                Some(Match::Lexical(matched)) => Some(matched),
                _ => None,
            },
            semantic: match fused.take(1) {
                Some(Match::Semantic(matched)) => Some(matched),
                _ => None,
            },
            score: fused.score,
        })
        .collect();
    before()?;
    Ok(ranked)
}
impl NativeMemoryStore {
    pub async fn search_hybrid(
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        identity: MemoryEmbeddingIdentity,
        query: MemoryHybridQuery,
        query_vector: &[f32],
        limits: MemoryStoreReadLimits,
    ) -> Result<MemoryHybridSearchRead, MemoryStoreError> {
        Self::search_hybrid_in(
            Corpus::Memory,
            original,
            admission,
            identity,
            query,
            query_vector,
            limits,
        )
        .await
    }
    pub(crate) async fn search_hybrid_in(
        corpus: Corpus,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        identity: MemoryEmbeddingIdentity,
        query: MemoryHybridQuery,
        query_vector: &[f32],
        limits: MemoryStoreReadLimits,
    ) -> Result<MemoryHybridSearchRead, MemoryStoreError> {
        native::check_read(corpus, original, admission)?;
        query.check(limits)?;
        if query_vector.len() != identity.dimensions().get() as usize
            || query_vector.iter().any(|v| !v.is_finite())
        {
            return Err(MemoryStoreError::Invalid("Memory query vector"));
        }
        let super::MemoryEmbeddingCorpusRead::Published(mut corpus) =
            NativeMemoryStore::capture_embeddings_in(corpus, original, admission, identity, limits)
                .await?
        else {
            return Ok(MemoryHybridSearchRead::NoCorpus);
        };
        corpus
            .search_hybrid(original, admission, query, query_vector)
            .await
    }

    /// [`Self::search_hybrid`] with the share of eligible Memories that have a
    /// vector in `identity`'s space.
    pub async fn search_hybrid_covered(
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        identity: MemoryEmbeddingIdentity,
        query: MemoryHybridQuery,
        query_vector: &[f32],
        limits: MemoryStoreReadLimits,
    ) -> Result<(MemoryHybridSearchRead, EmbeddingCoverage), MemoryStoreError> {
        Self::search_hybrid_covered_in(
            Corpus::Memory,
            original,
            admission,
            identity,
            query,
            query_vector,
            limits,
        )
        .await
    }
    pub(crate) async fn search_hybrid_covered_in(
        corpus: Corpus,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        identity: MemoryEmbeddingIdentity,
        query: MemoryHybridQuery,
        query_vector: &[f32],
        limits: MemoryStoreReadLimits,
    ) -> Result<(MemoryHybridSearchRead, EmbeddingCoverage), MemoryStoreError> {
        native::check_read(corpus, original, admission)?;
        let super::MemoryEmbeddingCorpusRead::Published(mut corpus) =
            NativeMemoryStore::capture_embeddings_in(corpus, original, admission, identity, limits)
                .await?
        else {
            return Ok((
                MemoryHybridSearchRead::NoCorpus,
                EmbeddingCoverage::default(),
            ));
        };
        let read = corpus
            .search_hybrid(original, admission, query, query_vector)
            .await?;
        Ok((read, corpus.coverage().unwrap_or_default()))
    }
}
impl super::MemoryEmbeddingCorpus {
    pub async fn search_hybrid(
        &mut self,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        query: MemoryHybridQuery,
        query_vector: &[f32],
    ) -> Result<MemoryHybridSearchRead, MemoryStoreError> {
        self.check_read(original, admission)?;
        if query.corpus != self.corpus() {
            return Err(MemoryStoreError::Invalid("hybrid query corpus"));
        }
        let limits = self.state.limits;
        let (expanded, options) = query.into_parts(limits)?;
        if query_vector.len() != self.state.identity.dimensions().get() as usize
            || query_vector.iter().any(|v| !v.is_finite())
        {
            return Err(MemoryStoreError::Invalid("Memory query vector"));
        }
        self.renew_read(original, admission).await?;
        let identity = &self.state.identity;
        let generation = self.state.generation.clone();
        if self.is_empty() {
            return Ok(MemoryHybridSearchRead::PublishedEmpty { generation });
        }
        let read = &self.state.read;
        let before = || self.check_read(original, admission);
        let state = read.pin.json_fts_index_state("payload").await?;
        before()?;
        if state != JsonFtsIndexState::Ready {
            return Err(MemoryStoreError::LexicalIndexUnavailable(state));
        }
        let candidates =
            lexical_search::candidate_batches(&read.pin, original, expanded, limits, &before)
                .await?;
        let ranked = super::embeddings::query::rank_groups(
            &EmbeddingScan {
                corpus: self.corpus(),
                pin: &read.pin,
                original,
                owner: SourceOwner::Project(generation.project_id),
                limits,
            },
            identity,
            Some(query_vector),
            &options.filter,
            options.include_deleted_history,
            candidates,
            &before,
        )
        .await?;
        self.record_coverage(ranked.coverage);
        let mut semantic = ranked.semantic;
        // Lexical ranking covers the Memories without a vector in this space yet.
        if let Some(reason) = ranked
            .unavailable
            .filter(|_| semantic.is_empty() && ranked.lexical.is_empty())
        {
            return Ok(MemoryHybridSearchRead::Unavailable { generation, reason });
        }
        semantic.sort_by(|a, b| {
            a.distance
                .total_cmp(&b.distance)
                .then_with(|| a.id.cmp(&b.id))
        });
        let fused = fuse(ranked.lexical, semantic, || Ok(original.check()?))?;
        let total_hits = fused.len();
        let mut hits = Vec::new();
        for matched in fused.into_iter().take(options.top_k.get()) {
            before()?;
            let chain = history::chain(
                self.corpus(),
                &read.pin,
                original,
                matched.id,
                generation.project_id,
                limits,
                &before,
            )
            .await?
            .ok_or(MemoryStoreError::Invalid("hybrid selection binding"))?;
            hits.push(MemoryHybridHit {
                current: chain.current,
                lexical: matched.lexical,
                semantic: matched.semantic,
                score: matched.score,
            });
        }
        before()?;
        Ok(MemoryHybridSearchRead::Published {
            generation,
            total_hits,
            hits,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU128;
    fn id(n: u128) -> MemoryId {
        MemoryId::new(NonZeroU128::new(n).unwrap())
    }
    #[test]
    fn rrf_one_based_k60_dedup_disjoint_and_stable_tie_keep_raw_channel_values() {
        let lexical = vec![
            RankedLexicalMatch {
                id: id(1),
                matched_revision: NonZeroU64::MIN,
                location: MemoryMatchLocation::Current,
                score: -7.,
            },
            RankedLexicalMatch {
                id: id(2),
                matched_revision: NonZeroU64::MIN,
                location: MemoryMatchLocation::Current,
                score: 42.,
            },
            RankedLexicalMatch {
                id: id(1),
                matched_revision: NonZeroU64::MIN,
                location: MemoryMatchLocation::Current,
                score: 999.,
            },
        ];
        let semantic = vec![
            Score {
                id: id(2),
                revision: NonZeroU64::new(2).unwrap(),
                current: false,
                distance: 0.1,
            },
            Score {
                id: id(3),
                revision: NonZeroU64::MIN,
                current: true,
                distance: 0.2,
            },
        ];
        let ranked = fuse(lexical, semantic, || Ok(())).unwrap();
        assert_eq!(ranked.len(), 3);
        assert_eq!(ranked[0].id, id(2));
        assert_eq!(ranked[0].score, 1.0 / 62.0 + 1.0 / 61.0);
        assert_eq!(ranked[1].score, 1.0 / 61.0);
        assert_eq!(ranked[1].lexical.unwrap().score, -7.);
        assert_eq!(ranked[0].semantic.unwrap().distance, 0.1);
        assert_eq!(
            ranked[0].semantic.unwrap().location,
            MemoryMatchLocation::Archived {
                revision: NonZeroU64::new(2).unwrap()
            }
        );
        let ties = fuse(
            vec![RankedLexicalMatch {
                id: id(3),
                matched_revision: NonZeroU64::MIN,
                location: MemoryMatchLocation::Current,
                score: 0.,
            }],
            vec![Score {
                id: id(1),
                revision: NonZeroU64::MIN,
                current: true,
                distance: 1.,
            }],
            || Ok(()),
        )
        .unwrap();
        assert_eq!(
            ties.iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![id(1), id(3)]
        );
    }
}
