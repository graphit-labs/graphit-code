//! The local corpus: the last document of each project version this machine has seen, so a
//! version that is not checked out right now still answers. The mesh file in the checkout is the
//! source of truth; a stored document is only its latest reading.

use crate::file::MeshFile;
use crate::model::{MeshDocument, ProjectRef};
use sha2::{Digest, Sha256};
use std::io;
use std::path::{Path, PathBuf};

/// Where a project's documents live, normally `<project runtime>/mesh`.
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
    let digest = hex::encode(&Sha256::digest(version.as_bytes())[..4]);
    format!("{safe}-{digest}")
}

/// The time a document is generated at, as documents write it.
pub fn timestamp() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

pub struct Refresh {
    pub document: MeshDocument,
    /// Whether the document's content differs from the stored one.
    pub changed: bool,
}

impl Store {
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
        }
    }

    fn document_path(&self, version: &str) -> PathBuf {
        self.directory.join(format!("{}.json", stem(version)))
    }

    pub fn load(&self, version: &str) -> io::Result<Option<MeshDocument>> {
        match std::fs::read(self.document_path(version)) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes).ok()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Every stored version's document; one written by another format is skipped.
    pub fn documents(&self) -> io::Result<Vec<MeshDocument>> {
        let entries = match std::fs::read_dir(&self.directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut documents = Vec::new();
        for entry in entries {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == "json")
                && let Ok(bytes) = std::fs::read(&path)
                && let Ok(document) = serde_json::from_slice::<MeshDocument>(&bytes)
                && document.format == crate::model::DOCUMENT_FORMAT
            {
                documents.push(document);
            }
        }
        documents.sort_by(|a, b| a.version.cmp(&b.version));
        Ok(documents)
    }

    pub fn remove(&self, version: &str) -> io::Result<()> {
        match std::fs::remove_file(self.document_path(version)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// Reads the checkout's mesh file into the version's document, keeping the stored one (and
    /// its time) when nothing changed.
    pub fn refresh(
        &self,
        file: &Path,
        project: ProjectRef,
        version: &str,
        commit: Option<String>,
    ) -> io::Result<Refresh> {
        let mesh = MeshFile::load(file)?;
        let document = mesh.document(project, version, commit, timestamp());
        if let Some(stored) = self.load(version)?
            && stored.digest == document.digest
            && stored.project == document.project
            && stored.commit == document.commit
        {
            return Ok(Refresh {
                document: stored,
                changed: false,
            });
        }
        std::fs::create_dir_all(&self.directory)?;
        let path = self.document_path(version);
        let temporary = path.with_extension("json.tmp");
        std::fs::write(&temporary, serde_json::to_vec(&document)?)?;
        std::fs::rename(&temporary, &path)?;
        Ok(Refresh {
            document,
            changed: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_stores_each_version_and_keeps_an_unchanged_document() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mesh.yaml");
        std::fs::write(
            &file,
            "provides:\n  - kind: topic\n    identity: kafka:orders.created\n",
        )
        .unwrap();
        let store = Store::new(dir.path().join("store"));
        let project = ProjectRef {
            id: "orders".into(),
            name: "orders".into(),
        };
        let first = store.refresh(&file, project.clone(), "main", None).unwrap();
        assert!(first.changed);
        let second = store.refresh(&file, project.clone(), "main", None).unwrap();
        assert!(!second.changed);
        assert_eq!(second.document.generated_at, first.document.generated_at);
        store
            .refresh(&file, project.clone(), "feature/x", None)
            .unwrap();
        assert_eq!(store.documents().unwrap().len(), 2);
        std::fs::write(&file, "").unwrap();
        assert!(store.refresh(&file, project, "main", None).unwrap().changed);
        store.remove("feature/x").unwrap();
        assert_eq!(store.documents().unwrap().len(), 1);
    }
}
