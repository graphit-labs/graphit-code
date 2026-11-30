//! Dream from an agent connected over MCP: the agent sends its proposal and Graphit applies it
//! with the same validation the daemon's Dream uses (`graphit_daemon::dream::recipe`).
use super::{TaskPolicy, mutation::write_limits};
use graphit_auth::{Permission, Principal, authorize};
use graphit_core::file_io::SnapshotContext;
use graphit_daemon::dream::{Application, AppliedOperation, recipe};
use graphit_records::memory_store::{
    MemoryListFilter, MemoryListRead, MemoryStoreError, NativeMemoryStore,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

/// The proposal: the `actions` array of the `dream` job.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Input {
    pub actions: Vec<Value>,
}

#[derive(Serialize)]
pub(crate) struct Output {
    pub folded: usize,
    pub deleted: usize,
}

/// Validate the proposal against the project's current memories and apply it. A proposal with
/// any invalid action changes nothing.
pub(crate) async fn apply(
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    policy: &TaskPolicy,
    input: Input,
) -> Result<Output, MemoryStoreError> {
    authorize(admission, Permission::WriteFencedMemory)
        .map_err(|error| MemoryStoreError::Auth(error.into()))?;
    let limits = write_limits(policy)?;
    let memories = match NativeMemoryStore::list(
        original,
        admission,
        MemoryListFilter::default(),
        limits.read,
    )
    .await?
    {
        MemoryListRead::NoCorpus => Vec::new(),
        MemoryListRead::Published { memories, .. } => memories,
    };
    let proposal =
        serde_json::to_string(&input).map_err(|_| MemoryStoreError::Invalid("proposal"))?;
    let prepared = recipe::prepare(
        &proposal,
        &memories,
        "mcp-dream",
        limits.max_input_bytes,
        original,
    )
    .map_err(|_| MemoryStoreError::Invalid("the Dream proposal is invalid"))?;
    let mut application = Application::new(prepared);
    application.apply(original, admission, limits).await?;
    let receipts = application.receipts();
    Ok(Output {
        folded: receipts
            .iter()
            .filter(|r| matches!(r, AppliedOperation::Fold(_)))
            .count(),
        deleted: receipts
            .iter()
            .filter(|r| matches!(r, AppliedOperation::Delete(_)))
            .count(),
    })
}
