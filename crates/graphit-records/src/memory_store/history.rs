use super::{native, read, *};
use graphit_auth::ProjectReadAdmission;
use graphit_core::{file_io::SnapshotContext, project_identity::ProjectId};
use graphit_data::lance_branch_store::BranchSnapshot;
use std::{collections::HashSet, sync::Arc};

/// One validated revision chain; Project and USER layouts differ only in row types.
pub(crate) struct MemoryChain<C, R> {
    pub creation: C,
    pub current: Memory,
    pub deleted: bool,
    pub revisions: Vec<R>,
}
pub(crate) type Chain = MemoryChain<CreationMemory, MemoryRevision>;

/// Layout-specific accessors and error texts of one decoded chain row.
pub(crate) trait ChainRow: Sized {
    type Creation;
    type Revision;
    /// attempt, member, binding, after-delete, fork, current/history.
    const ERRORS: [&'static str; 6];
    fn kind(&self) -> &str;
    fn attempt(&self) -> (String, String, String);
    fn binds(&self, creation: &Self) -> bool;
    fn into_parts(self) -> (Memory, bool, Option<Self::Creation>, Option<Self::Revision>);
    fn creation_memory(creation: &Self::Creation) -> &Memory;
    /// before, after, deleted.
    fn step(revision: &Self::Revision) -> (&Memory, &Memory, bool);
}
impl ChainRow for super::rows::Row {
    type Creation = CreationMemory;
    type Revision = MemoryRevision;
    const ERRORS: [&'static str; 6] = [
        "duplicate Memory chain attempt",
        "duplicate Memory chain member",
        "Memory creation binding disagrees",
        "revision after deleted Memory",
        "Memory history fork",
        "Memory current/history disagrees",
    ];
    fn kind(&self) -> &str {
        &self.kind
    }
    fn attempt(&self) -> (String, String, String) {
        (
            self.operation_version.clone(),
            self.actor.clone(),
            self.key.clone(),
        )
    }
    fn binds(&self, creation: &Self) -> bool {
        self.operation_version == creation.operation_version
            && self.key == creation.key
            && self.actor == creation.actor
    }
    fn into_parts(self) -> (Memory, bool, Option<CreationMemory>, Option<MemoryRevision>) {
        (self.memory, self.tombstone, self.creation, self.revision)
    }
    fn creation_memory(creation: &CreationMemory) -> &Memory {
        &creation.memory
    }
    fn step(revision: &MemoryRevision) -> (&Memory, &Memory, bool) {
        (
            &revision.before,
            &revision.after,
            revision.operation.deleted(),
        )
    }
}

/// Validate already decoded rows of one record without rescanning.
pub(crate) fn assemble<T: ChainRow>(
    found: Vec<T>,
    before: impl Fn() -> Result<(), MemoryStoreError>,
) -> Result<Option<MemoryChain<T::Creation, T::Revision>>, MemoryStoreError> {
    let [attempt, member, binding, after_delete, fork, disagrees] = T::ERRORS;
    if found.is_empty() {
        return Ok(None);
    }
    let mut head = None;
    let mut creation = None;
    let mut revisions = Vec::new();
    let mut attempts = HashSet::new();
    for row in found {
        if row.kind() != "head" && !attempts.insert(row.attempt()) {
            return Err(MemoryStoreError::Invalid(attempt));
        }
        match row.kind() {
            "head" if head.is_none() => head = Some(row),
            "creation" if creation.is_none() => creation = Some(row),
            "revision" => revisions.push(
                row.into_parts()
                    .3
                    .ok_or(MemoryStoreError::IncompleteCorpus)?,
            ),
            _ => return Err(MemoryStoreError::Invalid(member)),
        }
    }
    let (head, audit) = head
        .zip(creation)
        .ok_or(MemoryStoreError::IncompleteCorpus)?;
    if !head.binds(&audit) {
        return Err(MemoryStoreError::Invalid(binding));
    }
    let creation = audit
        .into_parts()
        .2
        .ok_or(MemoryStoreError::IncompleteCorpus)?;
    let mut current = T::creation_memory(&creation);
    let mut deleted = false;
    revisions.sort_by_key(|r| T::step(r).1.revision);
    for event in &revisions {
        before()?;
        let (previous, after, removes) = T::step(event);
        if deleted {
            return Err(MemoryStoreError::Invalid(after_delete));
        }
        if current.revision.checked_add(1) != Some(after.revision) {
            return Err(MemoryStoreError::IncompleteCorpus);
        }
        if previous != current {
            return Err(MemoryStoreError::Invalid(fork));
        }
        current = after;
        deleted = removes;
    }
    let (memory, tombstone, ..) = head.into_parts();
    if &memory != current || tombstone != deleted {
        return Err(MemoryStoreError::Invalid(disagrees));
    }
    Ok(Some(MemoryChain {
        creation,
        current: memory,
        deleted,
        revisions,
    }))
}

/// Live head and creation of one record. A plain get needs no revision rows:
/// the head is the authoritative current state written with every revision.
pub(crate) fn live_head<T: ChainRow>(
    found: Vec<T>,
) -> Result<Option<(Memory, T::Creation)>, MemoryStoreError> {
    let [_, member, binding, ..] = T::ERRORS;
    let (mut head, mut creation) = (None, None);
    for row in found {
        match row.kind() {
            "head" if head.is_none() => head = Some(row),
            "creation" if creation.is_none() => creation = Some(row),
            _ => return Err(MemoryStoreError::Invalid(member)),
        }
    }
    if head.is_none() && creation.is_none() {
        return Ok(None);
    }
    let (head, audit) = head
        .zip(creation)
        .ok_or(MemoryStoreError::IncompleteCorpus)?;
    if !head.binds(&audit) {
        return Err(MemoryStoreError::Invalid(binding));
    }
    let creation = audit
        .into_parts()
        .2
        .ok_or(MemoryStoreError::IncompleteCorpus)?;
    let (memory, tombstone, ..) = head.into_parts();
    Ok((!tombstone).then_some((memory, creation)))
}

/// Filter of the head and creation rows of one record.
pub(crate) fn head_filter(id: MemoryId) -> String {
    format!(
        "record_id = {} AND kind IN ('head', 'creation')",
        native::literal(&id.to_string())
    )
}

pub(super) async fn chain(
    pin: &BranchSnapshot,
    original: &Arc<SnapshotContext>,
    id: MemoryId,
    project_id: ProjectId,
    limits: MemoryStoreReadLimits,
    before: impl Fn() -> Result<(), MemoryStoreError>,
) -> Result<Option<Chain>, MemoryStoreError> {
    let filter = format!("record_id = {}", native::literal(&id.to_string()));
    let found = read::exact_rows(pin, &filter, original, project_id, limits, &before).await?;
    assemble(found, || Ok(original.check()?))
}
impl NativeMemoryStore {
    /// Validate the complete immutable chain, including the final deleted state.
    pub async fn history(
        original: &Arc<SnapshotContext>,
        admission: &ProjectReadAdmission<'_>,
        id: MemoryId,
        limits: MemoryStoreReadLimits,
    ) -> Result<Option<MemoryHistory>, MemoryStoreError> {
        let Some(capture) = native::read_pin(original, admission).await? else {
            native::check_read(original, admission)?;
            return Ok(None);
        };
        let before = || {
            native::check_read(original, admission)?;
            Ok(())
        };
        let project = admission.project()?;
        let project_id = native::project_id(project.scope)?;
        let result = chain(&capture.pin, original, id, project_id, limits, &before)
            .await?
            .map(|c| MemoryHistory {
                creation: c.creation,
                current: c.current,
                deleted: c.deleted,
                revisions: c.revisions,
                generation: native::generation(&capture.pin, project_id, project.version.version()),
            });
        before()?;
        Ok(result)
    }
}
