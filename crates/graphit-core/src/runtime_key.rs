//! The daemon's runtime secret (daemon/mcp.key): created at start, kept in memory,
//! removed on stop. The daemon singleton lock guarantees a single owner.
use crate::{
    file_io::SnapshotContext,
    local_files::{WriteMode, write_atomic},
};
use secrecy::zeroize::Zeroizing;
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::RwLock,
};

pub const RUNTIME_PRIVATE_NAMES: [&str; 1] = ["mcp.key"];
const KEY: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeKeyError {
    Invalid,
    Limit,
    Conflict,
    Busy,
    Cancelled,
    Deadline,
    Io,
}
impl std::fmt::Display for RuntimeKeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Invalid => "invalid runtime key or private access",
            Self::Limit => "runtime key limit exceeded",
            Self::Conflict => "runtime key content changed",
            Self::Busy => "runtime key owner busy",
            Self::Cancelled => "runtime key operation cancelled",
            Self::Deadline => "runtime key deadline exceeded",
            Self::Io => "runtime key I/O failed",
        })
    }
}
impl std::error::Error for RuntimeKeyError {}
impl From<io::Error> for RuntimeKeyError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::Interrupted => Self::Cancelled,
            io::ErrorKind::TimedOut => Self::Deadline,
            io::ErrorKind::FileTooLarge => Self::Limit,
            io::ErrorKind::WouldBlock => Self::Busy,
            io::ErrorKind::InvalidData | io::ErrorKind::AlreadyExists | io::ErrorKind::NotFound => {
                Self::Conflict
            }
            io::ErrorKind::PermissionDenied | io::ErrorKind::InvalidInput => Self::Invalid,
            _ => Self::Io,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeKeyEffect {
    NotApplied,
    Applied,
}

struct KeyState {
    generation: u64,
    present: bool,
}
pub struct RuntimeKeyOwner {
    root: PathBuf,
    key_path: PathBuf,
    secret: Zeroizing<[u8; KEY]>,
    state: RwLock<KeyState>,
}

/// A borrow of the process secret, bound to its owner generation.
pub struct RuntimeKeyBorrow<'a> {
    owner: &'a RuntimeKeyOwner,
    generation: u64,
}
impl RuntimeKeyBorrow<'_> {
    pub fn root(&self) -> &Path {
        self.owner.root()
    }
    pub fn recheck(&self, original: &SnapshotContext) -> Result<(), RuntimeKeyError> {
        original.check()?;
        let state = self.owner.state.read().map_err(|_| RuntimeKeyError::Io)?;
        if !state.present || self.generation != state.generation {
            return Err(RuntimeKeyError::Conflict);
        }
        Ok(())
    }
    pub fn secret(&self, original: &SnapshotContext) -> Result<&[u8; KEY], RuntimeKeyError> {
        self.recheck(original)?;
        Ok(&self.owner.secret)
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

impl RuntimeKeyOwner {
    /// Write a fresh key (0600). The caller holds the daemon singleton lock.
    pub fn start(root: PathBuf, original: &SnapshotContext) -> Result<Self, RuntimeKeyError> {
        original.check()?;
        let directory = root.join("daemon");
        match graphit_fs::create_private_directory(&directory) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        let key_path = directory.join("mcp.key");
        let secret = entropy()?;
        write_atomic(&key_path, &secret[..], WriteMode::Secret)?;
        Ok(Self {
            root,
            key_path,
            secret,
            state: RwLock::new(KeyState {
                generation: 1,
                present: true,
            }),
        })
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    /// Constant-time comparison of a presented key with the live key.
    pub fn matches(&self, presented: &[u8]) -> bool {
        let present = self.state.read().is_ok_and(|state| state.present);
        let same_length = presented.len() == self.secret.len();
        let difference = self
            .secret
            .iter()
            .zip(presented.iter().chain(std::iter::repeat(&0)))
            .fold(0u8, |acc, (a, b)| acc | (a ^ b));
        present && same_length && difference == 0
    }
    pub fn check(
        &self,
        original: &SnapshotContext,
    ) -> Result<RuntimeKeyBorrow<'_>, RuntimeKeyError> {
        original.check()?;
        let state = self.state.read().map_err(|_| RuntimeKeyError::Io)?;
        if !state.present {
            return Err(RuntimeKeyError::Conflict);
        }
        Ok(RuntimeKeyBorrow {
            owner: self,
            generation: state.generation,
        })
    }
    pub fn remove(&self, original: &SnapshotContext) -> Result<RuntimeKeyEffect, RuntimeKeyError> {
        original.check()?;
        let mut state = self.state.write().map_err(|_| RuntimeKeyError::Io)?;
        if !state.present {
            return Err(RuntimeKeyError::Conflict);
        }
        match fs::remove_file(&self.key_path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        state.present = false;
        state.generation += 1;
        Ok(RuntimeKeyEffect::Applied)
    }
}

/// Read the daemon key written by [`RuntimeKeyOwner::start`]; `None` when absent.
pub fn read_runtime_key(root: &Path) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
    let original = SnapshotContext::service(Default::default());
    crate::private_document::read(&root.join("daemon/mcp.key"), KEY, &original)
}

fn entropy() -> Result<Zeroizing<[u8; KEY]>, RuntimeKeyError> {
    let mut random = Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut *random).map_err(|_| RuntimeKeyError::Io)?;
    let mut secret = Zeroizing::new([0; KEY]);
    hex::encode_to_slice(*random, &mut *secret).map_err(|_| RuntimeKeyError::Io)?;
    Ok(secret)
}
#[cfg(test)]
mod tests;
