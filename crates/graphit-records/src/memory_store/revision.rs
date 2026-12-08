use super::{automatic, history, native, read, rows, write, *};
use crate::{corpus::Corpus, reference_projection::LogicalScope};
use graphit_auth::Principal;
use graphit_core::{file_io::SnapshotContext, project_identity::ProjectId};
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) fn validate(
    corpus: Corpus,
    original: &SnapshotContext,
    project_id: ProjectId,
    operation: &MemoryMutation,
    maximum: usize,
) -> Result<(), MemoryStoreError> {
    validate_in_scope(
        corpus,
        original,
        LogicalScope::Project(project_id),
        operation,
        maximum,
    )
}
pub(crate) fn validate_in_scope(
    corpus: Corpus,
    original: &SnapshotContext,
    scope: LogicalScope<'_>,
    operation: &MemoryMutation,
    maximum: usize,
) -> Result<(), MemoryStoreError> {
    original.check()?;
    if corpus != Corpus::Memory
        && !matches!(
            operation,
            MemoryMutation::Update(_) | MemoryMutation::Delete(_)
        )
    {
        return Err(MemoryStoreError::Invalid("Memory-only mutation"));
    }
    if operation.expected() == 0 {
        return Err(MemoryStoreError::Invalid("zero expected revision"));
    }
    let mut bytes = 0;
    nonblank(operation.key())?;
    for text in [operation.key(), operation.reason()] {
        charge(&mut bytes, text.len(), maximum, "mutation input bytes")?;
    }
    charge(&mut bytes, 8, maximum, "mutation input bytes")?;
    match operation {
        MemoryMutation::FoldSurvivor(v) => automatic::validate_survivor(original, v, maximum)?,
        MemoryMutation::FoldDelete(v) => automatic::validate_delete(original, v, maximum)?,
        _ => {}
    }
    if let MemoryMutation::Update(v) = operation {
        let v = &v.change;
        corpus.validate_update(v)?;
        if let Some(extension) = &v.extension {
            let size = serde_json::to_vec(extension)?.len();
            charge(&mut bytes, size, maximum, "mutation input bytes")?;
        }
        if let Some(annotation) = &v.annotation {
            let size = serde_json::to_vec(annotation)?.len();
            charge(&mut bytes, size, maximum, "mutation input bytes")?;
        }
        for text in v
            .title
            .iter()
            .chain(v.body.iter())
            .chain(v.tags.iter().flatten())
        {
            original.check()?;
            nonblank(text)?;
            charge(&mut bytes, text.len(), maximum, "mutation input bytes")?;
        }
        for present in [
            v.classification.is_some(),
            v.mandatory.is_some(),
            v.important.is_some(),
        ] {
            if present {
                charge(&mut bytes, 1, maximum, "mutation input bytes")?;
            }
        }
        if let Some(refs) = &v.references {
            for r in refs {
                original.check()?;
                let scope = match &r.scope {
                    MemoryReferenceScope::Project(p) => p.to_string(),
                    MemoryReferenceScope::User(u) => u.clone(),
                };
                for text in [model::kind(r.target_kind), &scope, &r.id, &r.relation]
                    .into_iter()
                    .chain(r.context.as_deref())
                    .chain(r.field.as_deref())
                {
                    charge(&mut bytes, text.len(), maximum, "mutation input bytes")?;
                }
            }
            write::validate_references_in_scope(original, scope, refs)?;
        }
    }
    original.check()?;
    Ok(())
}

pub(super) fn derive(
    corpus: Corpus,
    original: &SnapshotContext,
    project_id: ProjectId,
    before: &Memory,
    operation: &MemoryMutation,
    actor: &str,
    at: u64,
) -> Result<Memory, MemoryStoreError> {
    derive_in_scope(
        corpus,
        original,
        LogicalScope::Project(project_id),
        before,
        operation,
        actor,
        at,
    )
}
pub(crate) fn derive_in_scope(
    corpus: Corpus,
    original: &SnapshotContext,
    scope: LogicalScope<'_>,
    before: &Memory,
    operation: &MemoryMutation,
    actor: &str,
    at: u64,
) -> Result<Memory, MemoryStoreError> {
    valid_actor(actor)?;
    let mut after = before.clone();
    match operation {
        MemoryMutation::Update(v) => {
            let v = &v.change;
            if let Some(value) = &v.title {
                after.title.clone_from(value);
            }
            if let Some(value) = &v.body {
                after.body.clone_from(value);
            }
            if let Some(value) = v.classification {
                after.attributes.classification = value;
            }
            if let Some(value) = v.mandatory {
                after.attributes.mandatory = value;
            }
            if let Some(value) = v.important {
                after.attributes.important = value;
            }
            if let Some(value) = &v.tags {
                after.tags.clone_from(value);
            }
            if let Some(value) = &v.references {
                after.references = write::validate_references_in_scope(original, scope, value)?;
            }
            if let Some(value) = &v.extension {
                after.extension.clone_from(value);
            }
            if after == *before {
                return Err(MemoryStoreError::NoChange);
            }
            if after.references != before.references {
                after.reference_generation = before
                    .reference_generation
                    .checked_add(1)
                    .ok_or(MemoryStoreError::Invalid("reference generation overflow"))?;
            }
        }
        MemoryMutation::Delete(_)
        | MemoryMutation::AutomaticDelete(_)
        | MemoryMutation::FoldDelete(_) => {
            if matches!(operation, MemoryMutation::AutomaticDelete(_))
                && (before.attributes.important || before.attributes.mandatory)
            {
                return Err(MemoryStoreError::Invalid("protected automatic deletion"));
            }
            if let MemoryMutation::FoldDelete(v) = operation
                && before.id != v.member.id
            {
                return Err(MemoryStoreError::Invalid("fold member identity disagrees"));
            }
            after.references.clear();
            after.reference_generation = before
                .reference_generation
                .checked_add(1)
                .ok_or(MemoryStoreError::Invalid("reference generation overflow"))?;
        }
        MemoryMutation::Promote(_) | MemoryMutation::Demote(_) => {
            let important = matches!(operation, MemoryMutation::Promote(_));
            if after.attributes.important == important {
                return Err(MemoryStoreError::NoChange);
            }
            after.attributes.important = important;
        }
        MemoryMutation::FoldSurvivor(v) => {
            after.attributes = automatic::derive_attributes(original, before, v)?;
            after.body.clone_from(&v.input.body);
            if let Some(title) = &v.input.title {
                after.title.clone_from(title);
            }
        }
    }
    if at < before.updated_at {
        return Err(MemoryStoreError::Invalid("backward Memory clock"));
    }
    after.revision = before
        .revision
        .checked_add(1)
        .ok_or(MemoryStoreError::Invalid("Memory revision overflow"))?;
    after.updated_by = actor.to_owned();
    after.updated_at = at;
    corpus.validate(&after)?;
    original.check()?;
    Ok(after)
}

pub(super) fn validate_event(
    corpus: Corpus,
    original: &SnapshotContext,
    event: &MemoryRevision,
) -> Result<(), MemoryStoreError> {
    validate(
        corpus,
        original,
        event.project_id,
        &event.operation,
        usize::MAX,
    )?;
    rows::valid_memory(corpus, original, event.project_id, &event.before)?;
    rows::valid_memory(corpus, original, event.project_id, &event.after)?;
    if event.operation.expected() != event.before.revision || event.after.revision < 2 {
        return Err(MemoryStoreError::Invalid("revision precondition disagrees"));
    }
    let expected = derive(
        corpus,
        original,
        event.project_id,
        &event.before,
        &event.operation,
        &event.actor,
        event.after.updated_at,
    )?;
    if expected != event.after {
        return Err(MemoryStoreError::Invalid("revision outcome disagrees"));
    }
    Ok(())
}

pub(super) async fn lookup(
    capture: &write::WritePin,
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    id: MemoryId,
    operation: &MemoryMutation,
    limits: MemoryStoreWriteLimits,
) -> Result<Option<MemoryRevision>, MemoryStoreError> {
    let before = || capture.check(original, admission);
    let event = lookup_attempt(
        capture.corpus,
        &capture.pin,
        original,
        admission,
        operation.key(),
        limits,
        before,
    )
    .await?;
    if let Some(event) = &event
        && (event.after.id != id || event.operation != *operation)
    {
        return Err(MemoryStoreError::IdempotencyConflict);
    }
    Ok(event)
}
/// Validate the exact stored event before a caller compares authored input or needs live heads.
pub(super) async fn lookup_attempt(
    corpus: Corpus,
    pin: &graphit_data::lance_branch_store::BranchSnapshot,
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    key: &str,
    limits: MemoryStoreWriteLimits,
    before: impl Fn() -> Result<(), MemoryStoreError>,
) -> Result<Option<MemoryRevision>, MemoryStoreError> {
    let project = admission.project()?;
    let project_id = native::project_id(project.scope)?;
    let actor = write::actor(admission)?;
    let filter = write::attempt_filter(project_id, project.version.version(), &actor, key);
    let members = read::exact_rows(
        corpus,
        pin,
        &filter,
        original,
        project_id,
        limits.read,
        &before,
    )
    .await?;
    if members.is_empty() {
        before()?;
        return Ok(None);
    }
    let row = &members[0];
    let chain = history::chain(
        corpus,
        pin,
        original,
        row.memory.id,
        project_id,
        limits.read,
        &before,
    )
    .await?
    .ok_or(MemoryStoreError::IncompleteCorpus)?;
    if members.len() == 2
        && members
            .iter()
            .all(|r| r.kind == "head" || r.kind == "creation")
    {
        return Err(MemoryStoreError::IdempotencyConflict);
    }
    if members.len() != 1 {
        return Err(MemoryStoreError::Invalid("duplicate mutation attempt"));
    }
    let event = row
        .revision
        .as_ref()
        .ok_or(MemoryStoreError::IdempotencyConflict)?;
    if !chain.revisions.contains(event) {
        return Err(MemoryStoreError::Invalid("mutation observation disagrees"));
    }
    before()?;
    Ok(Some(event.clone()))
}

impl NativeMemoryStore {
    /// Apply the present fields to the current revision. Last write wins; an
    /// unchanged update returns the current Memory without writing.
    pub async fn update(
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        id: MemoryId,
        input: UpdateMemory,
        limits: MemoryStoreWriteLimits,
    ) -> Result<Memory, MemoryStoreError> {
        Self::update_in(Corpus::Memory, original, admission, id, input, limits).await
    }
    pub(crate) async fn update_in(
        corpus: Corpus,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        id: MemoryId,
        input: UpdateMemory,
        limits: MemoryStoreWriteLimits,
    ) -> Result<Memory, MemoryStoreError> {
        mutate(
            corpus,
            original,
            admission,
            id,
            MemoryMutation::Update(MemoryUpdate {
                expected_revision: 0,
                idempotency_key: String::new(),
                reason: String::new(),
                change: input,
            }),
            limits,
            native::WritePolicy::Ordinary,
        )
        .await
    }
    /// Archive the current state and tombstone it.
    pub async fn delete(
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        id: MemoryId,
        limits: MemoryStoreWriteLimits,
    ) -> Result<Memory, MemoryStoreError> {
        Self::delete_in(Corpus::Memory, original, admission, id, limits).await
    }
    pub(crate) async fn delete_in(
        corpus: Corpus,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        id: MemoryId,
        limits: MemoryStoreWriteLimits,
    ) -> Result<Memory, MemoryStoreError> {
        mutate(
            corpus,
            original,
            admission,
            id,
            MemoryMutation::Delete(DeleteMemory::default()),
            limits,
            native::WritePolicy::Ordinary,
        )
        .await
    }
    /// An ordinary update or tombstone that applies only to `expected`, the current revision.
    /// `reason` is recorded with a deletion.
    pub(crate) async fn mutate_expected_in(
        corpus: Corpus,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        id: MemoryId,
        expected: std::num::NonZeroU64,
        change: Option<UpdateMemory>,
        reason: String,
        limits: MemoryStoreWriteLimits,
    ) -> Result<Memory, MemoryStoreError> {
        let operation = match change {
            Some(change) => MemoryMutation::Update(MemoryUpdate {
                expected_revision: expected.get(),
                idempotency_key: String::new(),
                reason,
                change,
            }),
            None => MemoryMutation::Delete(DeleteMemory {
                expected_revision: expected.get(),
                idempotency_key: String::new(),
                reason,
            }),
        };
        mutate(
            corpus,
            original,
            admission,
            id,
            operation,
            limits,
            native::WritePolicy::Ordinary,
        )
        .await
    }
    pub(super) async fn reobserve_mutation_with_policy(
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        id: MemoryId,
        operation: MemoryMutation,
        limits: MemoryStoreWriteLimits,
        policy: native::WritePolicy,
    ) -> Result<Option<MemoryRevision>, MemoryStoreError> {
        let corpus = Corpus::Memory;
        policy.check(corpus, original, admission)?;
        validate(
            corpus,
            original,
            native::project_id(admission.project()?.scope)?,
            &operation,
            limits.max_input_bytes.get(),
        )?;
        let Some(capture) =
            write::acquire_with_policy(corpus, original, admission, false, policy).await?
        else {
            policy.check(corpus, original, admission)?;
            return Ok(None);
        };
        lookup(&capture, original, admission, id, &operation, limits).await
    }
}
pub(super) async fn mutate(
    corpus: Corpus,
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    id: MemoryId,
    mut operation: MemoryMutation,
    limits: MemoryStoreWriteLimits,
    policy: native::WritePolicy,
) -> Result<Memory, MemoryStoreError> {
    policy.check(corpus, original, admission)?;
    let project = admission.project()?;
    let project_id = native::project_id(project.scope)?;
    let ordinary = policy == native::WritePolicy::Ordinary;
    if !ordinary {
        validate(
            corpus,
            original,
            project_id,
            &operation,
            limits.max_input_bytes.get(),
        )?;
    }
    let Some(mut capture) =
        write::acquire_with_policy(corpus, original, admission, false, policy).await?
    else {
        policy.check(corpus, original, admission)?;
        return Err(MemoryStoreError::NotFound);
    };
    // Fenced (Dream) attempts are idempotent and revision-checked; ordinary writes are not.
    if !ordinary
        && let Some(event) = lookup(&capture, original, admission, id, &operation, limits).await?
    {
        return Ok(event.after);
    }
    let before = || {
        capture.check(original, admission)?;
        Ok(())
    };
    let chain = history::chain(
        corpus,
        &capture.pin,
        original,
        id,
        project_id,
        limits.read,
        &before,
    )
    .await?
    .filter(|v| !v.deleted)
    .ok_or(MemoryStoreError::NotFound)?;
    if ordinary {
        // An ordinary write may still name the revision it was derived from.
        let requested = operation.expected();
        operation.fill_attempt(id, chain.current.revision);
        if requested != 0 && requested != chain.current.revision {
            return Err(MemoryStoreError::RevisionConflict {
                expected: requested,
                actual: chain.current.revision,
            });
        }
        validate(
            corpus,
            original,
            project_id,
            &operation,
            limits.max_input_bytes.get(),
        )?;
    }
    if operation.expected() != chain.current.revision {
        return Err(MemoryStoreError::RevisionConflict {
            expected: operation.expected(),
            actual: chain.current.revision,
        });
    }
    if matches!(&operation, MemoryMutation::Promote(_)) && chain.current.attributes.important
        || matches!(&operation, MemoryMutation::Demote(_)) && !chain.current.attributes.important
    {
        before()?;
        return Ok(chain.current);
    }
    let at = u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| MemoryStoreError::Invalid("clock precedes epoch"))?
            .as_millis(),
    )
    .map_err(|_| MemoryStoreError::Invalid("timestamp overflow"))?;
    let actor = write::actor(admission)?;
    let after = match derive(
        corpus,
        original,
        project_id,
        &chain.current,
        &operation,
        &actor,
        at,
    ) {
        Err(MemoryStoreError::NoChange) if ordinary => {
            before()?;
            return Ok(chain.current);
        }
        result => result?,
    };
    let event = MemoryRevision {
        project_id,
        operation_version: project.version.version().to_owned(),
        actor,
        operation,
        before: chain.current,
        after: after.clone(),
    };
    let batch = rows::mutation_batch(corpus, &chain.creation, &event, limits)?;
    before()?;
    capture.pin = capture.pin.clone().materialize().await?;
    let index = super::lexical_index::initialize(&mut capture, original, admission, limits).await?;
    let result = async {
        let before = || capture.check(original, admission);
        before()?;
        let pending = capture
            .pin
            .prepare_merge(vec![batch], vec!["row_key".into()])
            .await?;
        write::publish(pending, before).await
    }
    .await;
    write::committed(
        super::lexical_index::preserve_publication(result, index),
        ordinary,
    )?;
    Ok(after)
}

/// What [`import_chain_in`] does once it has observed the destination chain under the writer.
pub(crate) enum ChainImport {
    /// Publish this whole chain, replacing destination rows with the same keys.
    Write {
        creation: Box<CreationMemory>,
        revisions: Vec<MemoryRevision>,
    },
    /// The destination already holds the wanted state; nothing is written.
    Keep,
}
/// Publish one whole record chain copied from another scope in one commit, under the writer
/// lock. `plan` decides from the destination's current chain (if any) whether to write; every
/// copied event is validated like a stored row before it is encoded.
pub(crate) async fn import_chain_in(
    corpus: Corpus,
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    id: MemoryId,
    limits: MemoryStoreWriteLimits,
    plan: impl FnOnce(Option<&history::Chain>) -> Result<ChainImport, MemoryStoreError>,
) -> Result<Memory, MemoryStoreError> {
    native::check_write(corpus, original, admission)?;
    let project = admission.project()?;
    let project_id = native::project_id(project.scope)?;
    let mut capture = write::acquire(corpus, original, admission, true)
        .await?
        .ok_or(MemoryStoreError::IncompleteCorpus)?;
    let before = || {
        capture.check(original, admission)?;
        Ok(())
    };
    let existing = history::chain(
        corpus,
        &capture.pin,
        original,
        id,
        project_id,
        limits.read,
        &before,
    )
    .await?;
    let (creation, revisions) = match plan(existing.as_ref())? {
        ChainImport::Keep => {
            before()?;
            return existing
                .map(|chain| chain.current)
                .ok_or(MemoryStoreError::NotFound);
        }
        ChainImport::Write {
            creation,
            revisions,
        } => (creation, revisions),
    };
    if creation.memory.id != id || creation.project_id != project_id {
        return Err(MemoryStoreError::Invalid("imported chain identity"));
    }
    rows::valid_memory(corpus, original, project_id, &creation.memory)?;
    let mut current = &creation.memory;
    for event in &revisions {
        if event.project_id != project_id || &event.before != current {
            return Err(MemoryStoreError::Invalid("imported chain continuity"));
        }
        validate_event(corpus, original, event)?;
        current = &event.after;
    }
    let after = current.clone();
    let batch = rows::chain_batch(corpus, &creation, &revisions, limits)?;
    before()?;
    capture.pin = capture.pin.clone().materialize().await?;
    let index = super::lexical_index::initialize(&mut capture, original, admission, limits).await?;
    let result = async {
        let before = || capture.check(original, admission);
        before()?;
        let pending = capture
            .pin
            .prepare_merge(vec![batch], vec!["row_key".into()])
            .await?;
        write::publish(pending, before).await
    }
    .await;
    write::committed(
        super::lexical_index::preserve_publication(result, index),
        true,
    )?;
    Ok(after)
}
