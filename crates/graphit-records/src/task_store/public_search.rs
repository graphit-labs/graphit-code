//! Public, derived JSON input; private Task payloads are never indexed.
use super::{TaskStoreError, TaskStoreReadLimits, rows};
use futures::TryStreamExt;
use graphit_core::file_io::SnapshotContext;
use graphit_data::{
    lance_branch_store::{BranchError, BranchSnapshot},
    lance_module_store::StoreError,
};
use serde::Serialize;
use std::collections::HashSet;

pub(super) const COLUMN: &str = "public_search";
pub(super) const INDEX_NAME: &str = "task-public-json-content-v1";

#[derive(Serialize)]
struct SpecificationText<'a> {
    title: &'a str,
    description: &'a str,
    check_text: Vec<&'a str>,
    evidence: Vec<&'a str>,
}
#[derive(Serialize)]
struct CommentText<'a> {
    comment_body: &'a str,
}

pub(super) fn encode(row: &rows::Row) -> Result<String, TaskStoreError> {
    Ok(match row {
        rows::Row::Task(stored) => {
            let s = &stored.record.specification;
            serde_json::to_string(&SpecificationText {
                title: &s.title,
                description: &s.description,
                check_text: s.acceptance().collect(),
                evidence: vec![],
            })?
        }
        rows::Row::TaskComment(c) => serde_json::to_string(&CommentText {
            comment_body: &c.body,
        })?,
        _ => "{}".to_owned(),
    })
}

/// Validate every physical row and public projection from this exact pin.
pub(super) async fn scan_validate(
    pin: &BranchSnapshot,
    original: &SnapshotContext,
    read_limits: TaskStoreReadLimits,
    before: impl Fn() -> Result<(), TaskStoreError>,
) -> Result<(), TaskStoreError> {
    before()?;
    let mut scan = pin.scan();
    scan.filter("kind != 'embedding'")
        .map_err(StoreError::from)?;
    let base = rows::schema();
    let fields: Vec<_> = base.fields().iter().map(|f| f.name().as_str()).collect();
    scan.project(&fields).map_err(StoreError::from)?;
    scan.batch_size(read_limits.batch_rows.get() as usize);
    let mut stream = crate::storage::read(original, scan.try_into_stream())
        .await?
        .map_err(StoreError::from)?;
    let mut keys = HashSet::new();
    loop {
        before()?;
        let next = crate::storage::read(original, stream.try_next())
            .await?
            .map_err(StoreError::from)?;
        let Some(batch) = next else { break };
        if batch.schema() != rows::schema() {
            return Err(BranchError::SchemaMismatch.into());
        }
        for row in 0..batch.num_rows() {
            original.check()?;
            rows::decode(&batch, row, original)?;
            let key = rows::required(&batch, "row_key", row)?;
            if !keys.insert(key.to_owned()) {
                return Err(TaskStoreError::Invalid("duplicate Task physical row"));
            }
        }
    }
    before()
}
