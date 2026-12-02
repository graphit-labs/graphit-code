//! `<global>/auth.json`: read once into memory, written atomically (owner-only), last write wins.
//!
//! One process owns an installation at a time (the daemon or an auth CLI command, under the
//! daemon singleton lock), so the in-memory copy is the current document.
use crate::profile::{AuthDocument, ProfileError, ProfileLimits};
use graphit_core::local_files::{WriteMode, write_atomic};
use secrecy::zeroize::Zeroizing;
use std::{
    collections::BTreeSet,
    fmt,
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
};

pub const AUTH_FILE: &str = "auth.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthStoreError {
    Io(io::ErrorKind),
    Profile(ProfileError),
}
impl fmt::Display for AuthStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(kind) => write!(f, "auth.json I/O failed: {kind}"),
            Self::Profile(error) => error.fmt(f),
        }
    }
}
impl std::error::Error for AuthStoreError {}
impl From<io::Error> for AuthStoreError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.kind())
    }
}
impl From<ProfileError> for AuthStoreError {
    fn from(error: ProfileError) -> Self {
        Self::Profile(error)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthPublicationEffect {
    Applied,
    Unchanged,
}

/// One immutable view of auth.json.
#[derive(Clone)]
pub struct AuthSnapshot {
    document: Arc<AuthDocument>,
    bytes: Arc<Option<Zeroizing<Vec<u8>>>>,
}
impl AuthSnapshot {
    pub fn document(&self) -> &AuthDocument {
        &self.document
    }
    /// Whether auth.json existed when this view was read.
    pub fn was_present(&self) -> bool {
        self.bytes.is_some()
    }
}

pub struct AuthStore {
    root: PathBuf,
    limits: ProfileLimits,
    cache: RwLock<Option<AuthSnapshot>>,
    write: Mutex<()>,
    refreshing: Mutex<BTreeSet<String>>,
    /// Counts applied publications, so owners can react to sign-in, sign-out and
    /// provider changes without polling the file.
    changes: tokio::sync::watch::Sender<u64>,
}
impl AuthStore {
    /// `root` is the installation's global directory holding auth.json.
    pub fn new(root: impl Into<PathBuf>, limits: ProfileLimits) -> Result<Self, AuthStoreError> {
        drop(AuthDocument::new(limits)?);
        Ok(Self {
            root: root.into(),
            limits,
            cache: RwLock::new(None),
            write: Mutex::new(()),
            refreshing: Mutex::new(BTreeSet::new()),
            changes: tokio::sync::watch::Sender::new(0),
        })
    }
    /// Observe applied publications; the value is a change counter.
    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changes.subscribe()
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn path(&self) -> PathBuf {
        self.root.join(AUTH_FILE)
    }
    pub(crate) fn maximum_encoded_bytes(&self) -> usize {
        self.limits.bytes
    }

    /// The current document; auth.json is read only on first use.
    pub fn load(&self) -> Result<AuthSnapshot, AuthStoreError> {
        if let Some(snapshot) = self.cache.read().map_err(poisoned)?.as_ref() {
            return Ok(snapshot.clone());
        }
        let mut cache = self.cache.write().map_err(poisoned)?;
        if let Some(snapshot) = cache.as_ref() {
            return Ok(snapshot.clone());
        }
        let snapshot = self.read()?;
        *cache = Some(snapshot.clone());
        Ok(snapshot)
    }

    fn read(&self) -> Result<AuthSnapshot, AuthStoreError> {
        let bytes = match File::open(self.path()) {
            Ok(file) => {
                let mut bytes = Zeroizing::new(Vec::new());
                file.take((self.limits.bytes as u64).saturating_add(1))
                    .read_to_end(&mut bytes)?;
                if bytes.len() > self.limits.bytes {
                    return Err(ProfileError::Limit.into());
                }
                Some(bytes)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        let document = match &bytes {
            Some(bytes) => AuthDocument::decode(bytes, self.limits)?,
            None => AuthDocument::new(self.limits)?,
        };
        Ok(AuthSnapshot {
            document: Arc::new(document),
            bytes: Arc::new(bytes),
        })
    }

    /// Apply `mutation` to the current document, write it and update the cache.
    pub fn mutate(
        &self,
        mutation: impl FnOnce(&mut AuthDocument) -> Result<(), ProfileError>,
    ) -> Result<AuthPublicationEffect, AuthStoreError> {
        let _write = self.write.lock().map_err(poisoned)?;
        let current = self.load()?;
        let mut document = match current.bytes.as_ref() {
            Some(bytes) => AuthDocument::decode(bytes, self.limits)?,
            None => AuthDocument::new(self.limits)?,
        };
        mutation(&mut document)?;
        document.check_one_sign_in()?;
        let body = document.encode()?;
        if current.bytes.as_deref().map(|b| b.as_slice()) == Some(body.as_slice()) {
            return Ok(AuthPublicationEffect::Unchanged);
        }
        if body.len() > self.limits.bytes {
            return Err(ProfileError::Limit.into());
        }
        write_atomic(&self.path(), &body, WriteMode::Secret)?;
        *self.cache.write().map_err(poisoned)? = Some(AuthSnapshot {
            document: Arc::new(document),
            bytes: Arc::new(Some(body)),
        });
        self.changes
            .send_modify(|count| *count = count.wrapping_add(1));
        Ok(AuthPublicationEffect::Applied)
    }

    /// Mark `profile` as refreshing; `None` when a refresh is already running.
    pub(crate) fn try_refresh(&self, profile: &str) -> Option<RefreshGuard<'_>> {
        let mut refreshing = self.refreshing.lock().ok()?;
        refreshing.insert(profile.to_owned()).then(|| RefreshGuard {
            store: self,
            profile: profile.to_owned(),
        })
    }
}

pub(crate) struct RefreshGuard<'a> {
    store: &'a AuthStore,
    profile: String,
}
impl Drop for RefreshGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut refreshing) = self.store.refreshing.lock() {
            refreshing.remove(&self.profile);
        }
    }
}

fn poisoned<T>(_: T) -> AuthStoreError {
    AuthStoreError::Io(io::ErrorKind::Other)
}

#[cfg(test)]
mod tests;
