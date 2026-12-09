//! What one live graph's captures carry from revision to revision: parsed Parquet footers
//! and decoded relationship CSRs, keyed by the file they came from (path, length and
//! modification time). Shard files are written once under fresh names, so an incremental
//! revision reuses everything it did not rewrite and reads only the files it added. No open
//! file is kept: each capture still opens its own, and obsolete shards can be removed.
use crate::{
    error::{DataReadError, Result},
    parquet::ParquetMetadata,
};
use graphit_core::artifact_store::CapturedSourceFile;
use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex},
    time::SystemTime,
};

/// One immutable file's identity.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct FileKey {
    path: Arc<str>,
    length: u64,
    modified: SystemTime,
}
impl FileKey {
    pub(crate) fn of(path: &Arc<str>, file: &CapturedSourceFile) -> Result<Self> {
        Ok(Self {
            path: Arc::clone(path),
            length: file.len(),
            modified: file.last_modified()?,
        })
    }
}

/// One relationship member's CSR: its two files, where it starts in each and its extent.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct CsrKey {
    pub(crate) indices: FileKey,
    pub(crate) indices_offset: u64,
    pub(crate) indptr: FileKey,
    pub(crate) indptr_offset: u64,
    pub(crate) rows: u64,
    pub(crate) sources: u64,
    pub(crate) targets: u64,
}

/// A validated CSR in the member's own coordinates; row bases are applied when used, so a
/// revision that moves a shard's rows still reuses it.
pub(crate) struct Csr {
    pub(crate) pointers: Vec<u64>,
    pub(crate) targets: Vec<u64>,
}

/// Shared by the successive captures of one graph directory.
#[derive(Default)]
pub struct CaptureCarry {
    footers: Mutex<HashMap<FileKey, Arc<ParquetMetadata>>>,
    csrs: Mutex<HashMap<CsrKey, Arc<Csr>>>,
    #[cfg(test)]
    pub(crate) reused: std::sync::atomic::AtomicUsize,
}
fn poisoned<T>(_: T) -> DataReadError {
    DataReadError::Source(std::io::Error::other("capture carry poisoned"))
}
impl CaptureCarry {
    pub(crate) fn footer(&self, key: &FileKey) -> Result<Option<Arc<ParquetMetadata>>> {
        let found = self.footers.lock().map_err(poisoned)?.get(key).cloned();
        #[cfg(test)]
        if found.is_some() {
            self.reused
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        Ok(found)
    }
    pub(crate) fn keep_footer(&self, key: FileKey, footer: &Arc<ParquetMetadata>) -> Result<()> {
        self.footers
            .lock()
            .map_err(poisoned)?
            .insert(key, Arc::clone(footer));
        Ok(())
    }
    pub(crate) fn csr(&self, key: &CsrKey) -> Result<Option<Arc<Csr>>> {
        let found = self.csrs.lock().map_err(poisoned)?.get(key).cloned();
        #[cfg(test)]
        if found.is_some() {
            self.reused
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        Ok(found)
    }
    pub(crate) fn keep_csr(&self, key: CsrKey, csr: Csr) -> Result<Arc<Csr>> {
        let csr = Arc::new(csr);
        self.csrs
            .lock()
            .map_err(poisoned)?
            .insert(key, Arc::clone(&csr));
        Ok(csr)
    }
    /// Forget files the current revision no longer declares.
    pub(crate) fn retain(&self, paths: &BTreeSet<&str>) -> Result<()> {
        self.footers
            .lock()
            .map_err(poisoned)?
            .retain(|key, _| paths.contains(&*key.path));
        self.csrs.lock().map_err(poisoned)?.retain(|key, _| {
            paths.contains(&*key.indices.path) && paths.contains(&*key.indptr.path)
        });
        Ok(())
    }
}
