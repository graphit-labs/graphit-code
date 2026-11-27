//! Transport selection and SDK access for the authoritative record table.
use arrow_schema::Schema;
use graphit_auth::{
    AuthError, ProjectReadAdmission, ProjectReadModule, ProjectWriteAdmission,
    ProjectWriteOperation, RemoteRecordStorage,
};
use graphit_core::{
    artifact_store::{PublicationScope, StoreOwner},
    file_io::SnapshotContext,
    file_lock::FileLock,
    project_identity::ProjectId,
};
use graphit_data::lance_branch_store::{BranchError, LanceBranchStore};
use lance::dataset::{InsertBuilder, WriteMode, WriteParams};
use lance_io::object_store::{ObjectStoreParams, StorageOptions, StorageOptionsAccessor};
use lance_table::io::commit::commit_handler_from_url;
use sha2::{Digest, Sha256};
use std::{
    future::Future,
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

/// Error variants the Task and Memory stores share for admission and selection.
pub(crate) trait StoreFault: From<io::Error> + From<AuthError> {
    const WRONG_ADMISSION: Self;
    const DIFFERENT_REQUEST: Self;
    fn invalid(reason: &'static str) -> Self;
}

/// Opaque cursor text: canonical unpadded URL-safe base64 of the JSON fields.
pub(crate) fn encode_cursor<T: serde::Serialize, S: serde::Serializer>(
    fields: &T,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    let bytes = serde_json::to_vec(fields).map_err(serde::ser::Error::custom)?;
    serializer.serialize_str(&URL_SAFE_NO_PAD.encode(bytes))
}
pub(crate) fn decode_cursor<'de, T: serde::de::DeserializeOwned, D: serde::Deserializer<'de>>(
    deserializer: D,
    noncanonical: &'static str,
) -> Result<T, D::Error> {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use serde::{Deserialize, de::Error};
    let text = String::deserialize(deserializer)?;
    let bytes = URL_SAFE_NO_PAD.decode(&text).map_err(D::Error::custom)?;
    if URL_SAFE_NO_PAD.encode(&bytes) != text {
        return Err(D::Error::custom(noncanonical));
    }
    serde_json::from_slice(&bytes).map_err(D::Error::custom)
}

/// Wall-clock milliseconds since the Unix epoch.
pub(crate) fn now_millis<E: StoreFault>() -> Result<u64, E> {
    u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| E::invalid("clock precedes epoch"))?
            .as_millis(),
    )
    .map_err(|_| E::invalid("timestamp overflow"))
}

/// Quote one SQL string literal for an SDK filter.
pub(crate) fn literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

pub(crate) fn check_project_read<E: StoreFault>(
    original: &Arc<SnapshotContext>,
    admission: &ProjectReadAdmission<'_>,
    module: ProjectReadModule,
) -> Result<(), E> {
    original.check()?;
    if admission.module() != module {
        return Err(E::WRONG_ADMISSION);
    }
    if !Arc::ptr_eq(original, admission.request()?.snapshot()) {
        return Err(E::DIFFERENT_REQUEST);
    }
    Ok(())
}

pub(crate) fn check_project_write<E: StoreFault>(
    original: &Arc<SnapshotContext>,
    admission: &ProjectWriteAdmission<'_>,
    allowed: &[ProjectWriteOperation],
) -> Result<(), E> {
    original.check()?;
    if !allowed.contains(&admission.operation()) {
        return Err(E::WRONG_ADMISSION);
    }
    if !Arc::ptr_eq(original, admission.request()?.snapshot()) {
        return Err(E::DIFFERENT_REQUEST);
    }
    Ok(())
}

pub(crate) fn project_id<E: StoreFault>(scope: &PublicationScope) -> Result<ProjectId, E> {
    match scope.owner() {
        StoreOwner::Project { project_id } => Ok(*project_id),
        _ => Err(E::WRONG_ADMISSION),
    }
}

pub(crate) fn uri<E: StoreFault>(scope: &PublicationScope, relative: &Path) -> Result<String, E> {
    scope
        .runtime_root()
        .join(relative)
        .into_os_string()
        .into_string()
        .map_err(|_| E::invalid("non-Unicode corpus path"))
}

/// Select the admitted authoritative URI without filesystem capture.
pub(crate) enum Selection {
    Local { path: PathBuf, uri: String },
    Remote(RemoteRecordStorage),
}
impl Selection {
    /// `module` names the corpus directory under the runtime root.
    pub(crate) fn resolve<E: StoreFault>(
        remote: Option<RemoteRecordStorage>,
        scope: &PublicationScope,
        module: &str,
    ) -> Result<Self, E> {
        if let Some(remote) = remote {
            return Ok(Self::Remote(remote));
        }
        let relative = Path::new(module).join("index.lance");
        let path = scope.runtime_root().join(&relative);
        let uri = uri::<E>(scope, &relative)?;
        Ok(Self::Local { path, uri })
    }
    pub(crate) fn uri(&self) -> &str {
        match self {
            Self::Local { uri, .. } => uri,
            Self::Remote(storage) => &storage.uri,
        }
    }
}

/// Serialize one local corpus write from its current SDK pin through commit.
/// This lock is an operation guard, never filesystem identity or authorization.
pub(crate) fn local_writer_lock(original: &SnapshotContext, corpus: &Path) -> io::Result<FileLock> {
    original.check()?;
    let parent = corpus.parent().ok_or(io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(parent)?;
    original.check()?;
    let guard = FileLock::acquire_in_existing_parent_until(
        &parent.join("writer.lock"),
        original.deadline(),
        original.cancellation(),
    )?;
    original.check()?;
    Ok(guard)
}

pub(crate) enum StorageBinding {
    Local,
    Remote(RemoteRecordStorage),
}
impl StorageBinding {
    /// Bind continuations and deferred writes to the actual table, including an
    /// S3 endpoint that cannot be represented by the bucket URI alone.
    pub(crate) fn corpus_key(&self, uri: &str) -> String {
        match self {
            Self::Remote(storage) => storage.corpus_key.clone(),
            Self::Local => format!("{:x}", Sha256::digest(uri.as_bytes())),
        }
    }
    pub(crate) fn transport_expired(&self) -> bool {
        matches!(self, Self::Remote(storage) if storage.check().is_err())
    }
}

/// Stop read-only SDK work with its original caller. Do not use around a commit:
/// once publication starts, its actual outcome and recovery receipt must be retained.
pub(crate) async fn read<T>(
    original: &SnapshotContext,
    work: impl Future<Output = T>,
) -> io::Result<T> {
    original.check()?;
    let deadline = async {
        if let Some(deadline) = original.deadline() {
            tokio::time::sleep_until(deadline.into()).await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        biased;
        () = original.cancellation().cancelled() => Err(io::ErrorKind::Interrupted.into()),
        () = deadline => Err(io::ErrorKind::TimedOut.into()),
        result = work => { original.check()?; Ok(result) },
    }
}

pub(crate) fn params(storage: &RemoteRecordStorage) -> Result<ObjectStoreParams, BranchError> {
    // The SDK imports these environment options even over explicit options.
    // Fail closed instead of extending a commit's retries or enabling HTTP.
    let configured = StorageOptions(storage.storage_options.as_ref().clone());
    let effective = StorageOptions::new(configured.0.clone());
    validate_transport_options(&configured, &effective)?;
    Ok(ObjectStoreParams {
        aws_credentials: Some(Arc::clone(&storage.credentials)),
        storage_options_accessor: Some(Arc::new(StorageOptionsAccessor::with_static_options(
            storage.storage_options.as_ref().clone(),
        ))),
        ..Default::default()
    })
}

fn validate_transport_options(
    configured: &StorageOptions,
    effective: &StorageOptions,
) -> Result<(), BranchError> {
    if effective.0.get("allow_http") != configured.0.get("allow_http")
        || effective.client_retry_timeout() != configured.client_retry_timeout()
    {
        return Err(BranchError::from(lance::Error::invalid_input(
            "S3 environment overrides the authorized HTTP or request retry policy",
        )));
    }
    Ok(())
}

pub(crate) async fn renew_snapshot(
    original: &Arc<SnapshotContext>,
    pin: &graphit_data::lance_branch_store::BranchSnapshot,
    previous: &StorageBinding,
    storage: RemoteRecordStorage,
) -> Result<
    (
        graphit_data::lance_branch_store::BranchSnapshot,
        StorageBinding,
    ),
    BranchError,
> {
    if previous.corpus_key(pin.corpus_uri()) != storage.corpus_key {
        return Err(BranchError::RecoveryBinding);
    }
    storage
        .check()
        .map_err(|e| BranchError::from(lance::Error::io(e.to_string())))?;
    let renewed = read(original, pin.with_store_params(params(&storage)?))
        .await
        .map_err(|e| BranchError::from(lance::Error::io(e.to_string())))??;
    storage
        .check()
        .map_err(|e| BranchError::from(lance::Error::io(e.to_string())))?;
    Ok((renewed, StorageBinding::Remote(storage)))
}

/// The SDK owns conditional creation and optimistic commits; no local mirror or lock.
pub(crate) async fn open_remote(
    original: &Arc<SnapshotContext>,
    storage: &RemoteRecordStorage,
    schema: Arc<Schema>,
    create: bool,
) -> Result<Option<LanceBranchStore>, BranchError> {
    let before = || {
        original
            .check()
            .and_then(|_| storage.check())
            .map_err(|error| BranchError::from(lance::Error::io(error.to_string())))
    };
    before()?;
    let params = params(storage)?;
    let delegate = commit_handler_from_url(&storage.uri, &Some(params.clone())).await?;
    let load = || LanceBranchStore::open(&storage.uri, Arc::clone(&schema), Some(params.clone()));
    match read(original, load())
        .await
        .map_err(|e| BranchError::from(lance::Error::io(e.to_string())))?
    {
        Ok(store) => {
            before()?;
            return Ok(Some(store));
        }
        Err(BranchError::Sdk(error))
            if matches!(error.as_ref(), lance::Error::DatasetNotFound { .. }) => {}
        Err(error) => return Err(error),
    }
    before()?;
    if !create {
        return Ok(None);
    }
    let result = Box::pin(
        InsertBuilder::new(&storage.uri)
            .with_params(&WriteParams {
                mode: WriteMode::Create,
                store_params: Some(params.clone()),
                commit_handler: Some(Arc::clone(&delegate)),
                skip_auto_cleanup: true,
                ..Default::default()
            })
            .execute(vec![arrow_array::RecordBatch::new_empty(Arc::clone(
                &schema,
            ))]),
    )
    .await;
    match result {
        Ok(_) => (),
        // Another client may have created the same empty table concurrently.
        Err(lance::Error::DatasetAlreadyExists { .. }) => (),
        Err(error) => return Err(error.into()),
    }
    before()?;
    let store = read(original, load())
        .await
        .map_err(|e| BranchError::from(lance::Error::io(e.to_string())))??;
    before()?;
    Ok(Some(store))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sdk_environment_cannot_weaken_authorized_transport_policy() {
        let configured = StorageOptions(std::collections::HashMap::from([
            ("allow_http".into(), "false".into()),
            ("client_retry_timeout".into(), "17".into()),
        ]));
        assert!(validate_transport_options(&configured, &configured).is_ok());
        for (key, value) in [("allow_http", "true"), ("client_retry_timeout", "999")] {
            let mut effective = configured.clone();
            effective.0.insert(key.into(), value.into());
            assert!(validate_transport_options(&configured, &effective).is_err());
        }
    }
    #[test]
    fn local_corpus_writers_exclude_only_the_same_corpus() {
        use graphit_core::file_lock::Cancellation;
        use std::time::{Duration, Instant};
        let temp = tempfile::tempdir().unwrap();
        let original = SnapshotContext::new(
            Instant::now() + Duration::from_secs(5),
            Cancellation::default(),
        );
        let memory = temp.path().join("memory/index.lance");
        let task = temp.path().join("task/index.lance");
        let held_memory = local_writer_lock(&original, &memory).unwrap();
        let held_task = local_writer_lock(&original, &task).unwrap();
        assert_eq!(
            FileLock::try_acquire(memory.parent().unwrap().join("writer.lock"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::WouldBlock
        );
        assert!(
            !memory.exists() && !task.exists(),
            "locking must not create a dataset"
        );
        drop(held_memory);
        let reacquired = local_writer_lock(&original, &memory).unwrap();
        drop((reacquired, held_task));
    }
    #[test]
    fn local_corpus_writer_wait_keeps_original_deadline_and_cancellation() {
        use graphit_core::file_lock::Cancellation;
        use std::time::{Duration, Instant};
        let temp = tempfile::tempdir().unwrap();
        let corpus = temp.path().join("memory/index.lance");
        let original = SnapshotContext::new(
            Instant::now() + Duration::from_secs(5),
            Cancellation::default(),
        );
        let held = local_writer_lock(&original, &corpus).unwrap();
        let timed = SnapshotContext::new(
            Instant::now() + Duration::from_millis(20),
            Cancellation::default(),
        );
        assert_eq!(
            local_writer_lock(&timed, &corpus).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        let cancelled = Cancellation::default();
        cancelled.cancel();
        let stopped = SnapshotContext::new(Instant::now() + Duration::from_secs(5), cancelled);
        assert_eq!(
            local_writer_lock(&stopped, &corpus).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert!(!corpus.exists());
        drop(held);
    }
}
