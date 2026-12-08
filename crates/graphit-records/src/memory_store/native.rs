use super::{MemoryGeneration, MemoryStoreError, rows};
use crate::corpus::Corpus;
use graphit_auth::{Principal, RemoteRecordStorage};
use graphit_core::{
    artifact_store::PublicationScope, file_io::SnapshotContext, project_identity::ProjectId,
};
use graphit_data::lance_branch_store::{BranchSnapshot, LanceBranchStore};
use std::{path::Path, sync::Arc};

pub(super) use crate::storage::{Selection, literal};

pub(super) fn check_read(
    corpus: Corpus,
    original: &Arc<SnapshotContext>,
    principal: &Principal,
) -> Result<(), MemoryStoreError> {
    crate::storage::check(original, principal, &[corpus.read()])
}
/// Ordinary and fenced (Dream) writes; [`Corpus::write`] names the permission each needs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WritePolicy {
    Ordinary,
    Fenced,
}
impl WritePolicy {
    pub fn check(
        self,
        corpus: Corpus,
        original: &Arc<SnapshotContext>,
        principal: &Principal,
    ) -> Result<(), MemoryStoreError> {
        crate::storage::check(original, principal, &[corpus.write(self)?])
    }
}
pub(super) fn check_write(
    corpus: Corpus,
    original: &Arc<SnapshotContext>,
    principal: &Principal,
) -> Result<(), MemoryStoreError> {
    WritePolicy::Ordinary.check(corpus, original, principal)
}
pub(super) async fn storage(
    corpus: Corpus,
    principal: &Principal,
) -> Result<Option<RemoteRecordStorage>, MemoryStoreError> {
    crate::storage::project_storage(principal, corpus.dir()).await
}
pub(super) fn project_id(scope: &PublicationScope) -> Result<ProjectId, MemoryStoreError> {
    crate::storage::project_id(scope)
}
pub(super) fn uri(scope: &PublicationScope, relative: &Path) -> Result<String, MemoryStoreError> {
    crate::storage::uri(scope, relative)
}
pub(super) fn selection(
    corpus: Corpus,
    remote: Option<RemoteRecordStorage>,
    scope: &PublicationScope,
) -> Result<Selection, MemoryStoreError> {
    Selection::resolve(remote, scope, corpus.dir())
}
pub(super) struct ReadPin {
    pub pin: BranchSnapshot,
    pub storage: crate::storage::StorageBinding,
}
pub(super) async fn read_pin(
    corpus: Corpus,
    original: &Arc<SnapshotContext>,
    admission: &Principal,
) -> Result<Option<ReadPin>, MemoryStoreError> {
    read_pin_with_check(corpus, original, admission, || Ok(())).await
}
pub(super) async fn read_pin_with_check(
    corpus: Corpus,
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    paired: impl Fn() -> Result<(), MemoryStoreError>,
) -> Result<Option<ReadPin>, MemoryStoreError> {
    let check = || {
        check_read(corpus, original, admission)?;
        paired()
    };
    check()?;
    let project = admission.project()?;
    if let Some(storage) = storage(corpus, admission).await? {
        check()?;
        storage.check()?;
        let opened =
            crate::storage::open_remote(original, &storage, rows::schema(corpus), false).await;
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
    let selected = Path::new(corpus.dir()).join("index.lance");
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
        LanceBranchStore::open(&uri(project.scope, &selected)?, rows::schema(corpus), None).await?;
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
