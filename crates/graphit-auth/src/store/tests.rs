use super::*;
use crate::profile::{
    AiService, LocalDevice, LocalExecution, ProviderConfig, ProviderKind, S3Location, S3Source,
};
use tempfile::TempDir;

fn config(device_id: u32) -> ProviderConfig {
    let execution = LocalExecution {
        device: LocalDevice::Cpu,
        device_id,
    };
    ProviderConfig {
        kind: ProviderKind::Local {
            allow_aws_credential_chain: false,
            broker: None,
        },
        embedding: AiService::Local(execution),
        rerank: AiService::Disabled,
        s3: S3Location {
            bucket: None,
            region: None,
            endpoint: None,
            prefix: None,
            source: S3Source::LocalCredentials,
        },
    }
}
fn store(temp: &TempDir) -> AuthStore {
    AuthStore::new(temp.path(), ProfileLimits::default()).unwrap()
}

#[test]
fn missing_file_is_an_empty_document() {
    let temp = TempDir::new().unwrap();
    let snapshot = store(&temp).load().unwrap();
    assert!(!snapshot.was_present());
    assert!(snapshot.document().providers().is_empty());
    assert!(!temp.path().join(AUTH_FILE).exists());
}

#[test]
fn the_cache_sees_its_own_writes_and_reads_the_file_once() {
    let temp = TempDir::new().unwrap();
    let store = store(&temp);
    let before = store.load().unwrap();
    assert_eq!(
        store
            .mutate(|doc| doc.add_provider("local".into(), config(0), 1))
            .unwrap(),
        AuthPublicationEffect::Applied
    );
    // Old snapshots stay immutable; new loads see the write.
    assert!(before.document().provider("local").is_none());
    let after = store.load().unwrap();
    assert!(after.was_present());
    assert!(after.document().provider("local").is_some());
    // The file is not re-read on later loads.
    std::fs::write(temp.path().join(AUTH_FILE), b"not json").unwrap();
    assert!(store.load().unwrap().document().provider("local").is_some());
    // A fresh store reads what is on disk.
    assert!(
        AuthStore::new(temp.path(), ProfileLimits::default())
            .unwrap()
            .load()
            .is_err()
    );
}

#[test]
fn writes_persist_and_last_write_wins() {
    let temp = TempDir::new().unwrap();
    let store = store(&temp);
    store
        .mutate(|doc| doc.add_provider("local".into(), config(0), 1))
        .unwrap();
    let revision = store.load().unwrap().document().revision();
    store
        .mutate(|doc| doc.update_provider("local", config(1), 2))
        .unwrap();
    store
        .mutate(|doc| doc.update_provider("local", config(2), 3))
        .unwrap();
    let reread = AuthStore::new(temp.path(), ProfileLimits::default())
        .unwrap()
        .load()
        .unwrap();
    let document = reread.document();
    assert_eq!(document.revision(), revision + 2);
    assert_eq!(
        document.provider("local").unwrap().config(),
        &config(2),
        "the last update wins"
    );
}

#[test]
fn identical_documents_are_unchanged_and_failed_mutations_write_nothing() {
    let temp = TempDir::new().unwrap();
    let store = store(&temp);
    store
        .mutate(|doc| doc.add_provider("local".into(), config(0), 1))
        .unwrap();
    let bytes = std::fs::read(temp.path().join(AUTH_FILE)).unwrap();
    assert_eq!(
        store.mutate(|_| Ok(())).unwrap(),
        AuthPublicationEffect::Unchanged
    );
    assert_eq!(
        store
            .mutate(|doc| doc.add_provider("local".into(), config(1), 2))
            .unwrap_err(),
        AuthStoreError::Profile(ProfileError::Conflict)
    );
    assert_eq!(std::fs::read(temp.path().join(AUTH_FILE)).unwrap(), bytes);
}

#[cfg(unix)]
#[test]
fn auth_json_is_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let temp = TempDir::new().unwrap();
    store(&temp)
        .mutate(|doc| doc.add_provider("local".into(), config(0), 1))
        .unwrap();
    let mode = std::fs::metadata(temp.path().join(AUTH_FILE))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn one_refresh_per_profile_at_a_time() {
    let temp = TempDir::new().unwrap();
    let store = store(&temp);
    let first = store.try_refresh("me").unwrap();
    assert!(store.try_refresh("me").is_none());
    assert!(store.try_refresh("other").is_some());
    drop(first);
    assert!(store.try_refresh("me").is_some());
}

#[test]
fn subscribers_see_applied_publications_only() {
    let temp = TempDir::new().unwrap();
    let store = store(&temp);
    let mut changes = store.subscribe();
    assert!(!changes.has_changed().unwrap());
    store
        .mutate(|doc| doc.add_provider("local".into(), config(0), 1))
        .unwrap();
    assert!(changes.has_changed().unwrap());
    let seen = *changes.borrow_and_update();
    // An identical document and a failed mutation publish nothing.
    store.mutate(|_| Ok(())).unwrap();
    store
        .mutate(|doc| doc.add_provider("local".into(), config(1), 2))
        .unwrap_err();
    assert!(!changes.has_changed().unwrap());
    store
        .mutate(|doc| doc.update_provider("local", config(1), 3))
        .unwrap();
    assert!(changes.has_changed().unwrap());
    assert_eq!(*changes.borrow_and_update(), seen + 1);
}
