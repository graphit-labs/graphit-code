//! Owner-only creation for secret files. Unix sets 0600/0700 at creation;
//! Windows relies on the ACL inherited from the user profile.
use std::{fs::File, io, path::Path};

/// Exclusively create a directory (0700 on Unix) and return a handle to it.
pub fn create_private_directory(path: &Path) -> io::Result<File> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_BACKUP_SEMANTICS is required to open a directory handle.
        options.custom_flags(0x0200_0000);
    }
    options.open(path)
}

/// Exclusively create a read/write file (0600 on Unix).
pub fn create_private_file(path: &Path) -> io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

/// Reject a Unix file readable by group or others. Always succeeds on Windows.
pub fn verify_private_file(file: &File) -> io::Result<()> {
    owner_only(&file.metadata()?)
}

/// Path form of [`verify_private_file`] (follows links).
pub fn verify_private_file_path(path: &Path) -> io::Result<()> {
    owner_only(&std::fs::metadata(path)?)
}

/// Owner-only check for a directory path (follows links).
pub fn verify_private_database_directory_path(path: &Path) -> io::Result<()> {
    owner_only(&std::fs::metadata(path)?)
}

// The database names below are kept for the Broker's SQLite store.
pub fn create_private_database_file(path: &Path) -> io::Result<File> {
    create_private_file(path)
}
pub fn create_private_database_directory(path: &Path) -> io::Result<File> {
    create_private_directory(path)
}

fn owner_only(metadata: &std::fs::Metadata) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.mode() & 0o077 != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    #[cfg(not(unix))]
    let _ = metadata;
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{fs, io::Write, os::unix::fs::MetadataExt};

    #[test]
    fn private_creation_is_exclusive_and_owner_only() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("control");
        let directory = create_private_directory(&root).unwrap();
        assert_eq!(directory.metadata().unwrap().mode() & 0o7777, 0o700);
        let mut file = create_private_file(&root.join("stage")).unwrap();
        assert_eq!(file.metadata().unwrap().mode() & 0o7777, 0o600);
        file.write_all(b"fixture").unwrap();
        verify_private_file(&file).unwrap();
        assert!(create_private_directory(&root).is_err());
        assert!(create_private_file(&root.join("stage")).is_err());
        assert_eq!(fs::read(root.join("stage")).unwrap(), b"fixture");
    }
}
