use super::*;
use crate::memory_store::MemoryStoreError;
use graphit_auth::{Permission, Principal, RemoteRecordStorage, authorize};
use graphit_core::{
    artifact_store::{PublicationScope, StoreOwner},
    file_io::SnapshotContext,
    file_lock::FileLock,
    module_settings::Module,
};
use graphit_data::{
    lance_branch_store::{BranchSnapshot, LanceBranchStore},
    lance_module_store::LanceModuleStore,
};
use std::sync::Arc;

pub(super) fn owner(scope: &PublicationScope) -> Result<UserMemoryOwner, MemoryStoreError> {
    match scope.owner() {
        StoreOwner::User {
            installation_id,
            identity,
        } => Ok(UserMemoryOwner {
            installation_id: installation_id.clone(),
            identity: identity.clone(),
        }),
        _ => Err(MemoryStoreError::WrongAdmission),
    }
}
/// USER Memory reads need `ReadUser` and `Read(Memory)`.
pub(super) fn check_read(
    original: &Arc<SnapshotContext>,
    principal: &Principal,
) -> Result<(), MemoryStoreError> {
    original.check()?;
    authorize(principal, Permission::ReadUser)?;
    authorize(principal, Permission::Read(Module::Memory))?;
    Ok(())
}
/// USER Memory writes need `MutateUser` plus `WriteMemory` or, when fenced, `WriteFencedMemory`.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum UserWritePolicy {
    Ordinary,
    Fenced,
}
impl UserWritePolicy {
    pub fn check(
        self,
        original: &Arc<SnapshotContext>,
        principal: &Principal,
    ) -> Result<(), MemoryStoreError> {
        original.check()?;
        authorize(principal, Permission::MutateUser)?;
        authorize(
            principal,
            match self {
                Self::Ordinary => Permission::WriteMemory,
                Self::Fenced => Permission::WriteFencedMemory,
            },
        )?;
        Ok(())
    }
}
pub(super) fn check_write(
    original: &Arc<SnapshotContext>,
    principal: &Principal,
) -> Result<(), MemoryStoreError> {
    UserWritePolicy::Ordinary.check(original, principal)
}
pub(super) async fn storage(
    principal: &Principal,
) -> Result<Option<RemoteRecordStorage>, MemoryStoreError> {
    crate::storage::user_storage(principal).await
}
pub(super) fn uri(scope: &PublicationScope) -> Result<String, MemoryStoreError> {
    scope
        .runtime_root()
        .join("memory")
        .join("index.lance")
        .into_os_string()
        .into_string()
        .map_err(|_| MemoryStoreError::Invalid("non-Unicode USER corpus path"))
}
pub(super) struct ReadPin {
    pub pin: BranchSnapshot,
    pub storage: crate::storage::StorageBinding,
    pub owner: UserMemoryOwner,
}
pub(super) async fn read_pin(
    original: &Arc<SnapshotContext>,
    admission: &Principal,
) -> Result<Option<ReadPin>, MemoryStoreError> {
    read_pin_with_check(original, admission, || Ok(())).await
}
pub(super) async fn read_pin_with_check(
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    extra: impl Fn() -> Result<(), MemoryStoreError>,
) -> Result<Option<ReadPin>, MemoryStoreError> {
    let check = || {
        check_read(original, admission)?;
        extra()
    };
    check()?;
    open_read_pin(
        original,
        admission.user()?,
        check,
        storage(admission).await?,
    )
    .await
}
pub(super) async fn read_write_pin(
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    policy: UserWritePolicy,
) -> Result<Option<ReadPin>, MemoryStoreError> {
    policy.check(original, admission)?;
    open_read_pin(
        original,
        admission.user()?,
        || policy.check(original, admission),
        storage(admission).await?,
    )
    .await
}
async fn open_read_pin(
    original: &Arc<SnapshotContext>,
    scope: &PublicationScope,
    check: impl Fn() -> Result<(), MemoryStoreError>,
    storage: Option<RemoteRecordStorage>,
) -> Result<Option<ReadPin>, MemoryStoreError> {
    check()?;
    if let Some(storage) = storage {
        storage.check()?;
        let opened =
            crate::storage::open_remote(original, &storage, rows::user_memory_schema(), false)
                .await;
        check()?;
        let Some(store) = opened? else {
            check()?;
            return Ok(None);
        };
        let pin = crate::storage::read(original, store.capture_target(None)).await??;
        check()?;
        storage.check()?;
        return Ok(Some(ReadPin {
            pin,
            storage: crate::storage::StorageBinding::Remote(storage),
            owner: owner(scope)?,
        }));
    }

    let path = scope.runtime_root().join("memory").join("index.lance");
    if !graphit_core::local_files::directory_exists(&path)? {
        check()?;
        return Ok(None);
    }
    let before = || {
        check()?;
        Ok::<_, MemoryStoreError>(())
    };
    before()?;
    let store = LanceBranchStore::open(&uri(scope)?, rows::user_memory_schema(), None).await?;
    before()?;
    let pin = crate::storage::read(original, store.capture_target(None)).await??;
    before()?;
    Ok(Some(ReadPin {
        pin,
        storage: crate::storage::StorageBinding::Local,
        owner: owner(scope)?,
    }))
}
pub(super) struct WritePin {
    pub pin: BranchSnapshot,
    pub storage: crate::storage::StorageBinding,
    pub owner: UserMemoryOwner,
    _lock: Option<FileLock>,
    policy: UserWritePolicy,
}
impl WritePin {
    pub fn check(
        &self,
        original: &Arc<SnapshotContext>,
        admission: &Principal,
    ) -> Result<(), MemoryStoreError> {
        self.policy.check(original, admission)
    }
}
pub(super) async fn acquire(
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    create: bool,
) -> Result<Option<WritePin>, MemoryStoreError> {
    acquire_with_check(
        original,
        admission,
        create,
        UserWritePolicy::Ordinary,
        || Ok(()),
    )
    .await
}
pub(super) async fn acquire_with_check(
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    create: bool,
    policy: UserWritePolicy,
    extra: impl Fn() -> Result<(), MemoryStoreError>,
) -> Result<Option<WritePin>, MemoryStoreError> {
    let check = || {
        policy.check(original, admission)?;
        extra()
    };
    check()?;
    let scope = admission.user()?;
    if let Some(storage) = storage(admission).await? {
        check()?;
        storage.check()?;
        let opened =
            crate::storage::open_remote(original, &storage, rows::user_memory_schema(), create)
                .await;
        check()?;
        let Some(store) = opened? else {
            check()?;
            return Ok(None);
        };
        let pin = crate::storage::read(original, store.capture_target(None)).await??;
        check()?;
        storage.check()?;
        return Ok(Some(WritePin {
            pin,
            storage: crate::storage::StorageBinding::Remote(storage),
            owner: owner(scope)?,
            _lock: None,
            policy,
        }));
    }
    let path = scope.runtime_root().join("memory").join("index.lance");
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
    let address = uri(scope)?;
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
        LanceModuleStore::create(
            &address,
            rows::user_memory_schema(),
            vec![arrow_array::RecordBatch::new_empty(
                rows::user_memory_schema(),
            )],
        )
        .await?;
        check()?;
    }
    let before = || {
        check()?;
        original.check()?;
        Ok::<_, MemoryStoreError>(())
    };
    before()?;
    let store = LanceBranchStore::open(&address, rows::user_memory_schema(), None).await?;
    before()?;
    let pin = crate::storage::read(original, store.capture_target(None)).await??;
    before()?;
    Ok(Some(WritePin {
        pin,
        storage: crate::storage::StorageBinding::Local,
        owner: owner(scope)?,
        _lock: Some(lock),
        policy,
    }))
}
pub(super) fn generation(pin: &BranchSnapshot, owner: &UserMemoryOwner) -> UserMemoryGeneration {
    UserMemoryGeneration {
        owner: owner.clone(),
        sdk_version: pin.version(),
        physical_branch: pin.physical_branch().map(str::to_owned),
        inherited_target: pin.inherited_target().map(str::to_owned),
    }
}
pub(super) fn actor(admission: &Principal) -> Result<String, MemoryStoreError> {
    Ok(admission.actor().identifier().to_string())
}
