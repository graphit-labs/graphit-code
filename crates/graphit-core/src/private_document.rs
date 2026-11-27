//! Secret document I/O: bounded reads, writer locks and owner-only atomic writes.
use crate::{
    file_io::SnapshotContext,
    file_lock::FileLock,
    local_files::{WriteMode, write_atomic},
};
use secrecy::zeroize::Zeroizing;
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};

pub(crate) fn validate_limit(limit: usize) -> io::Result<()> {
    if limit == 0 || limit.checked_add(1).is_none() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(())
}

/// Read at most `limit` bytes; absence is `None`.
pub(crate) fn read(
    path: &Path,
    limit: usize,
    original: &SnapshotContext,
) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
    original.check()?;
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Zeroizing::new(Vec::new());
    file.take((limit as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(Some(bytes))
}

pub(crate) fn lock(path: &Path, original: &SnapshotContext, shared: bool) -> io::Result<FileLock> {
    original.check()?;
    if shared {
        FileLock::acquire_shared_until(path, original.deadline(), original.cancellation())
    } else {
        FileLock::acquire_in_existing_parent_until(
            path,
            original.deadline(),
            original.cancellation(),
        )
    }
}

pub(crate) fn try_lock(path: &Path, original: &SnapshotContext) -> io::Result<Option<FileLock>> {
    original.check()?;
    match FileLock::try_acquire(path) {
        Ok(lock) => Ok(Some(lock)),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(None),
        Err(error) => Err(error),
    }
}

/// Owner-only atomic replacement; the caller holds the writer lock.
pub(crate) fn write(
    path: &Path,
    body: &[u8],
    limit: usize,
    original: &SnapshotContext,
) -> io::Result<()> {
    original.check()?;
    if body.len() > limit {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    write_atomic(path, body, WriteMode::Secret)
}
