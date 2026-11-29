//! Secret document I/O: bounded reads, writer locks and owner-only atomic writes.
use crate::{
    file_io::SnapshotContext,
    local_files::{WriteMode, write_atomic},
};
use secrecy::zeroize::Zeroizing;
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};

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
