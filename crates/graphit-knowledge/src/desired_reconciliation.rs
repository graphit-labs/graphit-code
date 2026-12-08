//! Publish authorized source changes through the existing per-file producers.

use crate::{
    compilation_fingerprint::CompilationFingerprintLimits,
    desired_corpus::{
        DesiredCorpusError, KnowledgeDesiredPreparationLimits, KnowledgeSourceCaptureLimits,
    },
    document_authored_references::DocumentAuthoredReferenceError,
    native_document_mapping::NativeAuthoredMappingError,
    references::ReferenceLimits,
};
use graphit_auth::{AuthError, Permission, Principal, authorize};
use graphit_core::{config::ConfigSnapshot, file_io::SnapshotContext, module_settings::Module};
use graphit_data::{
    knowledge_document_lifecycle::{
        KnowledgeDocumentLifecycleError, KnowledgeDocumentLifecycleLimits,
        KnowledgeSourceFirstPublicationError,
    },
    knowledge_document_projection::{
        KnowledgeDocumentProjectionError, KnowledgeDocumentProjectionLimits,
    },
    knowledge_document_update::KnowledgeDocumentUpdateResult,
    knowledge_index::KnowledgeFirstPublication,
    knowledge_references::{
        KnowledgeAuthoredReference, KnowledgeReferenceScope, KnowledgeReferenceTargetKind,
    },
    lance_module_store::RecoveryKey,
};
use graphit_records::reference_projection::{
    AuthoredReferenceUpdate, LogicalScope, ReferenceTargetKind,
};
use std::{collections::TryReserveError, error::Error, fmt, io, sync::Arc};

#[derive(Clone, Copy)]
pub struct KnowledgeDesiredReconciliationLimits {
    pub capture: KnowledgeSourceCaptureLimits,
    pub preparation: KnowledgeDesiredPreparationLimits,
    pub fingerprint: CompilationFingerprintLimits,
    pub references: ReferenceLimits,
    pub authored_references: crate::document_authored_references::DocumentAuthoredReferenceLimits,
    pub projection: KnowledgeDocumentProjectionLimits,
    pub index: KnowledgeDocumentLifecycleLimits,
}

#[derive(Debug)]
pub enum KnowledgeDesiredReconciliationResult {
    First {
        publication: KnowledgeFirstPublication,
        recovery_key: RecoveryKey,
    },
    Existing(KnowledgeDocumentUpdateResult),
}

#[derive(Debug)]
pub enum KnowledgeDesiredReconciliationError {
    Auth(AuthError),
    Request(io::Error),
    BrandMismatch,
    FileWorker(tokio::task::JoinError),
    Source(Box<DesiredCorpusError>),
    Mapping(NativeAuthoredMappingError),
    Authored(DocumentAuthoredReferenceError),
    Projection(KnowledgeDocumentProjectionError),
    DataFirst(KnowledgeSourceFirstPublicationError),
    DataImage(graphit_data::knowledge_index::KnowledgeIndexError),
    Embeddings(Box<graphit_data::knowledge_embeddings::KnowledgeEmbeddingError>),
    DataLifecycle(KnowledgeDocumentLifecycleError),
    Allocation(TryReserveError),
    Overflow(&'static str),
    Published {
        publication: Box<KnowledgeDesiredReconciliationResult>,
        pending_paths: std::collections::BTreeSet<std::path::PathBuf>,
        cause: Box<Self>,
    },
}
impl fmt::Display for KnowledgeDesiredReconciliationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Knowledge desired reconciliation: {self:?}")
    }
}
impl Error for KnowledgeDesiredReconciliationError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Auth(e) => Some(e),
            Self::Request(e) => Some(e),
            Self::FileWorker(e) => Some(e),
            Self::Source(e) => Some(e.as_ref()),
            Self::Mapping(e) => Some(e),
            Self::Authored(e) => Some(e),
            Self::Projection(e) => Some(e),
            Self::DataFirst(e) => Some(e),
            Self::DataImage(e) => Some(e),
            Self::Embeddings(e) => Some(e.as_ref()),
            Self::DataLifecycle(e) => Some(e),
            Self::Allocation(e) => Some(e),
            Self::Published { cause, .. } => Some(cause.as_ref()),
            _ => None,
        }
    }
}
impl From<DesiredCorpusError> for KnowledgeDesiredReconciliationError {
    fn from(error: DesiredCorpusError) -> Self {
        Self::Source(Box::new(error))
    }
}
type Result<T> = std::result::Result<T, KnowledgeDesiredReconciliationError>;

/// Live-request check between steps; authority is checked once at the entry point.
pub(crate) fn check(original: &SnapshotContext) -> Result<()> {
    original
        .check()
        .map_err(KnowledgeDesiredReconciliationError::Request)
}

/// Publish each selected FILE independently. `changes` contains project-relative
/// paths; an empty set resumes embedding work without reparsing saved documents.
/// Notifications contain only committed slugs, never source owners or bodies.
#[allow(clippy::too_many_arguments)]
pub async fn reconcile_knowledge_source_changes(
    original: &Arc<SnapshotContext>,
    principal: &Principal,
    config: &ConfigSnapshot,
    kind_on_absent: &str,
    changes: Option<&std::collections::BTreeSet<std::path::PathBuf>>,
    on_file: &(dyn Fn(&str) + Sync),
    before_file: &(dyn Fn() -> io::Result<()> + Sync),
    limits: KnowledgeDesiredReconciliationLimits,
) -> Result<KnowledgeDesiredReconciliationResult> {
    use KnowledgeDesiredReconciliationError as E;
    authorize(principal, Permission::Read(Module::Knowledge)).map_err(E::Auth)?;
    authorize(principal, Permission::MutateModule(Module::Knowledge)).map_err(E::Auth)?;
    check(original)?;
    before_file().map_err(KnowledgeDesiredReconciliationError::Request)?;
    let project = principal.project().map_err(E::Auth)?;
    if config.brand() != project.scope.brand() {
        return Err(KnowledgeDesiredReconciliationError::BrandMismatch);
    }
    if changes.is_some_and(std::collections::BTreeSet::is_empty) {
        use graphit_data::knowledge_document_lifecycle::{
            KnowledgeSourceOrigins, read_native_knowledge_source_origins,
        };
        return match read_native_knowledge_source_origins(original, principal, limits.index.read)
            .await
            .map_err(KnowledgeDesiredReconciliationError::DataLifecycle)?
        {
            KnowledgeSourceOrigins::NoCorpus => {
                Err(KnowledgeDesiredReconciliationError::DataLifecycle(
                    KnowledgeDocumentLifecycleError::NoCorpus,
                ))
            }
            KnowledgeSourceOrigins::Published {
                generation, heads, ..
            } => {
                for head in heads {
                    check(original)?;
                    before_file().map_err(KnowledgeDesiredReconciliationError::Request)?;
                    on_file(&head.slug);
                }
                Ok(KnowledgeDesiredReconciliationResult::Existing(
                    KnowledgeDocumentUpdateResult::Unchanged { generation },
                ))
            }
        };
    }
    check(original)?;
    before_file().map_err(KnowledgeDesiredReconciliationError::Request)?;
    let selection = crate::desired_corpus::capture_selection_worker(
        original,
        principal,
        config,
        changes,
        limits.capture,
    )
    .await?;
    check(original)?;
    before_file().map_err(KnowledgeDesiredReconciliationError::Request)?;
    crate::source_stream::publish_source_changes(
        original,
        principal,
        &selection,
        kind_on_absent,
        changes,
        on_file,
        before_file,
        limits,
    )
    .await
}

pub(crate) fn convert_authored_references<'a>(
    decision: AuthoredReferenceUpdate<'a>,
    before: &impl Fn() -> Result<()>,
) -> Result<Option<Vec<KnowledgeAuthoredReference<'a>>>> {
    use KnowledgeDesiredReconciliationError as E;
    Ok(match decision {
        AuthoredReferenceUpdate::Preserve => None,
        AuthoredReferenceUpdate::Replace(refs) => {
            let mut converted = Vec::new();
            converted
                .try_reserve_exact(refs.len())
                .map_err(E::Allocation)?;
            for r in refs {
                before()?;
                converted.push(KnowledgeAuthoredReference {
                    target_kind: match r.target_kind {
                        ReferenceTargetKind::Task => KnowledgeReferenceTargetKind::Task,
                        ReferenceTargetKind::Session => KnowledgeReferenceTargetKind::Session,
                        ReferenceTargetKind::Memory => KnowledgeReferenceTargetKind::Memory,
                        ReferenceTargetKind::Knowledge => KnowledgeReferenceTargetKind::Knowledge,
                        ReferenceTargetKind::Answer => KnowledgeReferenceTargetKind::Answer,
                    },
                    scope: match r.scope {
                        LogicalScope::Project(id) => KnowledgeReferenceScope::Project(id),
                        LogicalScope::User(id) => KnowledgeReferenceScope::User(id),
                    },
                    id: r.id,
                    context: r.context,
                    relation: r.relation,
                    field: r.field,
                });
            }
            Some(converted)
        }
    })
}

#[cfg(test)]
mod tests;
