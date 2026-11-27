use super::{MemoryGeneration, MemoryStoreError, rows};
use graphit_auth::{
    ProjectReadAdmission, ProjectReadModule, ProjectWriteAdmission, ProjectWriteOperation,
};
use graphit_core::{
    artifact_store::PublicationScope, file_io::SnapshotContext, project_identity::ProjectId,
};
use graphit_data::lance_branch_store::{BranchSnapshot, LanceBranchStore};
use std::{path::Path, sync::Arc};

pub(super) use crate::storage::{Selection, literal};

pub(super) fn check_read(
    original: &Arc<SnapshotContext>,
    admission: &ProjectReadAdmission<'_>,
) -> Result<(), MemoryStoreError> {
    crate::storage::check_project_read(original, admission, ProjectReadModule::Memory)
}
/// Chooses the domain policy; every check still requires the original live admission.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum WritePolicy {
    Ordinary,
    Fenced,
}
impl WritePolicy {
    pub fn check(
        self,
        original: &Arc<SnapshotContext>,
        admission: &ProjectWriteAdmission<'_>,
    ) -> Result<(), MemoryStoreError> {
        let operation = match self {
            Self::Ordinary => ProjectWriteOperation::Memory,
            Self::Fenced => ProjectWriteOperation::FencedMemory,
        };
        crate::storage::check_project_write::<MemoryStoreError>(original, admission, &[operation])?;
        let obligation = admission.recheck()?;
        if matches!(self, Self::Fenced)
            && obligation != graphit_auth::Obligation::MemoryFenceRequired
        {
            return Err(MemoryStoreError::WrongAdmission);
        }
        Ok(())
    }
}
pub(super) fn check_write(
    original: &Arc<SnapshotContext>,
    admission: &ProjectWriteAdmission<'_>,
) -> Result<(), MemoryStoreError> {
    WritePolicy::Ordinary.check(original, admission)
}
pub(super) fn project_id(scope: &PublicationScope) -> Result<ProjectId, MemoryStoreError> {
    crate::storage::project_id(scope)
}
pub(super) fn uri(scope: &PublicationScope, relative: &Path) -> Result<String, MemoryStoreError> {
    crate::storage::uri(scope, relative)
}
pub(super) fn selection(
    remote: Option<graphit_auth::RemoteRecordStorage>,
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
    admission: &ProjectReadAdmission<'_>,
) -> Result<Option<ReadPin>, MemoryStoreError> {
    read_pin_with_check(original, admission, || Ok(())).await
}
pub(super) async fn read_pin_with_check(
    original: &Arc<SnapshotContext>,
    admission: &ProjectReadAdmission<'_>,
    paired: impl Fn() -> Result<(), MemoryStoreError>,
) -> Result<Option<ReadPin>, MemoryStoreError> {
    let check = || {
        check_read(original, admission)?;
        paired()
    };
    check()?;
    let project = admission.project()?;
    if let Some(storage) = admission.record_storage().await? {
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
