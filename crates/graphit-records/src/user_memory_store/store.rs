use super::{native, rows, *};
use crate::{
    corpus::Corpus,
    memory_store::{self as domain, read, revision, write, *},
    reference_projection::LogicalScope,
};
use arrow_schema::{DataType, Field, Schema};
use futures::TryStreamExt;
use graphit_auth::Principal;
use graphit_core::file_io::SnapshotContext;
use graphit_data::{
    lance_branch_store::{BranchSnapshot, DeltaRecoveryKey, DeltaResolution, JsonFtsIndexMode},
    lance_module_store::StoreError,
};
use std::{
    collections::{HashMap, HashSet},
    num::NonZeroU128,
    sync::Arc,
};

use crate::storage::literal;
fn record_filter(id: MemoryId) -> String {
    format!("record_id = {}", literal(&id.to_string()))
}
fn attempt_filter(owner: &UserMemoryOwner, actor: &str, key: &str) -> String {
    format!(
        "installation_id = {} AND user_issuer = {} AND user_subject = {} AND idempotency_actor = {} AND idempotency_key = {}",
        literal(owner.installation_id.as_str()),
        literal(owner.identity.issuer()),
        literal(owner.identity.subject()),
        literal(actor),
        literal(key)
    )
}
pub(super) async fn scan(
    corpus: Corpus,
    pin: &BranchSnapshot,
    original: &Arc<SnapshotContext>,
    owner: &UserMemoryOwner,
    filter: &str,
    limits: MemoryStoreReadLimits,
    before: impl Fn() -> Result<(), MemoryStoreError>,
) -> Result<read::DecodedRows<rows::Row>, MemoryStoreError> {
    read::scan_decoded(
        pin,
        filter,
        rows::user_schema(corpus).as_ref(),
        original,
        limits,
        before,
        |batch, row| rows::decode(corpus, batch, row, original, owner),
    )
    .await
}
pub(crate) type Chain = domain::history::MemoryChain<UserCreationMemory, UserMemoryRevision>;
pub(crate) use domain::history::assemble;
pub(super) async fn chain(
    corpus: Corpus,
    pin: &BranchSnapshot,
    original: &Arc<SnapshotContext>,
    owner: &UserMemoryOwner,
    id: MemoryId,
    limits: MemoryStoreReadLimits,
    before: impl Fn() -> Result<(), MemoryStoreError>,
) -> Result<Option<Chain>, MemoryStoreError> {
    let found = scan(
        corpus,
        pin,
        original,
        owner,
        &record_filter(id),
        limits,
        &before,
    )
    .await?;
    assemble(found.logical, before)
}
pub(super) async fn chains(
    corpus: Corpus,
    pin: &BranchSnapshot,
    original: &Arc<SnapshotContext>,
    owner: &UserMemoryOwner,
    limits: MemoryStoreReadLimits,
    before: impl Fn() -> Result<(), MemoryStoreError>,
) -> Result<HashMap<MemoryId, Chain>, MemoryStoreError> {
    let found = scan(corpus, pin, original, owner, "true", limits, &before).await?;
    let mut groups: HashMap<MemoryId, Vec<rows::Row>> = HashMap::new();
    for row in found.logical {
        before()?;
        groups.entry(row.memory.id).or_default().push(row);
    }
    let mut result = HashMap::new();
    for (id, group) in groups {
        before()?;
        result.insert(
            id,
            assemble(group, &before)?.ok_or(MemoryStoreError::IncompleteCorpus)?,
        );
    }
    before()?;
    Ok(result)
}
async fn lookup_create(
    corpus: Corpus,
    pin: &BranchSnapshot,
    owner: &UserMemoryOwner,
    actor: &str,
    original: &Arc<SnapshotContext>,
    key: &str,
    input: &CreateMemory,
    limits: MemoryStoreWriteLimits,
    before: impl Fn() -> Result<(), MemoryStoreError>,
) -> Result<Option<Memory>, MemoryStoreError> {
    let found = scan(
        corpus,
        pin,
        original,
        owner,
        &attempt_filter(owner, actor, key),
        limits.read,
        &before,
    )
    .await?;
    if found.logical.is_empty() {
        before()?;
        return Ok(None);
    }
    let c = chain(
        corpus,
        pin,
        original,
        owner,
        found.logical[0].memory.id,
        limits.read,
        &before,
    )
    .await?
    .ok_or(MemoryStoreError::IncompleteCorpus)?;
    if found.logical.len() != 2
        || !found
            .logical
            .iter()
            .all(|r| r.kind == "head" || r.kind == "creation")
    {
        return Err(MemoryStoreError::IdempotencyConflict);
    }
    if c.creation.input != *input || c.creation.actor != actor {
        return Err(MemoryStoreError::IdempotencyConflict);
    }
    if found
        .logical
        .iter()
        .any(|r| r.memory.id != c.creation.memory.id)
    {
        return Err(MemoryStoreError::Invalid(
            "USER creation observation disagrees",
        ));
    }
    before()?;
    Ok(Some(c.creation.memory))
}
pub(super) async fn lookup_mutation(
    capture: &native::WritePin,
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    id: MemoryId,
    operation: &MemoryMutation,
    limits: MemoryStoreWriteLimits,
) -> Result<Option<UserMemoryRevision>, MemoryStoreError> {
    let before = || capture.check(original, admission);
    let actor = native::actor(admission)?;
    let event = lookup_attempt(
        capture.corpus,
        &capture.pin,
        original,
        &capture.owner,
        &actor,
        operation.key(),
        limits,
        &before,
    )
    .await?;
    match event {
        Some(event) if event.after.id == id && event.operation == *operation => Ok(Some(event)),
        Some(_) => Err(MemoryStoreError::IdempotencyConflict),
        None => Ok(None),
    }
}
pub(super) async fn lookup_attempt(
    corpus: Corpus,
    pin: &BranchSnapshot,
    original: &Arc<SnapshotContext>,
    owner: &UserMemoryOwner,
    actor: &str,
    key: &str,
    limits: MemoryStoreWriteLimits,
    before: impl Fn() -> Result<(), MemoryStoreError>,
) -> Result<Option<UserMemoryRevision>, MemoryStoreError> {
    let found = scan(
        corpus,
        pin,
        original,
        owner,
        &attempt_filter(owner, actor, key),
        limits.read,
        &before,
    )
    .await?;
    if found.logical.is_empty() {
        before()?;
        return Ok(None);
    }
    if found.logical.len() != 1 {
        return Err(MemoryStoreError::IdempotencyConflict);
    }
    let row = found
        .logical
        .into_iter()
        .next()
        .ok_or(MemoryStoreError::IncompleteCorpus)?;
    let event = row.revision.ok_or(MemoryStoreError::IdempotencyConflict)?;
    let c = chain(
        corpus,
        pin,
        original,
        owner,
        event.after.id,
        limits.read,
        &before,
    )
    .await?
    .ok_or(MemoryStoreError::IncompleteCorpus)?;
    if !c.revisions.contains(&event) {
        return Err(MemoryStoreError::Invalid(
            "USER mutation observation disagrees",
        ));
    }
    before()?;
    Ok(Some(event))
}
pub(super) async fn publish(
    pending: graphit_data::lance_branch_store::PreparedDelta,
    owner: &UserMemoryOwner,
    before: impl Fn() -> Result<(), MemoryStoreError>,
) -> Result<UserMemoryPublication, MemoryStoreError> {
    let recovery_key = pending.recovery_key().clone();
    before()?;
    let pin = pending.commit().await?;
    let publication = UserMemoryPublication {
        generation: native::generation(&pin, owner),
        recovery_key,
    };
    before().map_err(|cause| MemoryStoreError::UserConfirmed {
        publication: Box::new(publication.clone()),
        cause: Box::new(cause),
    })?;
    Ok(publication)
}
async fn publish_index(
    prepared: graphit_data::lance_branch_store::PreparedIndex,
    owner: &UserMemoryOwner,
    before: impl Fn() -> Result<(), MemoryStoreError>,
) -> Result<(BranchSnapshot, UserMemoryLexicalIndexPublication), MemoryStoreError> {
    let recovery_key = prepared.recovery_key().clone();
    before()?;
    let pin = prepared.commit().await?;
    let publication = UserMemoryLexicalIndexPublication {
        generation: native::generation(&pin, owner),
        recovery_key,
    };
    before().map_err(|cause| MemoryStoreError::UserIndexConfirmed {
        publication: Box::new(publication.clone()),
        cause: Box::new(cause),
    })?;
    Ok((pin, publication))
}

async fn initialize_lexical_index(
    capture: &mut native::WritePin,
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    limits: MemoryStoreWriteLimits,
) -> Result<Option<UserMemoryLexicalIndexPublication>, MemoryStoreError> {
    use graphit_data::lance_branch_store::JsonFtsIndexState;
    let before = || capture.check(original, admission);
    before()?;
    let state = capture.pin.json_fts_index_state("payload").await?;
    before()?;
    match state {
        JsonFtsIndexState::Ready => return Ok(None),
        JsonFtsIndexState::Incompatible => {
            return Err(MemoryStoreError::LexicalIndexUnavailable(state));
        }
        JsonFtsIndexState::Missing => {}
    }
    chains(
        capture.corpus,
        &capture.pin,
        original,
        &capture.owner,
        limits.read,
        &before,
    )
    .await?;
    before()?;
    let prepared = capture
        .pin
        .prepare_json_fts_index(
            "payload",
            capture.corpus.fts_index(),
            JsonFtsIndexMode::Create,
        )
        .await?;
    let (pin, publication) = publish_index(prepared, &capture.owner, before).await?;
    capture.pin = pin;
    Ok(Some(publication))
}

fn preserve_index_publication<T>(
    result: Result<T, MemoryStoreError>,
    publication: Option<UserMemoryLexicalIndexPublication>,
) -> Result<T, MemoryStoreError> {
    result.map_err(|error| {
        let Some(publication) = publication else {
            return error;
        };
        match error {
            MemoryStoreError::UserConfirmed {
                publication: memory,
                cause,
            } => MemoryStoreError::UserConfirmed {
                publication: memory,
                cause: Box::new(MemoryStoreError::UserIndexConfirmed {
                    publication: Box::new(publication),
                    cause,
                }),
            },
            cause => MemoryStoreError::UserIndexConfirmed {
                publication: Box::new(publication),
                cause: Box::new(cause),
            },
        }
    })
}
pub(super) fn now() -> Result<u64, MemoryStoreError> {
    crate::storage::now_millis()
}
fn ordinary(operation: &MemoryMutation) -> Result<(), MemoryStoreError> {
    match operation {
        MemoryMutation::Update(_)
        | MemoryMutation::Delete(_)
        | MemoryMutation::Promote(_)
        | MemoryMutation::Demote(_) => Ok(()),
        _ => Err(MemoryStoreError::WrongAdmission),
    }
}
impl NativeUserMemoryStore {
    pub async fn create(
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        input: CreateMemory,
        limits: MemoryStoreWriteLimits,
    ) -> Result<Memory, MemoryStoreError> {
        create_with_policy(
            Corpus::Memory,
            original,
            admission,
            None,
            input,
            RecordExtension::None,
            limits,
            native::UserWritePolicy::Ordinary,
        )
        .await
    }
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
        )
        .await
    }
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
        mutate(corpus, original, admission, id, operation, limits).await
    }
    pub async fn get(
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        id: MemoryId,
        limits: MemoryStoreReadLimits,
    ) -> Result<Option<UserMemoryDetail>, MemoryStoreError> {
        Self::get_in(Corpus::Memory, original, admission, id, limits).await
    }
    pub(crate) async fn get_in(
        corpus: Corpus,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        id: MemoryId,
        limits: MemoryStoreReadLimits,
    ) -> Result<Option<UserMemoryDetail>, MemoryStoreError> {
        let Some(capture) = native::read_pin(corpus, original, admission).await? else {
            native::check_read(corpus, original, admission)?;
            return Ok(None);
        };
        let before = || {
            native::check_read(corpus, original, admission)?;
            Ok::<_, MemoryStoreError>(())
        };
        let c = chain(
            corpus,
            &capture.pin,
            original,
            &capture.owner,
            id,
            limits,
            &before,
        )
        .await?;
        before()?;
        Ok(c.filter(|c| !c.deleted).map(|c| UserMemoryDetail {
            memory: c.current,
            creation: c.creation,
            generation: native::generation(&capture.pin, &capture.owner),
        }))
    }
    pub async fn history(
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        id: MemoryId,
        limits: MemoryStoreReadLimits,
    ) -> Result<Option<UserMemoryHistory>, MemoryStoreError> {
        Self::history_in(Corpus::Memory, original, admission, id, limits).await
    }
    pub(crate) async fn history_in(
        corpus: Corpus,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        id: MemoryId,
        limits: MemoryStoreReadLimits,
    ) -> Result<Option<UserMemoryHistory>, MemoryStoreError> {
        let Some(capture) = native::read_pin(corpus, original, admission).await? else {
            native::check_read(corpus, original, admission)?;
            return Ok(None);
        };
        let before = || {
            native::check_read(corpus, original, admission)?;
            Ok::<_, MemoryStoreError>(())
        };
        let c = chain(
            corpus,
            &capture.pin,
            original,
            &capture.owner,
            id,
            limits,
            &before,
        )
        .await?;
        before()?;
        Ok(c.map(|c| UserMemoryHistory {
            creation: c.creation,
            current: c.current,
            deleted: c.deleted,
            revisions: c.revisions,
            generation: native::generation(&capture.pin, &capture.owner),
        }))
    }
    pub async fn list(
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        filter: MemoryListFilter,
        limits: MemoryStoreReadLimits,
    ) -> Result<UserMemoryListRead, MemoryStoreError> {
        Self::list_in(Corpus::Memory, original, admission, filter, limits).await
    }
    pub(crate) async fn list_in(
        corpus: Corpus,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        filter: MemoryListFilter,
        limits: MemoryStoreReadLimits,
    ) -> Result<UserMemoryListRead, MemoryStoreError> {
        native::check_read(corpus, original, admission)?;
        if let Some(tag) = &filter.tag {
            domain::nonblank(tag)?;
        }
        let Some(capture) = native::read_pin(corpus, original, admission).await? else {
            native::check_read(corpus, original, admission)?;
            return Ok(UserMemoryListRead::NoCorpus);
        };
        let before = || {
            native::check_read(corpus, original, admission)?;
            Ok::<_, MemoryStoreError>(())
        };
        let found = scan(
            corpus,
            &capture.pin,
            original,
            &capture.owner,
            "kind = 'head' AND superseded = false AND tombstone = false",
            limits,
            &before,
        )
        .await?;
        let mut memories: Vec<_> = found
            .logical
            .into_iter()
            .map(|r| r.memory)
            .filter(|m| filter.matches(m))
            .collect();
        memories.sort_by(|a, b| {
            domain::catalogue::category(a)
                .cmp(&domain::catalogue::category(b))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
                .then_with(|| a.id.cmp(&b.id))
        });
        before()?;
        Ok(UserMemoryListRead::Published {
            generation: native::generation(&capture.pin, &capture.owner),
            memories,
        })
    }
    pub async fn observe_heads(
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        limits: MemoryHeadReadLimits,
    ) -> Result<UserMemoryHeadRead, MemoryStoreError> {
        Self::observe_heads_in(Corpus::Memory, original, admission, limits).await
    }
    pub(crate) async fn observe_heads_in(
        corpus: Corpus,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        limits: MemoryHeadReadLimits,
    ) -> Result<UserMemoryHeadRead, MemoryStoreError> {
        let Some(capture) = native::read_pin(corpus, original, admission).await? else {
            native::check_read(corpus, original, admission)?;
            return Ok(UserMemoryHeadRead::NoCorpus);
        };
        let before = || {
            native::check_read(corpus, original, admission)?;
            Ok::<_, MemoryStoreError>(())
        };
        let names = [
            "record_id",
            "installation_id",
            "user_issuer",
            "user_subject",
            "title",
            "updated_by",
            "updated_at",
        ];
        let expected = Schema::new_with_metadata(
            names
                .into_iter()
                .enumerate()
                .map(|(i, n)| {
                    Field::new(
                        n,
                        if i == 6 {
                            DataType::UInt64
                        } else {
                            DataType::Utf8
                        },
                        false,
                    )
                })
                .collect::<Vec<_>>(),
            rows::user_schema(corpus).metadata().clone(),
        );
        let mut scanner = capture.pin.scan();
        before()?;
        scanner
            .filter("kind = 'head' AND superseded = false AND tombstone = false")
            .map_err(StoreError::from)?;
        scanner.project(&names).map_err(StoreError::from)?;
        scanner.batch_size(limits.batch_rows.get() as usize);
        let mut stream = crate::storage::read(original, scanner.try_into_stream())
            .await?
            .map_err(StoreError::from)?;
        before()?;
        let mut heads = vec![];
        let mut ids = HashSet::new();
        loop {
            before()?;
            let batch = crate::storage::read(original, stream.try_next())
                .await?
                .map_err(StoreError::from)?;
            before()?;
            let Some(batch) = batch else { break };
            domain::rows::validate_schema(&batch, &expected)?;
            for r in 0..batch.num_rows() {
                before()?;

                if domain::rows::text(&batch, 1, r)? != capture.owner.installation_id.as_str()
                    || domain::rows::text(&batch, 2, r)? != capture.owner.identity.issuer()
                    || domain::rows::text(&batch, 3, r)? != capture.owner.identity.subject()
                {
                    return Err(MemoryStoreError::Invalid("foreign USER head owner"));
                }
                let id = domain::rows::text(&batch, 0, r)?.parse()?;
                if !ids.insert(id) {
                    return Err(MemoryStoreError::Invalid("duplicate USER head ID"));
                }
                let title = domain::rows::text(&batch, 4, r)?;
                let actor = domain::rows::text(&batch, 5, r)?;
                domain::nonblank(title)?;
                domain::valid_actor(actor)?;
                heads.push(MemoryActivityHead {
                    id,
                    title: title.into(),
                    updated_by: actor.into(),
                    updated_at: domain::rows::number(&batch, 6, r)?,
                });
            }
        }
        heads.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        before()?;
        Ok(UserMemoryHeadRead::Published {
            generation: native::generation(&capture.pin, &capture.owner),
            heads,
        })
    }
    pub async fn maintain_lexical_index(
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        operation: MemoryLexicalIndexOperation,
        limits: MemoryStoreWriteLimits,
    ) -> Result<UserMemoryLexicalIndexOutcome, MemoryStoreError> {
        Self::maintain_lexical_index_in(Corpus::Memory, original, admission, operation, limits)
            .await
    }
    pub(crate) async fn maintain_lexical_index_in(
        corpus: Corpus,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        operation: MemoryLexicalIndexOperation,
        limits: MemoryStoreWriteLimits,
    ) -> Result<UserMemoryLexicalIndexOutcome, MemoryStoreError> {
        use graphit_data::lance_branch_store::JsonFtsIndexState;
        let Some(capture) = native::acquire(corpus, original, admission, false).await? else {
            native::check_write(corpus, original, admission)?;
            return Ok(UserMemoryLexicalIndexOutcome::NoCorpus);
        };
        let before = || capture.check(original, admission);
        before()?;
        let state = capture.pin.json_fts_index_state("payload").await?;
        before()?;
        let mode = match (operation, state) {
            (MemoryLexicalIndexOperation::Ensure, JsonFtsIndexState::Ready) => {
                return Ok(UserMemoryLexicalIndexOutcome::Ready(native::generation(
                    &capture.pin,
                    &capture.owner,
                )));
            }
            (MemoryLexicalIndexOperation::Ensure, JsonFtsIndexState::Missing) => {
                JsonFtsIndexMode::Create
            }
            (MemoryLexicalIndexOperation::Refresh, JsonFtsIndexState::Ready) => {
                JsonFtsIndexMode::Replace
            }
            (_, state) => return Err(MemoryStoreError::LexicalIndexUnavailable(state)),
        };
        chains(
            corpus,
            &capture.pin,
            original,
            &capture.owner,
            limits.read,
            &before,
        )
        .await?;
        before()?;
        let prepared = capture
            .pin
            .prepare_json_fts_index("payload", corpus.fts_index(), mode)
            .await?;
        let (_, publication) = publish_index(prepared, &capture.owner, before).await?;
        Ok(UserMemoryLexicalIndexOutcome::Published(publication))
    }
    pub async fn resolve_lexical_index(
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        key: &DeltaRecoveryKey,
    ) -> Result<DeltaResolution, MemoryStoreError> {
        Self::resolve_lexical_index_in(Corpus::Memory, original, admission, key).await
    }
    pub(crate) async fn resolve_lexical_index_in(
        corpus: Corpus,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        key: &DeltaRecoveryKey,
    ) -> Result<DeltaResolution, MemoryStoreError> {
        native::check_write(corpus, original, admission)?;
        let corpus_uri = match native::storage(corpus, admission).await? {
            Some(storage) => storage.uri,
            None => native::uri(corpus, admission.user()?)?,
        };
        if key.corpus_uri() != corpus_uri || key.physical_branch().is_some() {
            return Err(graphit_data::lance_branch_store::BranchError::RecoveryBinding.into());
        }
        let Some(capture) = native::acquire(corpus, original, admission, false).await? else {
            native::check_write(corpus, original, admission)?;
            return Ok(DeltaResolution::Unresolved);
        };
        capture.check(original, admission)?;
        let result = capture.pin.resolve(key).await?;
        capture.check(original, admission)?;
        Ok(result)
    }
}
async fn mutate(
    corpus: Corpus,
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    id: MemoryId,
    operation: MemoryMutation,
    limits: MemoryStoreWriteLimits,
) -> Result<Memory, MemoryStoreError> {
    mutate_with_policy(
        corpus,
        original,
        admission,
        id,
        operation,
        limits,
        native::UserWritePolicy::Ordinary,
    )
    .await
}
pub(super) async fn mutate_with_policy(
    corpus: Corpus,
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    id: MemoryId,
    mut operation: MemoryMutation,
    limits: MemoryStoreWriteLimits,
    policy: native::UserWritePolicy,
) -> Result<Memory, MemoryStoreError> {
    policy.check_user(corpus, original, admission)?;
    ordinary(&operation)?;
    let owner = native::owner(admission.user()?)?;
    let sid = UserMemoryScopeId::from_owner(&owner)?;
    let scope = LogicalScope::User(sid.as_str());
    let plain = policy == native::UserWritePolicy::Ordinary;
    if !plain {
        revision::validate_in_scope(
            corpus,
            original,
            scope,
            &operation,
            limits.max_input_bytes.get(),
        )?;
    }
    let mut capture =
        native::acquire_with_check(corpus, original, admission, false, policy, || Ok(()))
            .await?
            .ok_or(MemoryStoreError::NotFound)?;
    // Fenced (Dream) attempts are idempotent and revision-checked; ordinary writes are not.
    if !plain
        && let Some(event) =
            lookup_mutation(&capture, original, admission, id, &operation, limits).await?
    {
        return Ok(event.after);
    }
    let before = || capture.check(original, admission);
    let c = chain(
        corpus,
        &capture.pin,
        original,
        &owner,
        id,
        limits.read,
        &before,
    )
    .await?
    .filter(|c| !c.deleted)
    .ok_or(MemoryStoreError::NotFound)?;
    if plain {
        // An ordinary write may still name the revision it was derived from.
        let requested = operation.expected();
        operation.fill_attempt(id, c.current.revision);
        if requested != 0 && requested != c.current.revision {
            return Err(MemoryStoreError::RevisionConflict {
                expected: requested,
                actual: c.current.revision,
            });
        }
        revision::validate_in_scope(
            corpus,
            original,
            scope,
            &operation,
            limits.max_input_bytes.get(),
        )?;
    }
    if operation.expected() != c.current.revision {
        return Err(MemoryStoreError::RevisionConflict {
            expected: operation.expected(),
            actual: c.current.revision,
        });
    }
    if matches!(&operation, MemoryMutation::Promote(_)) && c.current.attributes.important
        || matches!(&operation, MemoryMutation::Demote(_)) && !c.current.attributes.important
    {
        before()?;
        return Ok(c.current);
    }
    let after = match revision::derive_in_scope(
        corpus,
        original,
        scope,
        &c.current,
        &operation,
        &native::actor(admission)?,
        now()?,
    ) {
        Err(MemoryStoreError::NoChange) if plain => {
            before()?;
            return Ok(c.current);
        }
        result => result?,
    };
    let event = UserMemoryRevision {
        owner,
        actor: native::actor(admission)?,
        operation,
        before: c.current,
        after: after.clone(),
    };
    let batch = rows::mutation_batch(corpus, &c.creation, &event, limits)?;
    before()?;
    let index = initialize_lexical_index(&mut capture, original, admission, limits).await?;
    let result = async {
        let before = || capture.check(original, admission);
        before()?;
        let pending = capture
            .pin
            .prepare_merge(vec![batch], vec!["row_key".into()])
            .await?;
        publish(pending, &capture.owner, before).await
    }
    .await;
    committed(preserve_index_publication(result, index), plain)?;
    Ok(after)
}
/// Ordinary writes that committed before a later check failed are reported as done.
fn committed<T>(result: Result<T, MemoryStoreError>, plain: bool) -> Result<(), MemoryStoreError> {
    match result {
        Ok(_) => Ok(()),
        Err(MemoryStoreError::UserConfirmed { .. }) if plain => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
#[path = "../../tests/user_memory_store/publication.rs"]
mod publication_tests;

/// `key` is an explicit attempt key (Dream's fenced attempts, Answer captures); a repeated
/// attempt returns the original record. `extension` is the corpus head of the new record.
pub(crate) async fn create_with_policy(
    corpus: Corpus,
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    key: Option<String>,
    input: CreateMemory,
    extension: RecordExtension,
    limits: MemoryStoreWriteLimits,
    policy: native::UserWritePolicy,
) -> Result<Memory, MemoryStoreError> {
    policy.check_user(corpus, original, admission)?;
    write::input_budget(original, &input, limits.max_input_bytes.get())?;
    if let Some(key) = &key {
        domain::nonblank(key)?;
    }
    let owner = native::owner(admission.user()?)?;
    let scope_id = UserMemoryScopeId::from_owner(&owner)?;
    let references =
        write::validate_input_in_scope(original, LogicalScope::User(scope_id.as_str()), &input)?;
    let mut capture =
        native::acquire_with_check(corpus, original, admission, true, policy, || Ok(()))
            .await?
            .ok_or(MemoryStoreError::IncompleteCorpus)?;
    if let Some(key) = &key
        && let Some(existing) = lookup_create(
            corpus,
            &capture.pin,
            &capture.owner,
            &native::actor(admission)?,
            original,
            key,
            &input,
            limits,
            || capture.check(original, admission),
        )
        .await?
    {
        return Ok(existing);
    }
    let id = MemoryId::new(
        NonZeroU128::new(ulid::Ulid::generate().into())
            .ok_or(MemoryStoreError::Invalid("generated USER Memory ID"))?,
    );
    let before = || capture.check(original, admission);
    if scan(
        corpus,
        &capture.pin,
        original,
        &owner,
        &record_filter(id),
        limits.read,
        &before,
    )
    .await?
    .has_rows
    {
        return Err(MemoryStoreError::Invalid("USER Memory ID collision"));
    }
    let at = now()?;
    let actor = native::actor(admission)?;
    let memory = Memory {
        id,
        revision: 1,
        title: input.title.clone(),
        body: input.body.clone(),
        attributes: input.attributes,
        tags: input.tags.clone(),
        references,
        reference_generation: 1,
        created_by: actor.clone(),
        updated_by: actor.clone(),
        created_at: at,
        updated_at: at,
        extension,
    };
    corpus.validate(&memory)?;
    let event = UserCreationMemory {
        owner,
        actor,
        idempotency_key: key.clone().unwrap_or_else(|| id.to_string()),
        input,
        memory: memory.clone(),
    };
    let batch = rows::creation_batch(corpus, &event, limits)?;
    before()?;
    let index = initialize_lexical_index(&mut capture, original, admission, limits).await?;
    let result = async {
        let before = || capture.check(original, admission);
        before()?;
        let pending = capture
            .pin
            .prepare_merge(vec![batch], vec!["row_key".into()])
            .await?;
        publish(pending, &capture.owner, before).await
    }
    .await;
    committed(preserve_index_publication(result, index), key.is_none())?;
    Ok(memory)
}

pub(super) async fn reobserve_create_with_policy(
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    key: &str,
    input: CreateMemory,
    limits: MemoryStoreWriteLimits,
    policy: native::UserWritePolicy,
) -> Result<MemoryCreateObservation, MemoryStoreError> {
    let corpus = Corpus::Memory;
    policy.check_user(corpus, original, admission)?;
    write::input_budget(original, &input, limits.max_input_bytes.get())?;
    let owner = native::owner(admission.user()?)?;
    let sid = UserMemoryScopeId::from_owner(&owner)?;
    write::validate_input_in_scope(original, LogicalScope::User(sid.as_str()), &input)?;
    let Some(capture) = native::read_write_pin(corpus, original, admission, policy).await? else {
        policy.check_user(corpus, original, admission)?;
        return Ok(MemoryCreateObservation::Unresolved);
    };
    Ok(
        match lookup_create(
            corpus,
            &capture.pin,
            &capture.owner,
            &native::actor(admission)?,
            original,
            key,
            &input,
            limits,
            || {
                policy.check_user(corpus, original, admission)?;
                original.check()?;
                Ok(())
            },
        )
        .await?
        {
            Some(m) => MemoryCreateObservation::Found(m),
            None => MemoryCreateObservation::Unresolved,
        },
    )
}
impl domain::history::ChainRow for rows::Row {
    type Creation = UserCreationMemory;
    type Revision = UserMemoryRevision;
    const ERRORS: [&'static str; 6] = [
        "duplicate USER chain attempt",
        "duplicate USER chain member",
        "USER creation binding disagrees",
        "USER revision after deletion",
        "USER history fork",
        "USER current/history disagrees",
    ];
    fn kind(&self) -> &str {
        &self.kind
    }
    fn attempt(&self) -> (String, String, String) {
        (String::new(), self.actor.clone(), self.key.clone())
    }
    fn binds(&self, creation: &Self) -> bool {
        self.key == creation.key && self.actor == creation.actor
    }
    fn into_parts(
        self,
    ) -> (
        Memory,
        bool,
        Option<UserCreationMemory>,
        Option<UserMemoryRevision>,
    ) {
        (self.memory, self.tombstone, self.creation, self.revision)
    }
    fn creation_memory(creation: &UserCreationMemory) -> &Memory {
        &creation.memory
    }
    fn step(revision: &UserMemoryRevision) -> (&Memory, &Memory, bool) {
        (
            &revision.before,
            &revision.after,
            revision.operation.deleted(),
        )
    }
}

/// What [`import_chain_in`] does once it has observed the destination chain under the writer.
pub(crate) enum UserChainImport {
    /// Publish this whole chain, replacing destination rows with the same keys.
    Write {
        creation: Box<UserCreationMemory>,
        revisions: Vec<UserMemoryRevision>,
    },
    /// The destination already holds the wanted state; nothing is written.
    Keep,
}
/// Publish one whole record chain copied from another scope into the caller's USER corpus in
/// one commit, under the writer lock. `plan` decides from the destination's current chain (if
/// any) whether to write; every copied event is validated like a stored row.
pub(crate) async fn import_chain_in(
    corpus: Corpus,
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    id: MemoryId,
    limits: MemoryStoreWriteLimits,
    plan: impl FnOnce(&UserMemoryOwner, Option<&Chain>) -> Result<UserChainImport, MemoryStoreError>,
) -> Result<Memory, MemoryStoreError> {
    native::check_write(corpus, original, admission)?;
    let owner = native::owner(admission.user()?)?;
    let sid = UserMemoryScopeId::from_owner(&owner)?;
    let scope = LogicalScope::User(sid.as_str());
    let mut capture = native::acquire(corpus, original, admission, true)
        .await?
        .ok_or(MemoryStoreError::IncompleteCorpus)?;
    let before = || capture.check(original, admission);
    let existing = chain(
        corpus,
        &capture.pin,
        original,
        &owner,
        id,
        limits.read,
        &before,
    )
    .await?;
    let (creation, revisions) = match plan(&owner, existing.as_ref())? {
        UserChainImport::Keep => {
            before()?;
            return existing
                .map(|c| c.current)
                .ok_or(MemoryStoreError::NotFound);
        }
        UserChainImport::Write {
            creation,
            revisions,
        } => (creation, revisions),
    };
    if creation.memory.id != id || creation.owner != owner {
        return Err(MemoryStoreError::Invalid("imported USER chain identity"));
    }
    shared_valid(corpus, original, scope, &creation.memory)?;
    let mut current = &creation.memory;
    for event in &revisions {
        if event.owner != owner || &event.before != current {
            return Err(MemoryStoreError::Invalid("imported USER chain continuity"));
        }
        revision::validate_in_scope(corpus, original, scope, &event.operation, usize::MAX)?;
        shared_valid(corpus, original, scope, &event.after)?;
        if event.operation.expected() != event.before.revision
            || revision::derive_in_scope(
                corpus,
                original,
                scope,
                &event.before,
                &event.operation,
                &event.actor,
                event.after.updated_at,
            )? != event.after
        {
            return Err(MemoryStoreError::Invalid("imported USER revision outcome"));
        }
        current = &event.after;
    }
    let after = current.clone();
    let batch = rows::chain_batch(corpus, &creation, &revisions, limits)?;
    before()?;
    let index = initialize_lexical_index(&mut capture, original, admission, limits).await?;
    let result = async {
        let before = || capture.check(original, admission);
        before()?;
        let pending = capture
            .pin
            .prepare_merge(vec![batch], vec!["row_key".into()])
            .await?;
        publish(pending, &capture.owner, before).await
    }
    .await;
    committed(preserve_index_publication(result, index), true)?;
    Ok(after)
}
fn shared_valid(
    corpus: Corpus,
    original: &SnapshotContext,
    scope: LogicalScope<'_>,
    memory: &Memory,
) -> Result<(), MemoryStoreError> {
    domain::rows::valid_memory_in_scope(corpus, original, scope, memory)
}
/// Every chain of the caller's USER corpus, including deleted ones, from one pin.
pub(crate) async fn all_chains_in(
    corpus: Corpus,
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    limits: MemoryStoreReadLimits,
) -> Result<Option<(UserMemoryGeneration, HashMap<MemoryId, Chain>)>, MemoryStoreError> {
    let Some(capture) = native::read_pin(corpus, original, admission).await? else {
        native::check_read(corpus, original, admission)?;
        return Ok(None);
    };
    let before = || {
        native::check_read(corpus, original, admission)?;
        Ok::<_, MemoryStoreError>(())
    };
    let found = chains(
        corpus,
        &capture.pin,
        original,
        &capture.owner,
        limits,
        &before,
    )
    .await?;
    before()?;
    Ok(Some((
        native::generation(&capture.pin, &capture.owner),
        found,
    )))
}
