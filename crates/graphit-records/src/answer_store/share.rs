//! Sharing moves an Answer between the caller's USER scope and a project version, with its
//! whole history: the destination gets a copy of every revision (original actors and times)
//! plus one share or unshare revision, then the source is tombstoned. Both steps are
//! idempotent, so a retry completes an interrupted move.
use super::{
    convert::{self, Chain},
    model::{AnswerShare, AnswerShareAction, SharedFrom},
    ops::Side,
    types::*,
};
use crate::{
    corpus::Corpus,
    memory_store::{
        CreationMemory, Memory, MemoryId, MemoryMutation, MemoryRevision, MemoryStoreError,
        MemoryStoreReadLimits, MemoryStoreWriteLimits, MemoryUpdate, NativeMemoryStore,
        RecordAnnotation, RecordExtension, UpdateMemory,
        revision::{ChainImport, derive_in_scope, import_chain_in},
    },
    reference_projection::LogicalScope,
    user_memory_store::{
        UserCreationMemory, UserMemoryRevision, UserMemoryScopeId,
        store::{self as user_store, UserChainImport},
    },
};
use graphit_auth::Principal;
use graphit_core::{file_io::SnapshotContext, project_identity::ProjectId};
use std::{num::NonZeroU64, sync::Arc};

const CORPUS: Corpus = Corpus::Answer;

fn actor(principal: &Principal) -> String {
    principal.actor().identifier().to_string()
}
fn shared_reason(project_id: ProjectId, version: &str, id: MemoryId) -> String {
    format!("shared:{project_id}:{version}:{id}")
}
fn unshared_reason(id: MemoryId) -> String {
    format!("unshared:{id}")
}
/// `(project, version)` named by a USER tombstone written by [`share`].
fn parse_shared(reason: &str, id: MemoryId) -> Option<(ProjectId, String)> {
    let rest = reason.strip_prefix("shared:")?;
    let (project, rest) = rest.split_once(':')?;
    let (version, record) = rest.rsplit_once(':')?;
    (record == id.to_string())
        .then(|| Some((project.parse().ok()?, version.to_owned())))
        .flatten()
}
fn project_of(principal: &Principal) -> Result<(ProjectId, String), AnswerStoreError> {
    let project = principal.project()?;
    Ok((
        crate::storage::project_id::<crate::memory_store::MemoryStoreError>(project.scope)?,
        project.version.version().to_owned(),
    ))
}
/// The next revision of `current`: a share or unshare annotation and the new head.
fn share_revision(
    original: &SnapshotContext,
    scope: LogicalScope<'_>,
    current: &Memory,
    shared_from: Option<SharedFrom>,
    share: AnswerShare,
    by: &str,
) -> Result<(MemoryMutation, Memory), AnswerStoreError> {
    let mut head = convert::head(current)?.clone();
    head.shared_from = shared_from;
    let next = current
        .revision
        .checked_add(1)
        .ok_or(AnswerStoreError::Invalid("Answer revision overflow"))?;
    let operation = MemoryMutation::Update(MemoryUpdate {
        expected_revision: current.revision,
        idempotency_key: format!("{}/{next}", current.id),
        reason: String::new(),
        change: UpdateMemory {
            extension: Some(RecordExtension::Answer(Box::new(head))),
            annotation: Some(RecordAnnotation::AnswerShare(Box::new(share.clone()))),
            ..UpdateMemory::default()
        },
    });
    let at = share.at.max(current.updated_at);
    let after = derive_in_scope(CORPUS, original, scope, current, &operation, by, at)?;
    Ok((operation, after))
}

/// Copy the caller's USER Answer `id` (at `expected`) into the project of `project` and
/// tombstone the USER original. `user` and `project` are the same caller admitted to its USER
/// scope and to the project.
pub(super) async fn share(
    original: &Arc<SnapshotContext>,
    user: &Principal,
    project: &Principal,
    id: MemoryId,
    expected: NonZeroU64,
    limits: MemoryStoreWriteLimits,
) -> Result<Answer, AnswerStoreError> {
    let (project_id, version) = project_of(project)?;
    let by = actor(user);
    if by != actor(project) {
        return Err(AnswerStoreError::Invalid(
            "share admissions name different callers",
        ));
    }
    let history = crate::user_memory_store::NativeUserMemoryStore::history_in(
        CORPUS,
        original,
        user,
        id,
        limits.read,
    )
    .await?
    .ok_or(AnswerStoreError::NotFound)?;
    if history.deleted {
        let shared = Chain::from(history)
            .deletion_reason()
            .and_then(|reason| parse_shared(reason, id));
        if shared.is_some_and(|(p, v)| p == project_id && v == version) {
            return Side::Project
                .current(original, project, id, limits.read)
                .await?
                .map(|memory| Side::Project.answer(project, memory))
                .ok_or(AnswerStoreError::NotFound)?;
        }
        return Err(AnswerStoreError::NotFound);
    }
    let current = history.current.clone();
    if current.revision != expected.get() {
        return Err(AnswerStoreError::RevisionConflict {
            expected: expected.get(),
            actual: current.revision,
        });
    }
    if convert::head(&current)?.shared_from.is_some() {
        return Err(AnswerStoreError::Invalid("USER Answer marked as shared"));
    }
    let at = crate::storage::now_millis::<MemoryStoreError>()?;
    let (operation, after) = share_revision(
        original,
        LogicalScope::Project(project_id),
        &current,
        Some(SharedFrom {
            user_answer_id: id.to_string(),
            user_revision: current.revision,
            shared_by: by.clone(),
            shared_at: at,
        }),
        AnswerShare {
            action: AnswerShareAction::Shared,
            by: by.clone(),
            at,
            project_id,
            project_version: version.clone(),
            source_revision: current.revision,
        },
        &by,
    )?;
    let creation = CreationMemory {
        project_id,
        operation_version: version.clone(),
        actor: history.creation.actor.clone(),
        idempotency_key: history.creation.idempotency_key.clone(),
        input: history.creation.input.clone(),
        memory: history.creation.memory.clone(),
    };
    let mut revisions: Vec<MemoryRevision> = history
        .revisions
        .iter()
        .map(|r| MemoryRevision {
            project_id,
            operation_version: version.clone(),
            actor: r.actor.clone(),
            operation: r.operation.clone(),
            before: r.before.clone(),
            after: r.after.clone(),
        })
        .collect();
    revisions.push(MemoryRevision {
        project_id,
        operation_version: version.clone(),
        actor: by.clone(),
        operation,
        before: current.clone(),
        after,
    });
    let source_afters: Vec<&Memory> = revisions.iter().map(|r| &r.after).collect();
    let plan = |existing: Option<&crate::memory_store::history::Chain>| {
        let Some(existing) = existing else {
            return Ok(ChainImport::Write {
                creation: Box::new(creation.clone()),
                revisions: revisions.clone(),
            });
        };
        let mine = match &existing.current.extension {
            RecordExtension::Answer(head) => head.shared_from.as_ref().is_some_and(|from| {
                from.user_answer_id == id.to_string() && from.user_revision == expected.get()
            }),
            RecordExtension::None => false,
        };
        if !existing.deleted && mine {
            return Ok(ChainImport::Keep);
        }
        let existing_afters: Vec<&Memory> = existing.revisions.iter().map(|r| &r.after).collect();
        if convert::replaceable(
            &existing.creation.memory,
            &existing_afters,
            existing.deleted,
            &creation.memory,
            &source_afters,
        ) {
            return Ok(ChainImport::Write {
                creation: Box::new(creation.clone()),
                revisions: revisions.clone(),
            });
        }
        Err(MemoryStoreError::IdempotencyConflict)
    };
    let shared = import_chain_in(CORPUS, original, project, id, limits, plan).await?;
    crate::user_memory_store::NativeUserMemoryStore::mutate_expected_in(
        CORPUS,
        original,
        user,
        id,
        expected,
        None,
        shared_reason(project_id, &version, id),
        limits,
    )
    .await?;
    Side::Project.answer(project, shared)
}

/// Copy the shared Answer `id` (at `expected`) of the project of `project` back into the
/// caller's USER scope and tombstone it in the project. Only its sharer may.
pub(super) async fn unshare(
    original: &Arc<SnapshotContext>,
    user: &Principal,
    project: &Principal,
    id: MemoryId,
    expected: NonZeroU64,
    limits: MemoryStoreWriteLimits,
) -> Result<Answer, AnswerStoreError> {
    let (project_id, version) = project_of(project)?;
    let by = actor(user);
    if by != actor(project) {
        return Err(AnswerStoreError::Invalid(
            "share admissions name different callers",
        ));
    }
    let history = NativeMemoryStore::history_in(CORPUS, original, project, id, limits.read)
        .await?
        .ok_or(AnswerStoreError::NotFound)?;
    if history.deleted {
        if Chain::from(history).deletion_reason() == Some(unshared_reason(id).as_str()) {
            return Side::User
                .current(original, user, id, limits.read)
                .await?
                .map(|memory| Side::User.answer(user, memory))
                .ok_or(AnswerStoreError::NotFound)?;
        }
        return Err(AnswerStoreError::NotFound);
    }
    let current = history.current.clone();
    if current.revision != expected.get() {
        return Err(AnswerStoreError::RevisionConflict {
            expected: expected.get(),
            actual: current.revision,
        });
    }
    match &convert::head(&current)?.shared_from {
        Some(from) if from.shared_by == by => {}
        _ => return Err(AnswerStoreError::NotSharer),
    }
    let owner = crate::user_memory_store::owner(user.user()?)?;
    let scope_id = UserMemoryScopeId::from_owner(&owner)?;
    let at = crate::storage::now_millis::<MemoryStoreError>()?;
    let (operation, after) = share_revision(
        original,
        LogicalScope::User(scope_id.as_str()),
        &current,
        None,
        AnswerShare {
            action: AnswerShareAction::Unshared,
            by: by.clone(),
            at,
            project_id,
            project_version: version.clone(),
            source_revision: current.revision,
        },
        &by,
    )?;
    let creation = UserCreationMemory {
        owner: owner.clone(),
        actor: history.creation.actor.clone(),
        idempotency_key: history.creation.idempotency_key.clone(),
        input: history.creation.input.clone(),
        memory: history.creation.memory.clone(),
    };
    let mut revisions: Vec<UserMemoryRevision> = history
        .revisions
        .iter()
        .map(|r| UserMemoryRevision {
            owner: owner.clone(),
            actor: r.actor.clone(),
            operation: r.operation.clone(),
            before: r.before.clone(),
            after: r.after.clone(),
        })
        .collect();
    revisions.push(UserMemoryRevision {
        owner: owner.clone(),
        actor: by.clone(),
        operation,
        before: current.clone(),
        after,
    });
    let source_afters: Vec<&Memory> = revisions.iter().map(|r| &r.after).collect();
    let plan = |_: &crate::user_memory_store::UserMemoryOwner,
                existing: Option<&user_store::Chain>| {
        let Some(existing) = existing else {
            return Ok(UserChainImport::Write {
                creation: Box::new(creation.clone()),
                revisions: revisions.clone(),
            });
        };
        let retried = !existing.deleted
            && existing.revisions.last().is_some_and(|r| {
                matches!(&r.operation, MemoryMutation::Update(update)
                    if matches!(&update.change.annotation,
                        Some(RecordAnnotation::AnswerShare(share))
                            if share.action == AnswerShareAction::Unshared
                                && share.project_id == project_id
                                && share.source_revision == expected.get()))
            });
        if retried {
            return Ok(UserChainImport::Keep);
        }
        let existing_afters: Vec<&Memory> = existing.revisions.iter().map(|r| &r.after).collect();
        if convert::replaceable(
            &existing.creation.memory,
            &existing_afters,
            existing.deleted,
            &creation.memory,
            &source_afters,
        ) {
            return Ok(UserChainImport::Write {
                creation: Box::new(creation.clone()),
                revisions: revisions.clone(),
            });
        }
        Err(MemoryStoreError::IdempotencyConflict)
    };
    let restored = user_store::import_chain_in(CORPUS, original, user, id, limits, plan).await?;
    NativeMemoryStore::mutate_expected_in(
        CORPUS,
        original,
        project,
        id,
        expected,
        None,
        unshared_reason(id),
        limits,
    )
    .await?;
    Side::User.answer(user, restored)
}

/// The caller's USER Answers with their share state, and the project's shared Answers.
pub(super) async fn shares(
    original: &Arc<SnapshotContext>,
    user: &Principal,
    project: Option<&Principal>,
    filter: AnswerShareFilter,
    page: AnswerPage,
    limits: MemoryStoreReadLimits,
) -> Result<AnswerShares, AnswerStoreError> {
    let shared_heads = match project {
        Some(project) => Side::Project.heads(original, project, limits).await?,
        None => Vec::new(),
    };
    let mut mine = Vec::new();
    if let Some((_, chains)) = user_store::all_chains_in(CORPUS, original, user, limits).await? {
        for (id, chain) in chains {
            let chain = Chain::from(chain);
            let current = chain.current().clone();
            let state = if chain.deleted {
                match chain.deletion_reason().and_then(|r| parse_shared(r, id)) {
                    Some((project_id, project_version)) => AnswerShareState::Shared {
                        project_id,
                        project_version,
                        shared_at: current.updated_at,
                    },
                    None => continue,
                }
            } else if let Some(copy) = shared_heads.iter().find(|m| m.id == id) {
                // Copied, but the USER original was not yet tombstoned: shared.
                let from = convert::head(copy)?.shared_from.clone();
                let (project_id, project_version) =
                    project_of(project.ok_or(AnswerStoreError::NotFound)?)?;
                AnswerShareState::Shared {
                    project_id,
                    project_version,
                    shared_at: from.map_or(copy.created_at, |f| f.shared_at),
                }
            } else {
                AnswerShareState::Private
            };
            let wanted = match filter {
                AnswerShareFilter::All => true,
                AnswerShareFilter::Private => state == AnswerShareState::Private,
                AnswerShareFilter::Shared => state != AnswerShareState::Private,
            };
            if wanted {
                let answer = Side::User.answer(user, current)?;
                mine.push(UserAnswerShare {
                    answer: AnswerSummary::from(&answer),
                    state,
                });
            }
        }
    }
    let at = |share: &UserAnswerShare| match &share.state {
        AnswerShareState::Shared { shared_at, .. } => *shared_at,
        AnswerShareState::Private => share.answer.updated_at,
    };
    mine.sort_by(|a, b| {
        at(b)
            .cmp(&at(a))
            .then_with(|| a.answer.id.cmp(&b.answer.id))
    });
    let mut shared = Vec::new();
    if filter != AnswerShareFilter::Private
        && let Some(project) = project
    {
        for memory in shared_heads {
            let Some(from) = convert::head(&memory)?.shared_from.clone() else {
                continue;
            };
            let answer = Side::Project.answer(project, memory)?;
            shared.push(ProjectAnswerShare {
                answer: AnswerSummary::from(&answer),
                shared_by: from.shared_by,
                shared_at: from.shared_at,
            });
        }
    }
    shared.sort_by(|a, b| {
        b.shared_at
            .cmp(&a.shared_at)
            .then_with(|| a.answer.id.cmp(&b.answer.id))
    });
    let (mine_total, project_total) = (mine.len(), shared.len());
    Ok(AnswerShares {
        mine: mine
            .into_iter()
            .skip(page.offset)
            .take(page.limit.get())
            .collect(),
        mine_total,
        project: shared
            .into_iter()
            .skip(page.offset)
            .take(page.limit.get())
            .collect(),
        project_total,
    })
}
