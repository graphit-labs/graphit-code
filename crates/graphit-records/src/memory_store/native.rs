use super::{MemoryGeneration, MemoryStoreError, rows};
use graphit_auth::{Permission, Principal, RemoteRecordStorage};
use graphit_core::{
    artifact_store::PublicationScope, file_io::SnapshotContext, module_settings::Module,
    project_identity::ProjectId,
};
use graphit_data::lance_branch_store::{BranchSnapshot, LanceBranchStore};
use std::{path::Path, sync::Arc};

pub(super) use crate::storage::{Selection, literal};

pub(super) fn check_read(
    original: &Arc<SnapshotContext>,
    principal: &Principal,
) -> Result<(), MemoryStoreError> {
    crate::storage::check(original, principal, &[Permission::Read(Module::Memory)])
}
/// Ordinary writes need `WriteMemory`; fenced writes need `WriteFencedMemory`.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum WritePolicy {
    Ordinary,
    Fenced,
}
impl WritePolicy {
    pub fn check(
        self,
        original: &Arc<SnapshotContext>,
        principal: &Principal,
    ) -> Result<(), MemoryStoreError> {
        let permission = match self {
            Self::Ordinary => Permission::WriteMemory,
            Self::Fenced => Permission::WriteFencedMemory,
        };
        crate::storage::check(original, principal, &[permission])
    }
}
pub(super) fn check_write(
    original: &Arc<SnapshotContext>,
    principal: &Principal,
) -> Result<(), MemoryStoreError> {
    WritePolicy::Ordinary.check(original, principal)
}
pub(super) async fn storage(
    principal: &Principal,
) -> Result<Option<RemoteRecordStorage>, MemoryStoreError> {
    crate::storage::project_storage(principal, "memory").await
}
pub(super) fn project_id(scope: &PublicationScope) -> Result<ProjectId, MemoryStoreError> {
    crate::storage::project_id(scope)
}
pub(super) fn uri(scope: &PublicationScope, relative: &Path) -> Result<String, MemoryStoreError> {
    crate::storage::uri(scope, relative)
}
pub(super) fn selection(
    remote: Option<RemoteRecordStorage>,
    scope: &PublicationScope,
) -> Result<Selection, MemoryStoreError> {
    Selection::resolve(remote, scope, "memory")
}
pub(super) struct ReadPin {
    pub pin: BranchSnapshot,
    pub storage: crate::storage::StorageBinding,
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
    paired: impl Fn() -> Result<(), MemoryStoreError>,
) -> Result<Option<ReadPin>, MemoryStoreError> {
    let check = || {
        check_read(original, admission)?;
        paired()
    };
    check()?;
    let project = admission.project()?;
    if let Some(storage) = storage(admission).await? {
        check()?;
        storage.check()?;
        let opened = crate::storage::open_remote(original, &storage, rows::schema(), false).await;
        check()?;
        let Some(store) = opened? else {
            check()?;
            return Ok(None);
        };
        let branch = project.version.lance_branch();
        let pin = crate::storage::read(
            original,
            store.into_target((!branch.is_empty()).then_some(branch.as_str())),
        )
        .await??;
        check()?;
        storage.check()?;
        return Ok(Some(ReadPin {
            pin,
            storage: crate::storage::StorageBinding::Remote(storage),
        }));
    }
    let selected = Path::new("memory").join("index.lance");
    let path = project.scope.runtime_root().join(&selected);
    if !graphit_core::local_files::directory_exists(&path)? {
        check()?;
        return Ok(None);
    }
    let before = || {
        check()?;
        Ok::<_, MemoryStoreError>(())
    };
    before()?;
    let store =
        LanceBranchStore::open(&uri(project.scope, &selected)?, rows::schema(), None).await?;
    before()?;
    let branch = project.version.lance_branch();
    let pin = crate::storage::read(
        original,
        store.into_target((!branch.is_empty()).then_some(branch.as_str())),
    )
    .await??;
    before()?;
    Ok(Some(ReadPin {
        pin,
        storage: crate::storage::StorageBinding::Local,
    }))
}
pub(super) fn generation(
    pin: &BranchSnapshot,
    project_id: ProjectId,
    project_version: &str,
) -> MemoryGeneration {
    MemoryGeneration {
        sdk_version: pin.version(),
        project_id,
        project_version: project_version.to_owned(),
        physical_branch: pin.physical_branch().map(str::to_owned),
        inherited_target: pin.inherited_target().map(str::to_owned),
    }
}
