//! Imported reads retain one registered documentary/vector SDK snapshot.
use super::*;
use graphit_data::{
    knowledge_embeddings::*,
    knowledge_index::KnowledgeDocument,
    knowledge_search::{self as search, KnowledgeSearchError},
};

#[derive(Debug)]
pub enum ImportedKnowledgeSemanticError {
    Reader(ImportedKnowledgeReadError),
    Embedding(KnowledgeEmbeddingError),
    Query(KnowledgeSearchError),
    Projection(crate::embedding_projection::KnowledgeEmbeddingProjectionError),
}
impl fmt::Display for ImportedKnowledgeSemanticError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("imported Knowledge semantic operation failed")
    }
}
impl Error for ImportedKnowledgeSemanticError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Reader(e) => Some(e),
            Self::Embedding(e) => Some(e),
            Self::Query(e) => Some(e),
            Self::Projection(e) => Some(e),
        }
    }
}
type Result<T> = std::result::Result<T, ImportedKnowledgeSemanticError>;
use ImportedKnowledgeSemanticError as E;

/// Current recipe observations only, never copied from the stored NN fingerprints.
pub struct ImportedKnowledgeEmbeddingInput {
    pub slug: String,
    pub input_fingerprint: [u8; 32],
}
impl ImportedKnowledgeEmbeddingInput {
    pub fn as_input(&self) -> KnowledgeEmbeddingInput<'_> {
        KnowledgeEmbeddingInput {
            slug: &self.slug,
            input_fingerprint: self.input_fingerprint,
        }
    }
}

pub struct CapturedImportedKnowledgeSemantic<'r, 'a> {
    reader: &'r CapturedImportedKnowledge<'a>,
    capture: KnowledgeEmbeddingSnapshotCapture,
}

impl<'a> CapturedImportedKnowledge<'a> {
    /// Observe the optional vector extension on this reader's retained Source pin.
    pub async fn capture_semantic(
        &self,
        limits: KnowledgeIndexReadLimits,
    ) -> Result<CapturedImportedKnowledgeSemantic<'_, 'a>> {
        let semantic = native_knowledge_embedding_dimensions(self.snapshot.schema())
            .map_err(E::Embedding)?
            .map(|_| self.pin.clone());
        let capture = capture_knowledge_embedding_snapshots_guarded(
            self.original,
            self.snapshot.clone(),
            semantic,
            limits,
            || Ok(()),
        )
        .await
        .map_err(E::Embedding)?;
        Ok(CapturedImportedKnowledgeSemantic {
            reader: self,
            capture,
        })
    }
}

impl<'r, 'a> CapturedImportedKnowledgeSemantic<'r, 'a> {
    pub(super) fn imported_reader(&self) -> &'r CapturedImportedKnowledge<'a> {
        self.reader
    }
    pub fn source_generation(&self) -> &KnowledgeGeneration {
        self.capture.source_generation()
    }
    pub fn semantic_generation(&self) -> Option<KnowledgeEmbeddingGeneration> {
        self.capture.semantic_generation()
    }
    /// Read selected bodies from this capture's retained documentary/vector pin.
    pub async fn read_selected_documents(
        &self,
        slugs: &[&str],
    ) -> Result<search::KnowledgeSelectedDocuments> {
        self.capture
            .read_selected_documents_guarded(self.reader.original, slugs, || Ok(()))
            .await
            .map_err(E::Query)
    }

    /// Read documents from this capture without requiring a model identity.
    /// Some(empty) is a Removed batch; only None completes the actual Data cursor.
    pub async fn next_documents(&self) -> Result<Option<Vec<KnowledgeDocument>>> {
        self.capture
            .next_documents_guarded(self.reader.original, || Ok(()))
            .await
            .map_err(E::Embedding)
    }
    /// Stream recipe inputs, discarding each document's body and temporary text.
    /// This consumes the same cursor as next_documents.
    pub async fn next_inputs(
        &self,
        identity: &KnowledgeEmbeddingIdentity,
    ) -> Result<Option<Vec<ImportedKnowledgeEmbeddingInput>>> {
        use crate::embedding_projection as projection;
        if identity.projection_recipe() != projection::KNOWLEDGE_DOCUMENT_EMBEDDING_RECIPE {
            return Err(E::Projection(
                projection::KnowledgeEmbeddingProjectionError::InvalidRecipe,
            ));
        }
        let Some(documents) = self.next_documents().await? else {
            return Ok(None);
        };
        let mut inputs = Vec::with_capacity(documents.len());
        for document in documents {
            let input_fingerprint =
                projection::document_fingerprint(self.reader.original, &document, identity)
                    .map_err(E::Projection)?;
            inputs.push(ImportedKnowledgeEmbeddingInput {
                slug: document.slug,
                input_fingerprint,
            });
        }
        Ok(Some(inputs))
    }
    pub fn search_readiness(
        &self,
        identity: &KnowledgeEmbeddingIdentity,
        current_inputs: &[KnowledgeEmbeddingInput<'_>],
    ) -> Result<KnowledgeEmbeddingSearchReadiness> {
        self.capture
            .search_readiness_guarded(self.reader.original, identity, current_inputs, || Ok(()))
            .map_err(E::Embedding)
    }
    fn binding(
        &self,
        caller: &str,
        limits: search::KnowledgeSearchLimits,
        preview: crate::preview::MarkdownPreviewLimits,
    ) -> Result<String> {
        if caller.len() > limits.max_query_bytes.get() {
            return Err(E::Query(KnowledgeSearchError::InvalidQuery("query_bytes")));
        }
        let selection = crate::imported_reference_query::selection_binding(
            self.reader.original,
            &self.reader.installation,
            self.reader.input,
        )
        .map_err(|e| {
            E::Query(KnowledgeSearchError::Data(KnowledgeIndexError::Request(
                io::Error::other(e),
            )))
        })?;
        let selection = serde_json::to_string(&selection).map_err(|e| {
            E::Query(KnowledgeSearchError::Data(
                KnowledgeIndexError::ReferenceSerialization(e),
            ))
        })?;
        Ok(crate::search::preview_binding(
            &(format!("{}:{}", selection.len(), selection) + caller),
            preview,
        ))
    }
    pub async fn search(
        &self,
        identity: &KnowledgeEmbeddingIdentity,
        current_inputs: &[KnowledgeEmbeddingInput<'_>],
        query: search::KnowledgeVectorSearchQuery<'_>,
        limits: search::KnowledgeSearchLimits,
        preview_limits: crate::preview::MarkdownPreviewLimits,
    ) -> Result<search::KnowledgeVectorSearchPage> {
        let binding = self.binding(query.page.caller_binding, limits, preview_limits)?;
        let query = search::KnowledgeVectorSearchQuery {
            page: search::KnowledgeLexicalQuery {
                caller_binding: &binding,
                ..query.page
            },
            ..query
        };
        let page = query_knowledge_vector_snapshots_guarded(
            self.reader.original,
            &self.capture,
            identity,
            current_inputs,
            query,
            limits,
            || Ok(()),
            |body, summary, remaining| {
                crate::search::render_preview(
                    self.reader.original,
                    body,
                    summary,
                    preview_limits,
                    remaining,
                )
            },
        )
        .await
        .map_err(E::Query)?;
        let mut page = page;
        let slugs = page
            .hits
            .iter()
            .filter(|hit| hit.best_chunk.is_some())
            .map(|hit| hit.slug.as_str())
            .collect::<Vec<_>>();
        if !slugs.is_empty() {
            let selected = self.read_selected_documents(&slugs).await?;
            crate::embedding_projection::resolve_section_anchors(
                self.reader.original,
                &mut page.hits,
                &selected.documents,
            )
            .map_err(E::Projection)?;
        }
        Ok(page)
    }
    pub async fn source_search(
        &self,
        query: search::KnowledgeLexicalQuery<'_>,
        limits: search::KnowledgeSearchLimits,
        preview_limits: crate::preview::MarkdownPreviewLimits,
    ) -> Result<search::KnowledgeSearchPage> {
        let binding = self.binding(query.caller_binding, limits, preview_limits)?;
        let query = search::KnowledgeLexicalQuery {
            caller_binding: &binding,
            ..query
        };
        query_knowledge_embedding_snapshot_source_search_guarded(
            self.reader.original,
            &self.capture,
            query,
            limits,
            || Ok(()),
            |body, summary, remaining| {
                crate::search::render_preview(
                    self.reader.original,
                    body,
                    summary,
                    preview_limits,
                    remaining,
                )
            },
        )
        .await
        .map_err(E::Query)
    }
}
