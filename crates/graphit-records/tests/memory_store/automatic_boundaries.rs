use super::super::write::tests::fixture::*;
use super::*;
use graphit_auth::{Permission, Principal};
use graphit_core::{file_lock::Cancellation, module_settings::Module};
use graphit_hub::native::Role;
use std::{cell::Cell, error::Error, num::NonZeroU128};

const PERMISSIONS: [Permission; 2] = [
    Permission::Read(Module::Memory),
    Permission::WriteFencedMemory,
];
/// A Dream role principal: reads Memory and writes it under the fence.
macro_rules! admissions {
    ($f:ident,$p:ident) => {
        let $p = $f.role(&$f.issuer(), Role::Dream, &PERMISSIONS);
    };
}
fn fenced(key: &str) -> FencedCreateMemory {
    FencedCreateMemory {
        idempotency_key: key.into(),
        input: CreateMemory {
            title: "Observed memory".into(),
            body: "Actual source content".into(),
            attributes: MemoryAttributes {
                classification: crate::memory_attributes::MemoryClass::Fact,
                important: false,
                mandatory: false,
            },
            tags: vec![],
            references: None,
        },
    }
}
fn proposal(a: &Memory, b: &Memory) -> FoldMemories {
    FoldMemories {
        kind: MemoryFoldKind::Merge,
        survivor: MemoryFoldMember {
            id: a.id,
            expected_revision: a.revision,
            idempotency_key: "group-survivor".into(),
        },
        members: vec![MemoryFoldMember {
            id: b.id,
            expected_revision: b.revision,
            idempotency_key: "group-member".into(),
        }],
        title: None,
        body: a.body.clone(),
        reason: "Observed consolidation".into(),
    }
}
async fn group_batches(
    capture: &write::WritePin,
    ctx: &graphit_hub::policy::RequestContext<'_>,
    write: &Principal,
    input: &FoldMemories,
) -> Vec<arrow_array::RecordBatch> {
    let project = write.project().unwrap();
    let id = native::project_id(project.scope).unwrap();
    let before = || {
        check_pair(ctx.snapshot(), write)?;
        capture.check(ctx.snapshot(), write)
    };
    let a = live_chain(
        &capture.pin,
        ctx.snapshot(),
        id,
        &input.survivor,
        read_limits(),
        &before,
    )
    .await
    .unwrap();
    let b = live_chain(
        &capture.pin,
        ctx.snapshot(),
        id,
        &input.members[0],
        read_limits(),
        &before,
    )
    .await
    .unwrap();
    let at = now().unwrap();
    let actor = write::actor(write).unwrap();
    let anchor = event(
        ctx.snapshot(),
        id,
        project.version.version(),
        &actor,
        at,
        &a.current,
        MemoryMutation::FoldSurvivor(MemoryFoldSurvivor {
            input: input.clone(),
            observations: vec![
                FoldAttributeObservation {
                    id: a.current.id,
                    revision: a.current.revision,
                    attributes: a.current.attributes,
                },
                FoldAttributeObservation {
                    id: b.current.id,
                    revision: b.current.revision,
                    attributes: b.current.attributes,
                },
            ],
        }),
    )
    .unwrap();
    let removal = event(
        ctx.snapshot(),
        id,
        project.version.version(),
        &actor,
        at,
        &b.current,
        delete_operation(input, &input.members[0]).unwrap(),
    )
    .unwrap();
    vec![
        rows::mutation_batch(
            crate::corpus::Corpus::Memory,
            &a.creation,
            &anchor,
            write_limits(),
        )
        .unwrap(),
        rows::mutation_batch(
            crate::corpus::Corpus::Memory,
            &b.creation,
            &removal,
            write_limits(),
        )
        .unwrap(),
    ]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn automatic_real_sdk_predecessor_conflict_leaves_entire_group_unpublished() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel);
    let f = Fixture::new(&ctx, "main");
    admissions!(f, admission);
    let a =
        NativeMemoryStore::fenced_create(ctx.snapshot(), &admission, fenced("a"), write_limits())
            .await
            .unwrap();
    let b =
        NativeMemoryStore::fenced_create(ctx.snapshot(), &admission, fenced("b"), write_limits())
            .await
            .unwrap();
    let input = proposal(&a, &b);
    let creation = NativeMemoryStore::get(ctx.snapshot(), &admission, a.id, read_limits())
        .await
        .unwrap()
        .unwrap()
        .creation;
    let capture = write::acquire_with_check(
        crate::corpus::Corpus::Memory,
        ctx.snapshot(),
        &admission,
        false,
        native::WritePolicy::Fenced,
        || check_pair(ctx.snapshot(), &admission),
    )
    .await
    .unwrap()
    .unwrap();
    let pending = capture
        .pin
        .prepare_merge(
            group_batches(&capture, &ctx, &admission, &input).await,
            vec!["row_key".into()],
        )
        .await
        .unwrap();
    let recovery = pending.recovery_key().clone();
    let mut external = creation;
    external.memory.id = MemoryId::new(NonZeroU128::new(91).unwrap());
    external.idempotency_key = "external".into();
    capture
        .pin
        .prepare_merge(
            vec![rows::batch(crate::corpus::Corpus::Memory, &external, write_limits()).unwrap()],
            vec!["row_key".into()],
        )
        .await
        .unwrap()
        .commit()
        .await
        .unwrap();
    let result = write::publish_version(pending, || {
        check_pair(ctx.snapshot(), &admission)?;
        capture.check(ctx.snapshot(), &admission)
    })
    .await;
    let MemoryStoreError::Commit(failure) = result.unwrap_err() else {
        panic!("actual predecessor failure")
    };
    assert_eq!(failure.recovery_key(), &recovery);
    assert!(failure.source().is_some());
    drop(capture);
    let current = NativeMemoryStore::get(ctx.snapshot(), &admission, a.id, read_limits())
        .await
        .unwrap()
        .unwrap();
    let version = current.generation.sdk_version;
    assert_eq!(current.memory, a);
    assert_eq!(
        NativeMemoryStore::get(ctx.snapshot(), &admission, b.id, read_limits())
            .await
            .unwrap()
            .unwrap()
            .memory,
        b
    );
    assert!(
        NativeMemoryStore::reobserve_automatic_fold(
            ctx.snapshot(),
            &admission,
            input,
            write_limits()
        )
        .await
        .unwrap()
        .is_none()
    );
    assert_eq!(
        NativeMemoryStore::get(ctx.snapshot(), &admission, a.id, read_limits())
            .await
            .unwrap()
            .unwrap()
            .generation
            .sdk_version,
        version
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn automatic_real_confirmed_group_cancel_then_fresh_read_only_observation() {
    {
        let cancel = Cancellation::default();
        let ctx = request(&cancel);
        let f = Fixture::new(&ctx, "main");
        admissions!(f, admission);
        let a = NativeMemoryStore::fenced_create(
            ctx.snapshot(),
            &admission,
            fenced("a"),
            write_limits(),
        )
        .await
        .unwrap();
        let b = NativeMemoryStore::fenced_create(
            ctx.snapshot(),
            &admission,
            fenced("b"),
            write_limits(),
        )
        .await
        .unwrap();
        let input = proposal(&a, &b);
        let capture = write::acquire_with_check(
            crate::corpus::Corpus::Memory,
            ctx.snapshot(),
            &admission,
            false,
            native::WritePolicy::Fenced,
            || check_pair(ctx.snapshot(), &admission),
        )
        .await
        .unwrap()
        .unwrap();
        let pending = capture
            .pin
            .prepare_merge(
                group_batches(&capture, &ctx, &admission, &input).await,
                vec!["row_key".into()],
            )
            .await
            .unwrap();
        let version = capture.pin.version() + 1;
        let checks = Cell::new(0);
        let result = write::publish_version(pending, || {
            checks.set(checks.get() + 1);
            if checks.get() == 2 {
                cancel.cancel();
            }
            check_pair(ctx.snapshot(), &admission)?;
            capture.check(ctx.snapshot(), &admission)
        })
        .await;
        let MemoryStoreError::Confirmed {
            version: confirmed,
            cause,
        } = result.unwrap_err()
        else {
            panic!("actual confirmed group")
        };
        assert_eq!(confirmed, version);
        assert!(matches!(cause.as_ref(), MemoryStoreError::Request(_)));
        drop(capture);
        let fresh_cancel = Cancellation::default();
        let fresh = request(&fresh_cancel);
        let observation = NativeMemoryStore::reobserve_automatic_fold(
            fresh.snapshot(),
            &admission,
            input.clone(),
            write_limits(),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(observation.survivor.after_revision, 2);
        assert_eq!(observation.removed[0].after_revision, 2);
        assert!(observation.survivor.sdk_version.is_none());
        assert!(observation.removed[0].sdk_version.is_none());
        assert!(
            NativeMemoryStore::get(fresh.snapshot(), &admission, b.id, read_limits())
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            NativeMemoryStore::automatic_fold(fresh.snapshot(), &admission, input, write_limits())
                .await
                .unwrap(),
            observation
        );
        assert_eq!(
            NativeMemoryStore::get(fresh.snapshot(), &admission, a.id, read_limits())
                .await
                .unwrap()
                .unwrap()
                .generation
                .sdk_version,
            version
        );
    }
}
