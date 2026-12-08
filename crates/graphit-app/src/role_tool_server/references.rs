//! Reads edges from the admitted source corpus; never resolves a foreign target.
use super::{State, ToolResult, catalog::Operation, error, parse};
use graphit_auth::{Permission, Principal, authorize};
use graphit_core::{
    artifact_store::StoreOwner, module_settings::Module, project_identity::ProjectId,
};
use graphit_data::knowledge_reference_query::{
    KnowledgeReferenceQueryError, KnowledgeReferencesCursor,
};
use graphit_hub::policy::RequestContext;
use graphit_knowledge::native_reference_query::{
    KnowledgeLogicalTarget, KnowledgeReferencesQuery, read_native_knowledge_references,
};
use graphit_records::{
    reference_projection::{LogicalScope, ReferenceTargetKind},
    task_store::{
        NativeTaskStore, TaskReferenceBacklinksQuery, TaskReferenceKind, TaskReferenceScope,
        TaskReferencesQuery,
    },
};
use serde::Deserialize;
use serde_json::Value;
use std::num::NonZeroUsize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Incoming {
    target_kind: TaskReferenceKind,
    /// Omitted: the admitted project.
    scope: Option<TaskReferenceScope>,
    id: String,
    context: Option<String>,
}
impl Incoming {
    fn borrow(&self, project: Option<ProjectId>) -> Option<KnowledgeLogicalTarget<'_>> {
        Some(KnowledgeLogicalTarget {
            target_kind: match self.target_kind {
                TaskReferenceKind::Task => ReferenceTargetKind::Task,
                TaskReferenceKind::Session => ReferenceTargetKind::Session,
                TaskReferenceKind::Memory => ReferenceTargetKind::Memory,
                TaskReferenceKind::Knowledge => ReferenceTargetKind::Knowledge,
                TaskReferenceKind::Answer => ReferenceTargetKind::Answer,
            },
            scope: match &self.scope {
                Some(TaskReferenceScope::Project(id)) => LogicalScope::Project(*id),
                Some(TaskReferenceScope::User(id)) => LogicalScope::User(id),
                None => LogicalScope::Project(project?),
            },
            id: &self.id,
            context: self.context.as_deref(),
        })
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Knowledge {
    outgoing: Option<String>,
    incoming: Option<Incoming>,
    page_size: NonZeroUsize,
    outgoing_cursor: Option<KnowledgeReferencesCursor>,
    incoming_cursor: Option<KnowledgeReferencesCursor>,
}
pub(super) async fn read(
    state: &State,
    grant: &Principal,
    operation: Operation,
    input: Option<Value>,
    original: &RequestContext<'_>,
) -> ToolResult {
    let module = match operation {
        Operation::TaskReferences => Module::Task,
        Operation::KnowledgeReferences => Module::Knowledge,
        _ => return Err(error("unknown_tool")),
    };
    authorize(grant, Permission::Read(module))
        .map_err(|_| error("authentication_or_permission_denied"))?;
    let result = read_admitted(
        grant,
        operation == Operation::KnowledgeReferences,
        input,
        original,
        state.task.read,
        state.policy.knowledge,
    )
    .await?;
    original
        .check()
        .map_err(|_| error("request_cancelled_or_expired"))?;
    Ok(result)
}

pub(crate) async fn read_admitted(
    admission: &Principal,
    knowledge: bool,
    input: Option<Value>,
    original: &RequestContext<'_>,
    task_limits: graphit_records::task_store::TaskStoreReadLimits,
    knowledge_limits: graphit_data::knowledge_index::KnowledgeIndexReadLimits,
) -> ToolResult {
    let operation = if knowledge {
        Operation::KnowledgeReferences
    } else {
        Operation::TaskReferences
    };
    let result = match operation {
        Operation::TaskReferences => {
            #[derive(Deserialize)]
            #[serde(untagged)]
            enum Query {
                Focus(TaskReferencesQuery),
                Backlinks(TaskReferenceBacklinksQuery),
            }
            let query: Query = parse(input)?;
            let result = match query {
                Query::Focus(query) => {
                    NativeTaskStore::references(original.snapshot(), admission, query, task_limits)
                        .await
                        .and_then(|value| {
                            serde_json::to_value(value).map_err(|_| {
                                graphit_records::task_store::TaskStoreError::Invalid(
                                    "response encoding",
                                )
                            })
                        })
                }
                Query::Backlinks(query) => NativeTaskStore::reference_backlinks(
                    original.snapshot(),
                    admission,
                    query,
                    task_limits,
                )
                .await
                .and_then(|value| {
                    serde_json::to_value(value).map_err(|_| {
                        graphit_records::task_store::TaskStoreError::Invalid("response encoding")
                    })
                }),
            }
            .map_err(crate::task_server::Failure::store);
            match result {
                Ok(value) => value,
                Err(cause) => {
                    return Err(serde_json::to_value(cause)
                        .map_err(|_| error("response_encoding_failed"))?);
                }
            }
        }
        Operation::KnowledgeReferences => {
            let query: Knowledge = parse(input)?;
            let project = match admission.project().map(|project| project.scope.owner()) {
                Ok(StoreOwner::Project { project_id }) => Some(*project_id),
                _ => None,
            };
            let incoming = match &query.incoming {
                Some(incoming) => Some(
                    incoming
                        .borrow(project)
                        .ok_or_else(|| error("invalid_arguments"))?,
                ),
                None => None,
            };
            let result = read_native_knowledge_references(
                original.snapshot(),
                admission,
                KnowledgeReferencesQuery {
                    outgoing: query.outgoing.as_deref(),
                    incoming,
                    page_size: query.page_size,
                    outgoing_cursor: query.outgoing_cursor.as_ref(),
                    incoming_cursor: query.incoming_cursor.as_ref(),
                },
                knowledge_limits,
            )
            .await
            .map_err(|cause| match cause {
                KnowledgeReferenceQueryError::Data(cause) => super::knowledge::failure(cause),
                KnowledgeReferenceQueryError::InvalidQuery(_) => error("invalid_arguments"),
                KnowledgeReferenceQueryError::InvalidCursor => error("invalid_cursor"),
                KnowledgeReferenceQueryError::UnknownSource => error("unknown_source"),
            })?;
            serde_json::to_value(result).map_err(|_| error("response_encoding_failed"))?
        }
        _ => unreachable!("operation checked before admission"),
    };
    original
        .check()
        .map_err(|_| error("request_cancelled_or_expired"))?;
    Ok(result)
}
