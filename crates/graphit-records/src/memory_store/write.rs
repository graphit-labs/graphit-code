use super::{model::kind, native, read, rows, *};
use crate::corpus::Corpus;
use crate::reference_projection::{
    AuthoredReferenceEntry, AuthoredReferenceUpdate, AuthoredReferencesField, LogicalScope,
    ReferenceCandidate, SourceNamespace, project_authored_references,
};
use graphit_auth::Principal;
use graphit_core::{file_io::SnapshotContext, file_lock::FileLock, project_identity::ProjectId};
use graphit_data::lance_branch_store::{BranchSnapshot, LanceBranchStore};
use std::{
    num::NonZeroU128,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) fn validate_references(
    original: &SnapshotContext,
    project: ProjectId,
    refs: &[MemoryReference],
) -> Result<Vec<MemoryReference>, MemoryStoreError> {
    validate_references_in_scope(original, LogicalScope::Project(project), refs)
}
pub(crate) fn validate_references_in_scope(
    original: &SnapshotContext,
    scope: LogicalScope<'_>,
    refs: &[MemoryReference],
) -> Result<Vec<MemoryReference>, MemoryStoreError> {
    let scope_ids: Vec<String> = refs
        .iter()
        .map(|r| match &r.scope {
            MemoryReferenceScope::Project(p) => p.to_string(),
            MemoryReferenceScope::User(u) => u.clone(),
        })
        .collect();
    let candidates: Vec<_> = refs
        .iter()
        .zip(&scope_ids)
        .map(|(r, scope_id)| {
            AuthoredReferenceEntry::Tuple(ReferenceCandidate {
                target_type: kind(r.target_kind),
                id: &r.id,
                scope: Some(match r.scope {
                    MemoryReferenceScope::Project(_) => "project",
                    MemoryReferenceScope::User(_) => "user",
                }),
                scope_id: Some(scope_id),
                context: r.context.as_deref(),
                relation: &r.relation,
                field: r.field.as_deref(),
            })
        })
        .collect();
    project(original, scope, &candidates)
}
/// Resolve references as agents author them against the writer's own scope: its selected
/// project, or its USER namespace when `user`. Omitted `target.scope` means that scope.
pub fn resolve_authored_references(
    original: &SnapshotContext,
    admission: &Principal,
    user: bool,
    refs: &[AuthoredReference],
) -> Result<Vec<MemoryReference>, MemoryStoreError> {
    let user_scope;
    let scope = if user {
        let owner = crate::user_memory_store::owner(admission.user()?)?;
        user_scope = crate::user_memory_store::UserMemoryScopeId::from_owner(&owner)?;
        LogicalScope::User(user_scope.as_str())
    } else {
        LogicalScope::Project(native::project_id(admission.project()?.scope)?)
    };
    let candidates: Vec<_> = refs
        .iter()
        .map(|r| {
            AuthoredReferenceEntry::Tuple(ReferenceCandidate {
                target_type: &r.target.kind,
                id: &r.target.id,
                scope: r.target.scope.as_deref(),
                scope_id: r.target.scope_id.as_deref(),
                context: r.target.context.as_deref(),
                relation: &r.relation,
                field: r.field.as_deref(),
            })
        })
        .collect();
    project(original, scope, &candidates)
}
fn project(
    original: &SnapshotContext,
    scope: LogicalScope<'_>,
    candidates: &[AuthoredReferenceEntry<'_>],
) -> Result<Vec<MemoryReference>, MemoryStoreError> {
    let AuthoredReferenceUpdate::Replace(projected) = project_authored_references(
        original,
        SourceNamespace {
            scope,
            context: None,
        },
        AuthoredReferencesField::Sequence(candidates),
    )?
    else {
        return Err(MemoryStoreError::Invalid("reference projection"));
    };
    Ok(projected
        .into_iter()
        .map(|r| MemoryReference {
            target_kind: r.target_kind,
            scope: match r.scope {
                LogicalScope::Project(p) => MemoryReferenceScope::Project(p),
                LogicalScope::User(u) => MemoryReferenceScope::User(u.to_owned()),
            },
            id: r.id.to_owned(),
            context: r.context.map(str::to_owned),
            relation: r.relation.to_owned(),
            field: r.field.map(str::to_owned),
        })
        .collect())
}
pub(super) fn validate_input(
    original: &SnapshotContext,
    project: ProjectId,
    input: &CreateMemory,
) -> Result<Vec<MemoryReference>, MemoryStoreError> {
    validate_input_in_scope(original, LogicalScope::Project(project), input)
}
pub(crate) fn validate_input_in_scope(
    original: &SnapshotContext,
    scope: LogicalScope<'_>,
    input: &CreateMemory,
) -> Result<Vec<MemoryReference>, MemoryStoreError> {
    original.check()?;
    for text in [&input.title, &input.body] {
        nonblank(text)?;
    }
    for tag in &input.tags {
        original.check()?;
        nonblank(tag)?;
    }
    match &input.references {
        None => Ok(Vec::new()),
        Some(refs) => validate_references_in_scope(original, scope, refs),
    }
}
pub(crate) fn input_budget(
    original: &SnapshotContext,
    input: &CreateMemory,
    maximum: usize,
) -> Result<(), MemoryStoreError> {
    let mut total = 0;
    for text in [&input.title, &input.body]
        .into_iter()
        .chain(input.tags.iter())
    {
        original.check()?;
        charge(&mut total, text.len(), maximum, "authored input bytes")?;
    }
    if let Some(refs) = &input.references {
        for r in refs {
            original.check()?;
            let project_scope;
            let scope = match &r.scope {
                MemoryReferenceScope::Project(p) => {
                    project_scope = p.to_string();
                    project_scope.as_str()
                }
                MemoryReferenceScope::User(u) => u.as_str(),
            };
            for text in [kind(r.target_kind), scope, &r.id, &r.relation]
                .into_iter()
                .chain(r.context.as_deref())
                .chain(r.field.as_deref())
            {
                charge(&mut total, text.len(), maximum, "authored input bytes")?;
            }
        }
    }
    original.check()?;
    Ok(())
}
pub(super) fn actor(admission: &Principal) -> Result<String, MemoryStoreError> {
    Ok(admission.actor().identifier().to_string())
}
pub(super) struct WritePin {
    pub corpus: Corpus,
    pub pin: BranchSnapshot,
    pub storage: crate::storage::StorageBinding,
    _lock: Option<FileLock>,
    policy: native::WritePolicy,
}
impl WritePin {
    pub fn check(
        &self,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
    ) -> Result<(), MemoryStoreError> {
        self.policy.check(self.corpus, original, admission)?;
        Ok(())
    }
}
pub(super) async fn acquire(
    corpus: Corpus,
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    create: bool,
) -> Result<Option<WritePin>, MemoryStoreError> {
    acquire_with_policy(
        corpus,
        original,
        admission,
        create,
        native::WritePolicy::Ordinary,
    )
    .await
}
pub(super) async fn acquire_with_policy(
    corpus: Corpus,
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    create: bool,
    policy: native::WritePolicy,
) -> Result<Option<WritePin>, MemoryStoreError> {
    acquire_with_check(corpus, original, admission, create, policy, || Ok(())).await
}
pub(super) async fn acquire_with_check(
    corpus: Corpus,
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    create: bool,
    policy: native::WritePolicy,
    paired: impl Fn() -> Result<(), MemoryStoreError>,
) -> Result<Option<WritePin>, MemoryStoreError> {
    policy.check(corpus, original, admission)?;
    paired()?;
    let project = admission.project()?;
    let selected = native::selection(
        corpus,
        native::storage(corpus, admission).await?,
        project.scope,
    )?;
    acquire_selected_with_check(
        corpus, original, admission, create, policy, paired, selected,
    )
    .await
}
pub(super) async fn acquire_selected(
    corpus: Corpus,
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    selected: native::Selection,
) -> Result<Option<WritePin>, MemoryStoreError> {
    acquire_selected_with_check(
        corpus,
        original,
        admission,
        false,
        native::WritePolicy::Ordinary,
        || Ok(()),
        selected,
    )
    .await
}
async fn acquire_selected_with_check(
    corpus: Corpus,
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    create: bool,
    policy: native::WritePolicy,
    paired: impl Fn() -> Result<(), MemoryStoreError>,
    selected: native::Selection,
) -> Result<Option<WritePin>, MemoryStoreError> {
    let check = || {
        policy.check(corpus, original, admission)?;
        paired()
    };
    check()?;
    let project = admission.project()?;
    let (path, uri) = match selected {
        native::Selection::Remote(storage) => {
            check()?;
            storage.check()?;
            let opened =
                crate::storage::open_remote(original, &storage, rows::schema(corpus), create).await;
            check()?;
            let Some(store) = opened? else {
                check()?;
                return Ok(None);
            };
            let branch = project.version.lance_branch();
            let pin = crate::storage::read(
                original,
                store.capture_target((!branch.is_empty()).then_some(branch.as_str())),
            )
            .await??;
            check()?;
            let pin = if create {
                pin.materialize().await?
            } else {
                pin
            };
            check()?;
            storage.check()?;
            return Ok(Some(WritePin {
                corpus,
                pin,
                storage: crate::storage::StorageBinding::Remote(storage),
                _lock: None,
                policy,
            }));
        }
        native::Selection::Local { path, uri } => (path, uri),
    };
    if !create && !graphit_core::local_files::directory_exists(&path)? {
        check()?;
        return Ok(None);
    }
    let lock_path = path.clone();
    let request = Arc::clone(original);
    let lock = tokio::task::spawn_blocking(move || {
        crate::storage::local_writer_lock(&request, &lock_path)
    })
    .await
    .map_err(MemoryStoreError::WriterAcquisition)??;
    check()?;
    if !graphit_core::local_files::directory_exists(&path)? {
        if !create {
            return Ok(None);
        }
        check()?;
        std::fs::create_dir_all(
            path.parent()
                .ok_or(MemoryStoreError::Invalid("corpus parent"))?,
        )?;
        check()?;
        birth(corpus, &uri, original, admission, policy).await?;
    }
    let before = || {
        check()?;
        original.check()?;
        Ok::<_, MemoryStoreError>(())
    };
    before()?;
    let store = LanceBranchStore::open(&uri, rows::schema(corpus), None).await?;
    before()?;
    let branch = project.version.lance_branch();
    let pin = crate::storage::read(
        original,
        store.capture_target((!branch.is_empty()).then_some(branch.as_str())),
    )
    .await??;
    before()?;
    let pin = if create {
        let pin = pin.materialize().await?;
        before()?;
        pin
    } else {
        pin
    };
    before()?;
    Ok(Some(WritePin {
        corpus,
        pin,
        storage: crate::storage::StorageBinding::Local,
        _lock: Some(lock),
        policy,
    }))
}
async fn birth(
    corpus: Corpus,
    uri: &str,
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    policy: native::WritePolicy,
) -> Result<(), MemoryStoreError> {
    use graphit_data::lance_module_store::LanceModuleStore;
    policy.check(corpus, original, admission)?;
    LanceModuleStore::create(
        uri,
        rows::schema(corpus),
        vec![arrow_array::RecordBatch::new_empty(rows::schema(corpus))],
    )
    .await?;
    policy.check(corpus, original, admission)?;
    Ok(())
}
pub(super) fn attempt_filter(
    project_id: ProjectId,
    version: &str,
    actor: &str,
    key: &str,
) -> String {
    format!(
        "project_id = {} AND operation_version = {} AND idempotency_actor = {} AND idempotency_key = {}",
        native::literal(&project_id.to_string()),
        native::literal(version),
        native::literal(actor),
        native::literal(key)
    )
}
async fn lookup(
    capture: &WritePin,
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    key: &str,
    input: &CreateMemory,
    limits: MemoryStoreWriteLimits,
) -> Result<Option<Memory>, MemoryStoreError> {
    let project = admission.project()?;
    let project_id = native::project_id(project.scope)?;
    let actor = actor(admission)?;
    let before = || {
        capture.check(original, admission)?;
        Ok::<_, MemoryStoreError>(())
    };
    // A surviving head must not conceal a missing or corrupt creation event.
    let filter = attempt_filter(project_id, project.version.version(), &actor, key);
    let members = read::exact_rows(
        capture.corpus,
        &capture.pin,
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
    let chain = super::history::chain(
        capture.corpus,
        &capture.pin,
        original,
        members[0].memory.id,
        project_id,
        limits.read,
        &before,
    )
    .await?
    .ok_or(MemoryStoreError::IncompleteCorpus)?;
    if members.len() == 1 && members[0].revision.is_some() {
        return Err(MemoryStoreError::IdempotencyConflict);
    }
    if members.len() != 2
        || !members.iter().any(|r| r.kind == "head")
        || !members.iter().any(|r| r.kind == "creation")
    {
        return Err(MemoryStoreError::IncompleteCorpus);
    }
    let event = chain.creation;
    if event.input != *input {
        return Err(MemoryStoreError::IdempotencyConflict);
    }
    if members.iter().any(|row| row.memory.id != event.memory.id) {
        return Err(MemoryStoreError::Invalid("creation observation disagrees"));
    }
    before()?;
    Ok(Some(event.memory))
}
impl NativeMemoryStore {
    /// Publish one current record and its immutable initial audit/reference marker.
    pub async fn create(
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        input: CreateMemory,
        limits: MemoryStoreWriteLimits,
    ) -> Result<Memory, MemoryStoreError> {
        Self::create_with_policy(
            Corpus::Memory,
            original,
            admission,
            None,
            input,
            RecordExtension::None,
            limits,
            native::WritePolicy::Ordinary,
        )
        .await
    }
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
        policy: native::WritePolicy,
    ) -> Result<Memory, MemoryStoreError> {
        policy.check(corpus, original, admission)?;
        let project = admission.project()?;
        let project_id = native::project_id(project.scope)?;
        input_budget(original, &input, limits.max_input_bytes.get())?;
        if let Some(key) = &key {
            nonblank(key)?;
        }
        let references = validate_input(original, project_id, &input)?;
        policy.check(corpus, original, admission)?;
        let mut capture = acquire_with_policy(corpus, original, admission, true, policy)
            .await?
            .ok_or(MemoryStoreError::IncompleteCorpus)?;
        if let Some(key) = &key
            && let Some(existing) =
                lookup(&capture, original, admission, key, &input, limits).await?
        {
            return Ok(existing);
        }
        let id = MemoryId::new(
            NonZeroU128::new(ulid::Ulid::generate().into())
                .ok_or(MemoryStoreError::Invalid("generated Memory ID"))?,
        );
        let before = || {
            capture.check(original, admission)?;
            Ok::<_, MemoryStoreError>(())
        };
        // Count physical rows before logical dispatch; a derived row also reserves the ID.
        read::ensure_id_available(
            corpus,
            &capture.pin,
            id,
            original,
            project_id,
            limits.read,
            &before,
        )
        .await?;
        let at = u64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| MemoryStoreError::Invalid("clock precedes epoch"))?
                .as_millis(),
        )
        .map_err(|_| MemoryStoreError::Invalid("timestamp overflow"))?;
        let actor = actor(admission)?;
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
        let event = CreationMemory {
            project_id,
            operation_version: project.version.version().to_owned(),
            actor,
            idempotency_key: key.unwrap_or_else(|| id.to_string()),
            input,
            memory: memory.clone(),
        };
        let batch = rows::batch(corpus, &event, limits)?;
        before()?;
        let index =
            super::lexical_index::initialize(&mut capture, original, admission, limits).await?;
        let result = async {
            let before = || capture.check(original, admission);
            before()?;
            let pending = capture
                .pin
                .prepare_merge(vec![batch], vec!["row_key".into()])
                .await?;
            publish(pending, before).await
        }
        .await;
        committed(
            super::lexical_index::preserve_publication(result, index),
            policy == native::WritePolicy::Ordinary,
        )?;
        Ok(memory)
    }
    /// Reobserve a fenced attempt (actor/version/key) with fresh authority, without any SDK write.
    pub(super) async fn reobserve_create_with_policy(
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        key: &str,
        input: CreateMemory,
        limits: MemoryStoreWriteLimits,
        policy: native::WritePolicy,
    ) -> Result<MemoryCreateObservation, MemoryStoreError> {
        let corpus = Corpus::Memory;
        policy.check(corpus, original, admission)?;
        input_budget(original, &input, limits.max_input_bytes.get())?;
        validate_input(
            original,
            native::project_id(admission.project()?.scope)?,
            &input,
        )?;
        let Some(capture) = acquire_with_policy(corpus, original, admission, false, policy).await?
        else {
            policy.check(corpus, original, admission)?;
            return Ok(MemoryCreateObservation::Unresolved);
        };
        match lookup(&capture, original, admission, key, &input, limits).await? {
            Some(memory) => Ok(MemoryCreateObservation::Found(memory)),
            None => Ok(MemoryCreateObservation::Unresolved),
        }
    }
}

/// Ordinary writes that committed before a later check failed are reported as done.
pub(super) fn committed(
    result: Result<(), MemoryStoreError>,
    ordinary: bool,
) -> Result<(), MemoryStoreError> {
    match result {
        Err(MemoryStoreError::Confirmed { .. }) if ordinary => Ok(()),
        result => result,
    }
}
pub(super) async fn publish(
    pending: graphit_data::lance_branch_store::PreparedDelta,
    before: impl Fn() -> Result<(), MemoryStoreError>,
) -> Result<(), MemoryStoreError> {
    publish_version(pending, before).await.map(|_| ())
}
pub(super) async fn publish_version(
    pending: graphit_data::lance_branch_store::PreparedDelta,
    before: impl Fn() -> Result<(), MemoryStoreError>,
) -> Result<u64, MemoryStoreError> {
    before()?;
    let published = pending.commit().await?;
    before().map_err(|cause| MemoryStoreError::Confirmed {
        version: published.version(),
        cause: Box::new(cause),
    })?;
    Ok(published.version())
}
#[cfg(all(test, target_os = "linux"))]
pub(super) mod tests {
    include!("../../tests/memory_store/boundaries.rs");
}
