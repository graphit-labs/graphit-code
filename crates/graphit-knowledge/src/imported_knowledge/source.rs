//! Source-only document cursors and physical export of Imported Knowledge.
use super::*;
use graphit_core::artifact_store::{CapturedSourceReader, SnapshotPolicy, SourceReadLimits};
use graphit_data::{
    knowledge_embeddings::{
        KnowledgeEmbeddingError, KnowledgeEmbeddingSnapshotCapture,
        capture_knowledge_embedding_snapshots_guarded,
    },
    knowledge_index::KnowledgeDocument,
};
use std::sync::Arc;

#[derive(Debug)]
pub enum ImportedKnowledgeSourceError {
    Reader(ImportedKnowledgeReadError),
    Embedding(KnowledgeEmbeddingError),
    Query(graphit_data::knowledge_search::KnowledgeSearchError),
}
impl fmt::Display for ImportedKnowledgeSourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("imported Knowledge source operation failed")
    }
}
impl Error for ImportedKnowledgeSourceError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Reader(error) => Some(error),
            Self::Embedding(error) => Some(error),
            Self::Query(error) => Some(error),
        }
    }
}
use ImportedKnowledgeSourceError as E;
type Result<T> = std::result::Result<T, E>;

pub struct CapturedImportedKnowledgeSource<'r, 'a> {
    reader: &'r CapturedImportedKnowledge<'a>,
    capture: KnowledgeEmbeddingSnapshotCapture,
}
impl<'a> CapturedImportedKnowledge<'a> {
    /// Validate a destination outside this readonly Imported payload before staging.
    pub fn validate_export_destination(
        &self,
        destination: &Path,
    ) -> std::result::Result<(), ImportedKnowledgeReadError> {
        graphit_data::knowledge_search::validate_knowledge_export_destination_path(
            &self.root,
            destination,
        )
        .map_err(ImportedKnowledgeReadError::Io)
    }
    /// Retain this exact Source pin without opening NN or decoding Pair metadata.
    pub async fn capture_source(
        &self,
        limits: KnowledgeIndexReadLimits,
    ) -> Result<CapturedImportedKnowledgeSource<'_, 'a>> {
        let capture = capture_knowledge_embedding_snapshots_guarded(
            self.original,
            self.snapshot.clone(),
            None,
            limits,
            || Ok(()),
        )
        .await
        .map_err(E::Embedding)?;
        Ok(CapturedImportedKnowledgeSource {
            reader: self,
            capture,
        })
    }
}
impl CapturedImportedKnowledgeSource<'_, '_> {
    pub fn source_generation(&self) -> &KnowledgeGeneration {
        self.capture.source_generation()
    }
    /// Read selected bodies from this exact retained Source pin.
    pub async fn read_selected_documents(
        &self,
        slugs: &[&str],
    ) -> Result<graphit_data::knowledge_search::KnowledgeSelectedDocuments> {
        self.capture
            .read_selected_documents_guarded(self.reader.original, slugs, || Ok(()))
            .await
            .map_err(E::Query)
    }

    /// Some(empty) is a Removed batch; only None completes this cursor.
    /// An abandoned or failed read cannot be resumed as a healthy EOF.
    pub async fn next_documents(&self) -> Result<Option<Vec<KnowledgeDocument>>> {
        self.capture
            .next_documents_guarded(self.reader.original, || Ok(()))
            .await
            .map_err(E::Embedding)
    }
}

/// Keeps physical content and the single SDK pin alive together.
pub struct ImportedKnowledgePhysicalSource<'s, 'r, 'a> {
    semantic: &'s CapturedImportedKnowledgeSemantic<'r, 'a>,
    source: CapturedSourceReader,
}
impl<'r, 'a> CapturedImportedKnowledgeSemantic<'r, 'a> {
    /// Capture physical content under the retained SDK snapshot.
    pub async fn capture_physical_source(
        &self,
        policy: &SnapshotPolicy,
        limits: SourceReadLimits,
    ) -> std::result::Result<
        ImportedKnowledgePhysicalSource<'_, 'r, 'a>,
        ImportedKnowledgeSemanticError,
    > {
        let reader = self.imported_reader();
        let source = CapturedSourceReader::capture(
            &reader.root,
            graphit_fs::NodeKind::Directory,
            policy,
            limits,
            Arc::clone(reader.original),
        )
        .map_err(ImportedKnowledgeReadError::Io)
        .map_err(ImportedKnowledgeSemanticError::Reader)?;
        Ok(ImportedKnowledgePhysicalSource {
            semantic: self,
            source,
        })
    }
}
impl ImportedKnowledgePhysicalSource<'_, '_, '_> {
    pub fn reader(&self) -> &CapturedSourceReader {
        &self.source
    }
    pub fn generation(&self) -> &graphit_data::knowledge_index::KnowledgeGeneration {
        self.semantic.source_generation()
    }
}
