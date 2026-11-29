use super::{TaskStoreError, rows};
use graphit_auth::{Permission, Principal, RemoteRecordStorage};
use graphit_core::{
    artifact_store::PublicationScope, file_io::SnapshotContext, module_settings::Module,
};
use graphit_data::lance_branch_store::BranchSnapshot;
use std::{path::Path, sync::Arc};

pub(super) use crate::storage::Selection;

/// Any Task write permission; each operation narrows it with [`require`].
pub(super) const WRITE: &[Permission] = &[
    Permission::WriteTask,
    Permission::WriteOwnTask,
    Permission::CoordinateTask,
];

pub(super) fn check_read(
    original: &Arc<SnapshotContext>,
    principal: &Principal,
) -> Result<(), TaskStoreError> {
    crate::storage::check(original, principal, &[Permission::Read(Module::Task)])
}
pub(super) fn check_write(
    original: &Arc<SnapshotContext>,
    principal: &Principal,
) -> Result<(), TaskStoreError> {
    crate::storage::check(original, principal, WRITE)
}
pub(super) async fn storage(
    principal: &Principal,
) -> Result<Option<RemoteRecordStorage>, TaskStoreError> {
    crate::storage::project_storage(principal, "task").await
}
pub(super) fn project_id(
    scope: &PublicationScope,
) -> Result<graphit_core::project_identity::ProjectId, TaskStoreError> {
    crate::storage::project_id(scope)
}
pub(super) fn uri(scope: &PublicationScope, relative: &Path) -> Result<String, TaskStoreError> {
    crate::storage::uri(scope, relative)
}
pub(super) fn selection(
    remote: Option<RemoteRecordStorage>,
    scope: &PublicationScope,
) -> Result<Selection, TaskStoreError> {
    Selection::resolve(remote, scope, "task")
}
pub(super) struct ReadPin {
    pub pin: BranchSnapshot,
    pub storage: crate::storage::StorageBinding,
}
pub(super) async fn read_pin(
    original: &Arc<SnapshotContext>,
    admission: &Principal,
) -> Result<Option<ReadPin>, TaskStoreError> {
    check_read(original, admission)?;
    let project = admission.project()?;
    let scope = project.scope;
    if let Some(storage) = storage(admission).await? {
        check_read(original, admission)?;
        storage.check()?;
        let branch = project.version.lance_branch();
        let Some(pin) = remote_pin(
            original,
            &storage,
            (!branch.is_empty()).then_some(branch.as_str()),
            false,
        )
        .await?
        else {
            return Ok(None);
        };
        check_read(original, admission)?;
        storage.check()?;
        return Ok(Some(ReadPin {
            pin,
            storage: crate::storage::StorageBinding::Remote(storage),
        }));
    }
    let selected = Path::new("task").join("index.lance");
    if !graphit_core::local_files::directory_exists(&scope.runtime_root().join(&selected))? {
        check_read(original, admission)?;
        return Ok(None);
    }
    let before = || {
        check_read(original, admission)?;
        Ok::<_, TaskStoreError>(())
    };
    before()?;
    let uri = uri(scope, &selected)?;
    let branch = project.version.lance_branch();
    let pin = crate::storage::read(
        original,
        BranchSnapshot::capture_observed(
            &uri,
            (!branch.is_empty()).then_some(branch.as_str()),
            None,
        ),
    )
    .await??;
    rows::validate_schema(pin.schema())?;
    before()?;
    Ok(Some(ReadPin {
        pin,
        storage: crate::storage::StorageBinding::Local,
    }))
}

pub(super) fn require(principal: &Principal, any: &[Permission]) -> Result<(), TaskStoreError> {
    if any.iter().any(|permission| principal.has(*permission)) {
        Ok(())
    } else {
        Err(graphit_auth::AuthError::Denied.into())
    }
}

/// Capture the selected authoritative S3 branch with its actual optional vector
/// field. Native nullable-column evolution never replaces existing fragments.
pub(super) async fn remote_pin(
    original: &Arc<SnapshotContext>,
    storage: &RemoteRecordStorage,
    branch: Option<&str>,
    create: bool,
) -> Result<Option<BranchSnapshot>, TaskStoreError> {
    storage.check()?;
    let params = crate::storage::params(storage)?;
    let capture = || BranchSnapshot::capture_observed(&storage.uri, branch, Some(params.clone()));
    let pin = match crate::storage::read(original, capture()).await? {
        Ok(pin) => pin,
        Err(graphit_data::lance_branch_store::BranchError::Sdk(error))
            if matches!(error.as_ref(), lance::Error::DatasetNotFound { .. }) =>
        {
            if !create {
                return Ok(None);
            }
            crate::storage::open_remote(original, storage, rows::schema(), true).await?;
            crate::storage::read(original, capture()).await??
        }
        Err(error) => return Err(error.into()),
    };
    rows::validate_schema(pin.schema())?;
    storage.check()?;
    Ok(Some(pin))
}
