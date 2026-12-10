//! The local corpus: one document per project version, refreshed incrementally from a per-file
//! cache keyed by size, modification time and content digest.

use crate::declaration::{Declarations, is_interface};
use crate::extract::{self, EXTRACTOR_VERSION, FileExtract, MAX_FILE_BYTES, Marker};
use crate::model::{DOCUMENT_FORMAT, Item, Kind, MAX_EVIDENCE, MeshDocument, ProjectRef};
use graphit_core::ignore_rules::IgnoreScope;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Debug, Default, Serialize, Deserialize)]
struct FileCache {
    extractor: u32,
    files: BTreeMap<String, CachedFile>,
}

#[derive(Debug, Serialize, Deserialize)]
struct CachedFile {
    len: u64,
    modified: i128,
    sha256: String,
    #[serde(default)]
    extract: FileExtract,
}

/// The files the mesh reads: every `.gitignore` (and Git's excludes) with `.astignore`, like the
/// code graph, but documentation directories included, since API contracts often live there.
pub fn scope(root: &Path, brand_directory: &str) -> io::Result<IgnoreScope> {
    let brand = format!("{}/", brand_directory.trim_end_matches('/'));
    IgnoreScope::load(root, "", Some(".astignore"), &[".git/", brand.as_str()])
}

/// Where a project's documents and caches live, normally `<project runtime>/mesh`.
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

pub struct Refresh {
    pub document: MeshDocument,
    /// Whether the document's content differs from the stored one.
    pub changed: bool,
    pub files_read: usize,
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

    fn cache_path(&self, version: &str) -> PathBuf {
        self.directory.join(format!("{}.files.json", stem(version)))
    }

    pub fn load(&self, version: &str) -> io::Result<Option<MeshDocument>> {
        read_json(&self.document_path(version))
    }

    /// Every stored version's document.
    pub fn documents(&self) -> io::Result<Vec<MeshDocument>> {
        let entries = match std::fs::read_dir(&self.directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut documents = Vec::new();
        for entry in entries {
            let path = entry?.path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.ends_with(".json")
                && !name.ends_with(".files.json")
                && let Some(document) = read_json::<MeshDocument>(&path)?
            {
                documents.push(document);
            }
        }
        documents.sort_by(|a, b| a.version.cmp(&b.version));
        Ok(documents)
    }

    pub fn remove(&self, version: &str) -> io::Result<()> {
        for path in [self.document_path(version), self.cache_path(version)] {
            match std::fs::remove_file(path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
        Ok(())
    }

    /// Re-reads changed files of the checkout under `scope` and rebuilds the version's document.
    pub fn refresh(
        &self,
        scope: &IgnoreScope,
        declarations: &Path,
        project: ProjectRef,
        version: &str,
        commit: Option<String>,
    ) -> io::Result<Refresh> {
        let root = scope.root().to_owned();
        let mut cache: FileCache = read_json(&self.cache_path(version))?.unwrap_or_default();
        if cache.extractor != EXTRACTOR_VERSION {
            cache = FileCache {
                extractor: EXTRACTOR_VERSION,
                files: BTreeMap::new(),
            };
        }
        let mut files = BTreeMap::new();
        let mut files_read = 0;
        walk(scope, &root, Path::new(""), &mut |relative, metadata| {
            let modified = metadata
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos() as i128);
            let len = metadata.len();
            if let Some(cached) = cache.files.remove(relative) {
                if cached.len == len && cached.modified == modified {
                    files.insert(relative.to_owned(), cached);
                    return Ok(());
                }
                let bytes = read_file(&root.join(relative))?;
                let sha256 = hex::encode(Sha256::digest(&bytes));
                if sha256 == cached.sha256 {
                    files.insert(
                        relative.to_owned(),
                        CachedFile {
                            len,
                            modified,
                            ..cached
                        },
                    );
                    return Ok(());
                }
                files_read += 1;
                files.insert(
                    relative.to_owned(),
                    read(relative, &bytes, len, modified, sha256),
                );
                return Ok(());
            }
            let bytes = read_file(&root.join(relative))?;
            let sha256 = hex::encode(Sha256::digest(&bytes));
            files_read += 1;
            files.insert(
                relative.to_owned(),
                read(relative, &bytes, len, modified, sha256),
            );
            Ok(())
        })?;
        let declarations = Declarations::load(declarations)?;
        let extracts: Vec<&FileExtract> = files.values().map(|f| &f.extract).collect();
        let mut document = build(project, version, commit, &extracts, &declarations);
        let previous = self.load(version)?;
        let changed = previous.as_ref().is_none_or(|p| {
            p.digest != document.digest
                || p.project != document.project
                || p.commit != document.commit
        });
        if let Some(previous) = previous.filter(|p| p.digest == document.digest) {
            document.generated_at = previous.generated_at;
        }
        std::fs::create_dir_all(&self.directory)?;
        write_json(
            &self.cache_path(version),
            &FileCache {
                extractor: EXTRACTOR_VERSION,
                files,
            },
        )?;
        if changed {
            write_json(&self.document_path(version), &document)?;
        }
        Ok(Refresh {
            document,
            changed,
            files_read,
        })
    }
}

fn read(relative: &str, bytes: &[u8], len: u64, modified: i128, sha256: String) -> CachedFile {
    let extract = std::str::from_utf8(bytes)
        .map(|text| extract::extract(relative, text))
        .unwrap_or_default();
    CachedFile {
        len,
        modified,
        sha256,
        extract,
    }
}

fn read_file(path: &Path) -> io::Result<Vec<u8>> {
    std::fs::read(path)
}

fn walk(
    scope: &IgnoreScope,
    root: &Path,
    directory: &Path,
    visit: &mut impl FnMut(&str, &std::fs::Metadata) -> io::Result<()>,
) -> io::Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(root.join(directory))?.collect::<Result<_, _>>()?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name();
        let relative = directory.join(&name);
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            if scope.should_descend(&relative)? {
                walk(&scope.child(&name)?, root, &relative, visit)?;
            }
            continue;
        }
        let Some(text) = relative.to_str() else {
            continue;
        };
        let relative_text = text.replace('\\', "/");
        if !file_type.is_file()
            || !extract::is_candidate(&relative_text)
            || scope.is_ignored(&relative, false)?
        {
            continue;
        }
        let metadata = entry.metadata()?;
        if metadata.len() > MAX_FILE_BYTES {
            continue;
        }
        visit(&relative_text, &metadata)?;
    }
    Ok(())
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> io::Result<Option<T>> {
    match std::fs::read(path) {
        // A cache or document written by another format is rebuilt, never fatal.
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).ok()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn write_json(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let temporary = path.with_extension("tmp");
    std::fs::write(&temporary, serde_json::to_vec(value)?)?;
    std::fs::rename(&temporary, path)
}

/// Folds per-file extracts and the checkout's declarations into one document.
pub fn build(
    project: ProjectRef,
    version: &str,
    commit: Option<String>,
    extracts: &[&FileExtract],
    declarations: &Declarations,
) -> MeshDocument {
    let mut locks = BTreeMap::new();
    let mut protos = BTreeMap::new();
    let mut markers = Vec::new();
    for extract in extracts {
        locks.extend(extract.locks.iter().map(|(k, v)| (k.clone(), v.clone())));
        protos.extend(
            extract
                .proto_packages
                .iter()
                .map(|(k, v)| (k.clone(), v.clone())),
        );
        markers.extend(extract.markers.iter().copied());
    }
    let serves_graphql = markers.contains(&Marker::GraphqlServer);
    let serves_http = markers.contains(&Marker::HttpServer);
    let mut all: Vec<Item> = Vec::new();
    for extract in extracts {
        all.extend(extract.items.iter().cloned());
        all.extend(
            extract
                .contract_interfaces
                .iter()
                .filter(|item| match item.kind {
                    Kind::Http => serves_http,
                    Kind::Graphql => serves_graphql,
                    _ => true,
                })
                .cloned(),
        );
    }
    for item in &mut all {
        if item.kind == Kind::Package
            && !is_interface(item.role)
            && let Some(resolved) = locks.get(&item.identity)
        {
            item.attributes
                .insert("resolved".to_owned(), resolved.clone());
        }
        if item.kind == Kind::Grpc {
            qualify_grpc(item, &protos);
        }
    }
    all.retain(|item| !declarations.ignore.iter().any(|rule| rule.matches(item)));
    all.extend(declarations.items());
    let mut interfaces = merge(all.iter().filter(|i| is_interface(i.role)).cloned());
    let mut dependencies = merge(all.iter().filter(|i| !is_interface(i.role)).cloned());
    // Reading a table the system owns is internal.
    let owned: Vec<String> = interfaces
        .iter()
        .filter(|i| i.kind == Kind::Database)
        .map(|i| i.identity.clone())
        .collect();
    dependencies
        .retain(|d| d.kind != Kind::Database || !owned.contains(&d.identity) || d.target.is_some());
    interfaces.sort_by(|a, b| sort_key(a).cmp(&sort_key(b)));
    dependencies.sort_by(|a, b| sort_key(a).cmp(&sort_key(b)));
    let mut aliases: Vec<String> = declarations
        .aliases
        .iter()
        .map(|a| a.trim().to_ascii_lowercase())
        .filter(|a| !a.is_empty())
        .collect();
    aliases.sort();
    aliases.dedup();
    let digest = {
        let canonical = serde_json::to_vec(&(&project, &aliases, &interfaces, &dependencies))
            .expect("mesh items serialize");
        hex::encode(Sha256::digest(canonical))
    };
    MeshDocument {
        format: DOCUMENT_FORMAT.to_owned(),
        project,
        version: version.to_owned(),
        commit,
        generated_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        digest,
        aliases,
        interfaces,
        dependencies,
    }
}

fn sort_key(
    item: &Item,
) -> (
    Kind,
    &str,
    crate::model::Role,
    Option<&crate::model::Target>,
) {
    item.key()
}

fn qualify_grpc(item: &mut Item, protos: &BTreeMap<String, String>) {
    let Some((service, method)) = item.identity.split_once('/') else {
        return;
    };
    if service.contains('.') {
        return;
    }
    if let Some(package) = protos.get(service) {
        item.identity = format!("{package}.{service}/{method}");
        item.attributes
            .insert("package".to_owned(), package.clone());
    }
}

/// Merges items describing the same fact: evidence and attributes are joined, the strongest
/// origin and confidence win.
fn merge(items: impl Iterator<Item = Item>) -> Vec<Item> {
    let mut merged: Vec<Item> = Vec::new();
    for item in items {
        match merged.iter_mut().find(|m| m.key() == item.key()) {
            Some(existing) => {
                for evidence in item.evidence {
                    if existing.evidence.len() < MAX_EVIDENCE
                        && !existing.evidence.contains(&evidence)
                    {
                        existing.evidence.push(evidence);
                    }
                }
                for (key, value) in item.attributes {
                    existing.attributes.entry(key).or_insert(value);
                }
                if item.origin > existing.origin {
                    existing.origin = item.origin;
                    if item.note.is_some() {
                        existing.note = item.note;
                    }
                }
                existing.confidence = existing.confidence.min(item.confidence);
                if existing.version.is_none() {
                    existing.version = item.version;
                }
            }
            None => merged.push(item),
        }
    }
    for item in &mut merged {
        item.evidence.sort();
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Origin, Role};

    fn project() -> ProjectRef {
        ProjectRef {
            id: "p1".into(),
            name: "orders".into(),
        }
    }

    fn scope(root: &Path) -> IgnoreScope {
        IgnoreScope::load(root, "", Some(".astignore"), &[".git/"]).unwrap()
    }

    #[test]
    fn refresh_reads_changed_files_only_and_applies_declarations() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("vendor")).unwrap();
        std::fs::write(root.join(".gitignore"), "vendor/\n").unwrap();
        std::fs::write(
            root.join("src/app.js"),
            "const app = express();\napp.get('/orders/:id', h);\nfetch('http://payments/pay', { method: 'POST' });\n",
        )
        .unwrap();
        std::fs::write(root.join("vendor/x.js"), "app.get('/vendored', h);").unwrap();
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"orders","dependencies":{"left-pad":"^1.3.0"}}"#,
        )
        .unwrap();
        let store = Store::new(dir.path().join("mesh"));
        let first = store
            .refresh(
                &scope(&root),
                &root.join(".graphit/mesh.yaml"),
                project(),
                "feature/x",
                None,
            )
            .unwrap();
        assert!(first.changed);
        assert_eq!(first.files_read, 2);
        let ids: Vec<_> = first
            .document
            .interfaces
            .iter()
            .map(|i| i.identity.as_str())
            .collect();
        assert!(ids.contains(&"GET /orders/{}"), "{ids:?}");
        assert!(!ids.iter().any(|i| i.contains("vendored")));
        assert!(
            first
                .document
                .dependencies
                .iter()
                .any(|d| d.identity == "POST /pay")
        );

        let second = store
            .refresh(
                &scope(&root),
                &root.join(".graphit/mesh.yaml"),
                project(),
                "feature/x",
                None,
            )
            .unwrap();
        assert!(!second.changed);
        assert_eq!(second.files_read, 0);
        assert_eq!(second.document.generated_at, first.document.generated_at);

        std::fs::create_dir_all(root.join(".graphit")).unwrap();
        std::fs::write(
            root.join(".graphit/mesh.yaml"),
            "aliases: [Orders-Svc]\nconsumes:\n  - kind: topic\n    identity: kafka:stock.reserved\n    origin: agent\nignore:\n  - kind: http\n    identity: POST /pay\n",
        )
        .unwrap();
        let third = store
            .refresh(
                &scope(&root),
                &root.join(".graphit/mesh.yaml"),
                project(),
                "feature/x",
                None,
            )
            .unwrap();
        assert!(third.changed);
        assert_eq!(third.document.aliases, ["orders-svc"]);
        assert!(
            !third
                .document
                .dependencies
                .iter()
                .any(|d| d.identity == "POST /pay")
        );
        let topic = third
            .document
            .dependencies
            .iter()
            .find(|d| d.kind == Kind::Topic)
            .unwrap();
        assert_eq!(
            (topic.role, topic.origin),
            (Role::Subscribes, Origin::Agent)
        );
        assert_eq!(store.load("feature/x").unwrap().unwrap(), third.document);
        assert_eq!(store.documents().unwrap().len(), 1);
        store.remove("feature/x").unwrap();
        assert!(store.documents().unwrap().is_empty());
    }

    #[test]
    fn contracts_need_a_server_and_grpc_is_qualified() {
        let schema = extract::extract(
            "api/openapi.yaml",
            "openapi: 3.0.0\npaths:\n  /x:\n    get: {}\n",
        );
        let proto = extract::extract(
            "proto/o.proto",
            "package shop.v1;\nservice OrderService {\n  rpc Get(A) returns (B);\n}\n",
        );
        let server = extract::extract(
            "main.go",
            "import \"grpc\"\npb.RegisterOrderServiceServer(s, x)\n",
        );
        let lock = extract::extract(
            "Cargo.lock",
            "[[package]]\nname = \"serde\"\nversion = \"1.0.200\"\n",
        );
        let manifest = extract::extract(
            "Cargo.toml",
            "[package]\nname = \"x\"\n[dependencies]\nserde = \"1\"\n",
        );
        let declarations = Declarations::default();
        let client_only = build(project(), "main", None, &[&schema, &proto], &declarations);
        assert!(client_only.interfaces.is_empty());
        let served = build(
            project(),
            "main",
            None,
            &[&schema, &proto, &server, &lock, &manifest],
            &declarations,
        );
        let ids: Vec<_> = served
            .interfaces
            .iter()
            .map(|i| i.identity.as_str())
            .collect();
        assert!(ids.contains(&"shop.v1.OrderService/*"), "{ids:?}");
        assert!(!ids.contains(&"GET /x"), "no HTTP server marker");
        let serde = served
            .dependencies
            .iter()
            .find(|d| d.identity == "cargo:serde")
            .unwrap();
        assert_eq!(
            serde.attributes.get("resolved").map(String::as_str),
            Some("1.0.200")
        );
    }
}
