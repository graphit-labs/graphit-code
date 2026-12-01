use super::{FindInput, FindItem, Page, ReadRequest, ReadResponse, RecordKind, input::opaque};
use crate::task_store::{
    CatalogueFilter, NativeTaskStore, RecordGet, SessionHead, TaskReadView, TaskSearchMode,
    TaskStoreError, TaskStoreReadLimits,
};
use graphit_auth::Principal;
use graphit_core::file_io::SnapshotContext;
use std::{num::NonZeroUsize, sync::Arc};

/// Dispatches against the caller's principal and original request.
/// Semantic and hybrid search need an embedding model, so hosts run those.
pub async fn execute_read(
    request: ReadRequest,
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    limits: TaskStoreReadLimits,
    max_query_bytes: NonZeroUsize,
) -> Result<ReadResponse, TaskStoreError> {
    Ok(match request {
        ReadRequest::Get(input) => ReadResponse::Get(
            Box::pin(NativeTaskStore::read_record(
                original,
                admission,
                RecordGet {
                    id: input.id,
                    history: input.history,
                    comments: input.comments,
                },
                limits,
            ))
            .await?
            .ok_or(TaskStoreError::MissingTask)?
            .into(),
        ),
        ReadRequest::Find(input) if input.kind == Some(RecordKind::Session) => {
            ReadResponse::Find(find_sessions(&input, original, admission, limits).await?)
        }
        ReadRequest::Find(input) => {
            if let Some(query) = input.search_query()? {
                if query.mode != TaskSearchMode::Fts {
                    return Err(TaskStoreError::Invalid(
                        "semantic and hybrid search run in the host",
                    ));
                }
                ReadResponse::Find(
                    Box::pin(NativeTaskStore::search_lexical(
                        original,
                        admission,
                        query,
                        limits,
                        max_query_bytes,
                    ))
                    .await?
                    .into(),
                )
            } else {
                let cursor = input.cursor.clone().map(opaque).transpose()?;
                ReadResponse::Find(
                    Box::pin(NativeTaskStore::catalogue(
                        original,
                        admission,
                        limits,
                        CatalogueFilter {
                            query: None,
                            status: input.status,
                            session_id: input.session_id,
                            flagged: input.flagged,
                            blocked: input.blocked,
                        },
                        input.limit(),
                        cursor.as_ref(),
                    ))
                    .await?
                    .into(),
                )
            }
        }
        ReadRequest::SessionHeads => ReadResponse::SessionHeads(Page {
            items: Box::pin(NativeTaskStore::session_heads(original, admission, limits)).await?,
            cursor: None,
            semantic: None,
        }),
    })
}

/// Sessions, most recently updated first, filtered by status and title text.
async fn find_sessions(
    input: &FindInput,
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    limits: TaskStoreReadLimits,
) -> Result<Page<FindItem>, TaskStoreError> {
    let offset: usize = input
        .cursor
        .clone()
        .map(opaque_offset)
        .transpose()?
        .unwrap_or(0);
    let sessions: Vec<SessionHead> =
        match Box::pin(NativeTaskStore::read_view(original, admission, limits)).await? {
            TaskReadView::NoCorpus => vec![],
            TaskReadView::Published { sessions, .. } => sessions,
        };
    let text = input.text.as_deref().map(str::to_lowercase);
    let matching: Vec<_> = sessions
        .into_iter()
        .filter(|s| input.status.is_none_or(|status| status == s.status))
        .filter(|s| {
            text.as_deref()
                .is_none_or(|text| s.title.to_lowercase().contains(text))
        })
        .collect();
    let end = offset
        .saturating_add(input.limit().get())
        .min(matching.len());
    let cursor = (end < matching.len()).then(|| graphit_core::opaque_cursor::encode(&end));
    Ok(Page {
        items: matching
            .into_iter()
            .skip(offset)
            .take(end.saturating_sub(offset))
            .map(FindItem::Session)
            .collect(),
        cursor,
        semantic: None,
    })
}
fn opaque_offset(text: String) -> Result<usize, TaskStoreError> {
    graphit_core::opaque_cursor::decode(&text).map_err(|_| TaskStoreError::InvalidCursor)
}
