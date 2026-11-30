//! One injection per host session and event: claims are empty files named by a key hash.
use graphit_hub::agents::Dedupe;
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::Path,
    time::{Duration, SystemTime},
};

/// Two configs that fire for the same host event do so within this window.
const WINDOW: Duration = Duration::from_secs(30);
/// Claims older than this are pruned.
const RETENTION: Duration = Duration::from_secs(7 * 24 * 3600);

/// A dedupe key and how long it holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Claim {
    pub key: String,
    pub window: Option<Duration>,
}
impl Claim {
    pub fn new(policy: Dedupe, key: String) -> Self {
        Self {
            key,
            window: (policy == Dedupe::Window).then_some(WINDOW),
        }
    }
}

/// True when this caller is the first to claim `claim` (or the window expired). Any I/O
/// failure admits the caller: a duplicate context is better than a missing one.
pub fn claim(dir: &Path, claim: &Claim) -> bool {
    match try_claim(dir, claim) {
        Ok(admitted) => admitted,
        Err(_) => true,
    }
}

fn try_claim(dir: &Path, claim: &Claim) -> io::Result<bool> {
    fs::create_dir_all(dir)?;
    let name = hex::encode(&Sha256::digest(claim.key.as_bytes())[..16]);
    let path = dir.join(name);
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
    {
        Ok(_) => {
            prune(dir);
            Ok(true)
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let age = fs::metadata(&path)?
                .modified()?
                .elapsed()
                .unwrap_or_default();
            if claim.window.is_some_and(|window| age > window) {
                fs::File::options()
                    .write(true)
                    .open(&path)?
                    .set_modified(SystemTime::now())?;
                return Ok(true);
            }
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

fn prune(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age > RETENTION);
        if old {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_claim_is_refused_until_its_window_expires() {
        let dir = tempfile::tempdir().unwrap();
        let once = Claim::new(Dedupe::Session, "copilot|s1|sessionStart".into());
        assert!(claim(dir.path(), &once));
        assert!(!claim(dir.path(), &once));
        let other = Claim::new(Dedupe::Session, "copilot|s2|sessionStart".into());
        assert!(claim(dir.path(), &other));

        let window = Claim {
            key: "claude|s1|SessionStart".into(),
            window: Some(Duration::ZERO),
        };
        assert!(claim(dir.path(), &window));
        std::thread::sleep(Duration::from_millis(20));
        assert!(claim(dir.path(), &window), "an expired window admits again");
    }

    #[test]
    fn an_unusable_claim_directory_admits_the_caller() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("not-a-directory");
        fs::write(&file, b"").unwrap();
        let key = Claim::new(Dedupe::Session, "k".into());
        assert!(claim(&file, &key));
        assert!(claim(&file, &key));
    }
}
