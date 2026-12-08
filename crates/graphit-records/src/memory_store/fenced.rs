//! Direct Memory tools for a principal holding `WriteFencedMemory`.
use super::{native::WritePolicy, revision, *};
use crate::corpus::Corpus;
use graphit_auth::Principal;
use graphit_core::file_io::SnapshotContext;
use std::sync::Arc;

/// Direct Dream updates expose content and authored references, never metadata flags.
/// Host parsing and rejection of unknown JSON fields belong to the host consumer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FencedUpdateMemory {
    pub expected_revision: u64,
    pub idempotency_key: String,
    pub reason: String,
    pub title: Option<String>,
    pub body: Option<String>,
    pub references: Option<Vec<MemoryReference>>,
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::{
        memory_attributes::{MemoryAttributes, MemoryClass},
        memory_store as memory_api,
    };
    use graphit_auth::Permission;
    use graphit_core::{file_lock::Cancellation, module_settings::Module};
    use graphit_hub::native::Role;
    use std::cell::Cell;
    mod fixture {
        include!("../../tests/memory_store/fixture.rs");
    }
    use fixture::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn fenced_confirmed_sdk_delta_preserves_event_and_fresh_reobservation() {
        // This exercises the production publish composition, not SDK interception.
        {
            let cancel = Cancellation::default();
            let ctx = request(&cancel);
            let f = Fixture::new(&ctx, "main");
            let issuer = f.issuer();
            let permissions = [
                Permission::Read(Module::Memory),
                Permission::WriteFencedMemory,
            ];
            let write = f.role(&issuer, Role::Dream, &permissions);
            let authored = CreateMemory {
                title: "Seed".into(),
                body: "Durable body".into(),
                attributes: MemoryAttributes {
                    classification: MemoryClass::Decision,
                    mandatory: true,
                    important: true,
                },
                tags: vec![],
                references: None,
            };
            let initial = NativeMemoryStore::fenced_create(
                ctx.snapshot(),
                &write,
                FencedCreateMemory {
                    idempotency_key: "confirmed-seed".into(),
                    input: authored,
                },
                write_limits(),
            )
            .await
            .unwrap();
            let capture = write::acquire_with_policy(
                Corpus::Memory,
                ctx.snapshot(),
                &write,
                false,
                WritePolicy::Fenced,
            )
            .await
            .unwrap()
            .unwrap();
            let before = || capture.check(ctx.snapshot(), &write);
            let project_id = native::project_id(write.project().unwrap().scope).unwrap();
            let chain = history::chain(
                Corpus::Memory,
                &capture.pin,
                ctx.snapshot(),
                initial.id,
                project_id,
                read_limits(),
                &before,
            )
            .await
            .unwrap()
            .unwrap();
            let attempt = FencedUpdateMemory {
                expected_revision: 1,
                idempotency_key: "confirmed-update".into(),
                reason: "Actual publication".into(),
                title: Some("Confirmed title".into()),
                body: None,
                references: None,
            };
            let operation = FencedMemoryMutation::Update(attempt.clone()).into_mutation();
            let actor = write::actor(&write).unwrap();
            let after = revision::derive(
                Corpus::Memory,
                ctx.snapshot(),
                project_id,
                &initial,
                &operation,
                &actor,
                initial.updated_at + 1,
            )
            .unwrap();
            let event = MemoryRevision {
                project_id,
                operation_version: "main".into(),
                actor,
                operation,
                before: initial.clone(),
                after: after.clone(),
            };
            let pending = capture
                .pin
                .prepare_merge(
                    vec![
                        rows::mutation_batch(
                            Corpus::Memory,
                            &chain.creation,
                            &event,
                            write_limits(),
                        )
                        .unwrap(),
                    ],
                    vec!["row_key".into()],
                )
                .await
                .unwrap();
            let expected_version = capture.pin.version() + 1;
            let checks = Cell::new(0);
            let checked = || {
                checks.set(checks.get() + 1);
                if checks.get() == 2 {
                    cancel.cancel();
                }
                capture.check(ctx.snapshot(), &write)
            };
            let MemoryStoreError::Confirmed { version, cause } =
                write::publish(pending, checked).await.unwrap_err()
            else {
                panic!("known commit must remain confirmed");
            };
            assert_eq!(version, expected_version);
            assert_eq!(checks.get(), 2);
            assert!(matches!(cause.as_ref(), MemoryStoreError::Request(_)));
            drop(capture);
            let fresh_cancel = Cancellation::default();
            let fresh = request(&fresh_cancel);
            let fresh_write = &write;
            let fresh_read = &write;
            assert_eq!(
                NativeMemoryStore::reobserve_fenced_mutation(
                    fresh.snapshot(),
                    fresh_write,
                    initial.id,
                    FencedMemoryMutation::Update(attempt),
                    write_limits()
                )
                .await
                .unwrap(),
                Some(event.clone())
            );
            let history =
                NativeMemoryStore::history(fresh.snapshot(), fresh_read, initial.id, read_limits())
                    .await
                    .unwrap()
                    .unwrap();
            assert_eq!(history.generation.sdk_version, version);
            assert_eq!(history.current, after);
            assert_eq!(history.revisions, vec![event]);
        }
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn native_read_rechecks_cancel_after_acquisition() {
        {
            let cancel = Cancellation::default();
            let ctx = request(&cancel);
            let f = Fixture::new(&ctx, "main");
            let issuer = f.issuer();
            let read = f.role(
                &issuer,
                Role::Dream,
                &[
                    Permission::Read(Module::Memory),
                    Permission::WriteFencedMemory,
                ],
            );
            let write = read.clone();
            NativeMemoryStore::fenced_create(
                ctx.snapshot(),
                &write,
                FencedCreateMemory {
                    idempotency_key: "capture-seed".into(),
                    input: CreateMemory {
                        title: "seed".into(),
                        body: "body".into(),
                        attributes: MemoryAttributes {
                            classification: MemoryClass::Fact,
                            mandatory: false,
                            important: false,
                        },
                        tags: vec![],
                        references: None,
                    },
                },
                write_limits(),
            )
            .await
            .unwrap();
            let selected = std::path::Path::new("memory").join("index.lance");
            let uri = native::uri(&f.project, &selected).unwrap();
            let version = graphit_data::lance_module_store::LanceModuleStore::open(
                &uri,
                rows::schema(Corpus::Memory),
            )
            .await
            .unwrap()
            .snapshot()
            .version();
            let checks = Cell::new(0);
            let error =
                match native::read_pin_with_check(Corpus::Memory, ctx.snapshot(), &read, || {
                    checks.set(checks.get() + 1);
                    if checks.get() == 2 {
                        cancel.cancel();
                    }
                    native::check_read(Corpus::Memory, ctx.snapshot(), &read)
                })
                .await
                {
                    Err(error) => error,
                    Ok(_) => panic!("late invalidation must not deliver a record snapshot"),
                };
            assert_eq!(checks.get(), 2);
            assert!(matches!(error, MemoryStoreError::Request(_)));
            assert_eq!(
                graphit_data::lance_module_store::LanceModuleStore::open(
                    &uri,
                    rows::schema(Corpus::Memory)
                )
                .await
                .unwrap()
                .snapshot()
                .version(),
                version
            );
        }
    }
}

/// Exact typed attempt used to reobserve a direct FencedMemory mutation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FencedMemoryMutation {
    Update(FencedUpdateMemory),
    Delete(DeleteMemory),
    Promote(ChangeMemoryImportance),
    Demote(ChangeMemoryImportance),
}
impl FencedMemoryMutation {
    pub(crate) fn into_mutation(self) -> MemoryMutation {
        match self {
            Self::Update(input) => MemoryMutation::Update(MemoryUpdate {
                expected_revision: input.expected_revision,
                idempotency_key: input.idempotency_key,
                reason: input.reason,
                change: UpdateMemory {
                    title: input.title,
                    body: input.body,
                    references: input.references,
                    ..UpdateMemory::default()
                },
            }),
            Self::Delete(input) => MemoryMutation::Delete(input),
            Self::Promote(input) => MemoryMutation::Promote(input),
            Self::Demote(input) => MemoryMutation::Demote(input),
        }
    }
}

impl NativeMemoryStore {
    /// Set important, or return the current state after a matching revision check.
    pub async fn fenced_promote(
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        id: MemoryId,
        input: ChangeMemoryImportance,
        limits: MemoryStoreWriteLimits,
    ) -> Result<Memory, MemoryStoreError> {
        revision::mutate(
            Corpus::Memory,
            original,
            admission,
            id,
            MemoryMutation::Promote(input),
            limits,
            WritePolicy::Fenced,
        )
        .await
    }

    /// Clear important independently of mandatory, with the same revision precondition.
    pub async fn fenced_demote(
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        id: MemoryId,
        input: ChangeMemoryImportance,
        limits: MemoryStoreWriteLimits,
    ) -> Result<Memory, MemoryStoreError> {
        revision::mutate(
            Corpus::Memory,
            original,
            admission,
            id,
            MemoryMutation::Demote(input),
            limits,
            WritePolicy::Fenced,
        )
        .await
    }

    /// Create a Memory with canonical attributes and references under FencedMemory.
    pub async fn fenced_create(
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        input: FencedCreateMemory,
        limits: MemoryStoreWriteLimits,
    ) -> Result<Memory, MemoryStoreError> {
        Self::create_with_policy(
            Corpus::Memory,
            original,
            admission,
            Some(input.idempotency_key),
            input.input,
            RecordExtension::None,
            limits,
            WritePolicy::Fenced,
        )
        .await
    }

    /// Update content/references with a current expected revision and immutable metadata.
    pub async fn fenced_update(
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        id: MemoryId,
        input: FencedUpdateMemory,
        limits: MemoryStoreWriteLimits,
    ) -> Result<Memory, MemoryStoreError> {
        revision::mutate(
            Corpus::Memory,
            original,
            admission,
            id,
            FencedMemoryMutation::Update(input).into_mutation(),
            limits,
            WritePolicy::Fenced,
        )
        .await
    }

    /// Archive the final state and tombstone it in one conditional publication.
    pub async fn fenced_delete(
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        id: MemoryId,
        input: DeleteMemory,
        limits: MemoryStoreWriteLimits,
    ) -> Result<Memory, MemoryStoreError> {
        revision::mutate(
            Corpus::Memory,
            original,
            admission,
            id,
            FencedMemoryMutation::Delete(input).into_mutation(),
            limits,
            WritePolicy::Fenced,
        )
        .await
    }

    /// Reobserve the original actor/version/key/input with fresh live FencedMemory authority.
    pub async fn reobserve_fenced_create(
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        input: FencedCreateMemory,
        limits: MemoryStoreWriteLimits,
    ) -> Result<MemoryCreateObservation, MemoryStoreError> {
        Self::reobserve_create_with_policy(
            original,
            admission,
            &input.idempotency_key,
            input.input,
            limits,
            WritePolicy::Fenced,
        )
        .await
    }

    /// Observe an exact historical attempt without publishing or replaying it.
    pub async fn reobserve_fenced_mutation(
        original: &Arc<SnapshotContext>,
        admission: &Principal,
        id: MemoryId,
        input: FencedMemoryMutation,
        limits: MemoryStoreWriteLimits,
    ) -> Result<Option<MemoryRevision>, MemoryStoreError> {
        Self::reobserve_mutation_with_policy(
            original,
            admission,
            id,
            input.into_mutation(),
            limits,
            WritePolicy::Fenced,
        )
        .await
    }
}
