use super::*;
use crate::file_lock::Cancellation;
use std::time::{Duration, Instant};
fn original() -> SnapshotContext {
    SnapshotContext::new(
        Instant::now() + Duration::from_secs(10),
        Cancellation::default(),
    )
}
fn fixture() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("installation");
    drop(graphit_fs::create_private_directory(&root).unwrap());
    (temp, root)
}
fn failure<T>(result: Result<T, RuntimeKeyError>) -> RuntimeKeyError {
    result.err().expect("must fail")
}

#[test]
fn real_owner_has_private_random_secret() {
    let (_temp, root) = fixture();
    let request = original();
    let owner = RuntimeKeyOwner::start(root.clone(), &request).unwrap();
    let key = owner.check(&request).unwrap();
    assert!(
        key.secret(&request)
            .unwrap()
            .iter()
            .all(u8::is_ascii_hexdigit)
    );
    assert_eq!(
        fs::read(root.join("daemon/mcp.key")).unwrap(),
        key.secret(&request).unwrap().as_slice()
    );
    let file = fs::File::open(root.join("daemon/mcp.key")).unwrap();
    graphit_fs::verify_private_file(&file).unwrap();
}

#[test]
fn removal_invalidates_borrows_and_allows_restart() {
    let (_temp, root) = fixture();
    let request = original();
    let owner = RuntimeKeyOwner::start(root.clone(), &request).unwrap();
    let old = owner.check(&request).unwrap();
    assert_eq!(
        read_runtime_key(&root).unwrap().unwrap().as_slice(),
        old.secret(&request).unwrap().as_slice()
    );
    assert_eq!(owner.remove(&request), Ok(RuntimeKeyEffect::Applied));
    assert_eq!(old.recheck(&request), Err(RuntimeKeyError::Conflict));
    assert_eq!(failure(owner.check(&request)), RuntimeKeyError::Conflict);
    assert!(!root.join("daemon/mcp.key").exists());
    assert!(read_runtime_key(&root).unwrap().is_none());
    drop(owner);
    let restarted = RuntimeKeyOwner::start(root, &request).unwrap();
    restarted.check(&request).unwrap();
}

#[test]
fn original_cancellation_is_preserved() {
    let (_temp, root) = fixture();
    let request = original();
    let owner = RuntimeKeyOwner::start(root.clone(), &request).unwrap();
    request.cancellation().cancel();
    assert_eq!(owner.remove(&request), Err(RuntimeKeyError::Cancelled));
    assert!(root.join("daemon/mcp.key").exists());
    owner.check(&original()).unwrap();
}

#[cfg(unix)]
#[test]
fn configured_installation_symlink_is_supported() {
    use std::os::unix::fs::symlink;
    let (temp, root) = fixture();
    let alias = temp.path().join("selected");
    symlink(&root, &alias).unwrap();
    let request = original();
    let owner = RuntimeKeyOwner::start(alias, &request).unwrap();
    owner.check(&request).unwrap();
    assert_eq!(owner.remove(&request), Ok(RuntimeKeyEffect::Applied));
    assert!(!root.join("daemon/mcp.key").exists());
}
