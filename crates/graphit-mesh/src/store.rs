//! The local history: every revision of each project version this machine has recorded, so a
//! version that is not checked out right now still answers and an old state can be read again.
//! The mesh file in the checkout is the source of truth; reading one that changed adds a
//! revision, and no revision is ever rewritten.

use crate::file::MeshFile;
use crate::history::{self, Change, RevisionRef};
use crate::model::{MeshDocument, ProjectRef};
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const REVISION_FORMAT: &str = "graphit.mesh.revision/v1";

/// Where a project's revisions live, normally `<project runtime>/mesh`: a directory per
/// version, a file per revision.
#[derive(Clone, Debug)]
pub struct Store {
    directory: PathBuf,
}

/// File-name-safe stem of a version (branch names carry slashes).
fn stem(version: &str) -> String {
    let safe: String = version
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{safe}-{}", short(version))
}

fn short(text: &str) -> String {
    hex::encode(&Sha256::digest(text.as_bytes())[..4])
}

/// The time a document is generated at, as documents write it.
pub fn timestamp() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// One recorded state of a project version's mesh.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revision {
    format: String,
    #[serde(flatten)]
    pub at: RevisionRef,
    /// What changed from the revision before.
    pub changes: Vec<Change>,
    pub document: MeshDocument,
}

pub struct Refresh {
    pub document: MeshDocument,
    /// Whether the mesh file changed since this checkout was last read.
    pub changed: bool,
}

impl Store {
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
        }
    }

    /// The revision numbers in a version's directory, oldest first.
    fn numbers(directory: &Path) -> io::Result<Vec<u64>> {
        let entries = match std::fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut numbers = Vec::new();
        for entry in entries {
            if let Some(number) = entry?
                .file_name()
                .to_str()
                .and_then(|name| name.strip_suffix(".json")?.parse().ok())
            {
                numbers.push(number);
            }
        }
        numbers.sort_unstable();
        Ok(numbers)
    }

    fn path(directory: &Path, number: u64) -> PathBuf {
        directory.join(format!("{number:08}.json"))
    }

    fn load(directory: &Path, number: u64) -> io::Result<Revision> {
        let revision: Revision =
            serde_json::from_slice(&std::fs::read(Self::path(directory, number))?)?;
        if revision.format != REVISION_FORMAT || revision.at.revision != number {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(revision)
    }

    /// The last revision of a version's directory recorded by `at` (the latest without it).
    fn last(directory: &Path, at: Option<&str>) -> io::Result<Option<Revision>> {
        for number in Self::numbers(directory)?.into_iter().rev() {
            let revision = Self::load(directory, number)?;
            if at.is_none_or(|at| revision.at.recorded_at.as_str() <= at) {
                return Ok(Some(revision));
            }
        }
        Ok(None)
    }

    fn directories(&self) -> io::Result<Vec<PathBuf>> {
        let entries = match std::fs::read_dir(&self.directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut directories = Vec::new();
        for entry in entries {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                directories.push(entry.path());
            }
        }
        Ok(directories)
    }

    /// Every version's document, as of `at` or the latest, in version order.
    pub fn documents(&self, at: Option<&str>) -> io::Result<Vec<MeshDocument>> {
        let mut documents = Vec::new();
        for directory in self.directories()? {
            documents.extend(Self::last(&directory, at)?.map(|revision| revision.document));
        }
        documents.sort_by(|a, b| a.version.cmp(&b.version));
        Ok(documents)
    }

    /// The version's revision as of `at`, or the latest.
    pub fn revision(&self, version: &str, at: Option<&str>) -> io::Result<Option<Revision>> {
        Self::last(&self.directory.join(stem(version)), at)
    }

    /// Every revision of a version, oldest first.
    pub fn revisions(&self, version: &str) -> io::Result<Vec<Revision>> {
        Self::all(&self.directory.join(stem(version)))
    }

    fn all(directory: &Path) -> io::Result<Vec<Revision>> {
        Self::numbers(directory)?
            .into_iter()
            .map(|number| Self::load(directory, number))
            .collect()
    }

    /// Every version with its revisions, oldest first, in version order.
    pub fn history(&self) -> io::Result<Vec<(String, Vec<Revision>)>> {
        let mut versions = Vec::new();
        for directory in self.directories()? {
            let revisions = Self::all(&directory)?;
            if let Some(last) = revisions.last() {
                versions.push((last.document.version.clone(), revisions));
            }
        }
        versions.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(versions)
    }

    /// Reads the checkout's mesh file and records a revision when it changed. Two checkouts of
    /// one version each add a revision when their own file changes, not every time the other
    /// one is read.
    pub fn refresh(
        &self,
        file: &Path,
        project: ProjectRef,
        version: &str,
        commit: Option<String>,
    ) -> io::Result<Refresh> {
        let document = MeshFile::load(file)?.document(project, version, commit, timestamp());
        let directory = self.directory.join(stem(version));
        let seen = directory.join(format!("{}.seen", short(&file.to_string_lossy())));
        if std::fs::read_to_string(&seen).is_ok_and(|digest| digest == document.digest) {
            return Ok(Refresh {
                document,
                changed: false,
            });
        }
        std::fs::create_dir_all(&directory)?;
        self.append(&directory, &document)?;
        let mut temporary = tempfile::NamedTempFile::new_in(&directory)?;
        temporary.write_all(document.digest.as_bytes())?;
        temporary.persist(&seen).map_err(|error| error.error)?;
        Ok(Refresh {
            document,
            changed: true,
        })
    }

    /// Adds `document` after the latest revision, unless it says the same.
    fn append(&self, directory: &Path, document: &MeshDocument) -> io::Result<()> {
        loop {
            let latest = Self::last(directory, None)?;
            let mut now = Utc::now();
            let mut number = 1;
            if let Some(latest) = &latest {
                if latest.document.digest == document.digest {
                    return Ok(());
                }
                number = latest.at.revision + 1;
                // Later than the one before even when the clock went back.
                if let Ok(before) = DateTime::parse_from_rfc3339(&latest.at.recorded_at) {
                    now = now.max(before.with_timezone(&Utc) + TimeDelta::microseconds(1));
                }
            }
            let revision = Revision {
                format: REVISION_FORMAT.to_owned(),
                at: RevisionRef {
                    revision: number,
                    recorded_at: history::moment(now),
                },
                changes: history::compare(latest.as_ref().map(|r| &r.document), Some(document)),
                document: document.clone(),
            };
            let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
            serde_json::to_writer(&mut temporary, &revision)?;
            temporary.as_file().sync_all()?;
            match temporary.persist_noclobber(Self::path(directory, number)) {
                Ok(_) => return Ok(()),
                // Another process recorded this number first: compare with it and try again.
                Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.error),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORDERS: &str = "provides:\n  - kind: topic\n    identity: kafka:orders.created\n";
    const STOCK: &str = "provides:\n  - kind: topic\n    identity: kafka:stock.changed\n";

    fn project() -> ProjectRef {
        ProjectRef {
            id: "orders".into(),
            name: "orders".into(),
        }
    }

    #[test]
    fn every_change_adds_a_revision_and_none_is_rewritten() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mesh.yaml");
        let store = Store::new(dir.path().join("store"));
        let read = |version: &str| store.refresh(&file, project(), version, None).unwrap();
        std::fs::write(&file, ORDERS).unwrap();
        assert!(read("main").changed);
        assert!(!read("main").changed);
        read("feature/x");
        assert_eq!(store.documents(None).unwrap().len(), 2);
        let first = std::fs::read(Store::path(&store.directory.join(stem("main")), 1)).unwrap();
        std::fs::write(&file, STOCK).unwrap();
        assert!(read("main").changed);
        std::fs::write(&file, ORDERS).unwrap();
        assert!(read("main").changed);

        let revisions = store.revisions("main").unwrap();
        let numbers: Vec<u64> = revisions.iter().map(|r| r.at.revision).collect();
        assert_eq!(numbers, [1, 2, 3]);
        assert!(revisions.is_sorted_by(|a, b| a.at.recorded_at < b.at.recorded_at));
        assert_eq!(revisions[1].changes.len(), 2);
        assert_eq!(
            std::fs::read(Store::path(&store.directory.join(stem("main")), 1)).unwrap(),
            first
        );
        // The past answers with what was recorded then.
        let then = store.documents(Some(&revisions[1].at.recorded_at)).unwrap();
        let main = then.iter().find(|d| d.version == "main").unwrap();
        assert_eq!(main.interfaces[0].identity, "kafka:stock.changed");
        assert!(
            store
                .documents(Some("2020-01-01T00:00:00.000000Z"))
                .unwrap()
                .is_empty()
        );
        assert_eq!(store.history().unwrap().len(), 2);
    }

    #[test]
    fn two_checkouts_of_a_version_do_not_take_turns_adding_revisions() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("store"));
        let (a, b) = (dir.path().join("a.yaml"), dir.path().join("b.yaml"));
        std::fs::write(&a, ORDERS).unwrap();
        std::fs::write(&b, STOCK).unwrap();
        for _ in 0..3 {
            for file in [&a, &b] {
                let read = store.refresh(file, project(), "main", None).unwrap();
                assert_eq!(read.document.interfaces.len(), 1);
            }
        }
        assert_eq!(store.revisions("main").unwrap().len(), 2);
        // `a` catches up with `b`: nothing new to record.
        std::fs::write(&a, STOCK).unwrap();
        store.refresh(&a, project(), "main", None).unwrap();
        assert_eq!(store.revisions("main").unwrap().len(), 2);
    }

    #[test]
    fn concurrent_writers_never_take_the_same_number() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("store"));
        std::thread::scope(|scope| {
            for writer in 0..4 {
                let (store, file) = (&store, dir.path().join(format!("{writer}.yaml")));
                scope.spawn(move || {
                    for step in 0..5 {
                        std::fs::write(
                            &file,
                            format!("description: writer {writer} step {step}\n"),
                        )
                        .unwrap();
                        store.refresh(&file, project(), "main", None).unwrap();
                    }
                });
            }
        });
        let numbers: Vec<u64> = store
            .revisions("main")
            .unwrap()
            .iter()
            .map(|r| r.at.revision)
            .collect();
        assert_eq!(numbers, (1..=20).collect::<Vec<u64>>());
    }
}
