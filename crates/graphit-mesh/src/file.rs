//! `mesh.yaml` in the project's brand directory (`.graphit/mesh.yaml`): the system's whole
//! service mesh, kept current by agents as they write, edit and read the code, and by people
//! through the UI or the CLI. It lives in the checkout, so every branch has its own mesh and each
//! change is reviewed with the code it describes.

use crate::identity;
use crate::model::{
    DOCUMENT_FORMAT, Evidence, External, Item, Kind, MAX_EVIDENCE, MeshDocument, Origin,
    ProjectRef, Role, Target,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io;
use std::path::Path;

/// The mesh file, inside the project's brand directory.
pub const FILE_NAME: &str = "mesh.yaml";

const HEADER: &str = "# Graphit service mesh of this system: what it provides and what it consumes from other\n\
# systems and resources. Agents keep it current as they work; see docs/guides/mesh.md.\n";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeshFile {
    /// What this system is for, in one sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Host names and service names other systems use for this one (`orders-svc`,
    /// `orders.internal`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub provides: Vec<Entry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub consumes: Vec<Entry>,
    /// Systems outside Graphit that `consumes` targets.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub externals: Vec<External>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub kind: Kind,
    pub identity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    /// A package version or version constraint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The system a dependency points at; resources and interfaces have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Target>,
    #[serde(default, skip_serializing_if = "is_agent")]
    pub origin: Origin,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<FileEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

fn is_agent(origin: &Origin) -> bool {
    *origin == Origin::Agent
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileEvidence {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_line: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Provides,
    Consumes,
}

impl Side {
    pub fn default_role(self, kind: Kind) -> Role {
        match (self, kind) {
            (Side::Provides, Kind::Http | Kind::Grpc | Kind::Graphql) => Role::Serves,
            (Side::Provides, Kind::Topic) => Role::Publishes,
            (Side::Provides, Kind::Package) => Role::Exports,
            (Side::Provides, Kind::Database | Kind::Resource) => Role::Owns,
            (Side::Consumes, Kind::Http | Kind::Grpc | Kind::Graphql) => Role::Calls,
            (Side::Consumes, Kind::Topic) => Role::Subscribes,
            (Side::Consumes, Kind::Package) => Role::Links,
            (Side::Consumes, Kind::Database) => Role::Reads,
            (Side::Consumes, Kind::Resource) => Role::Uses,
        }
    }

    pub fn accepts(self, role: Role) -> bool {
        is_interface(role) == (self == Side::Provides)
    }
}

pub fn is_interface(role: Role) -> bool {
    matches!(
        role,
        Role::Serves | Role::Publishes | Role::Owns | Role::Exports
    )
}

/// The node a target names, as an entry is compared: `None` for an entry without one.
fn target_key(target: Option<&Target>) -> Option<String> {
    target.and_then(Target::node)
}

impl Entry {
    pub fn item(&self, side: Side) -> Item {
        let role = self
            .role
            .filter(|role| side.accepts(*role))
            .unwrap_or_else(|| side.default_role(self.kind));
        Item {
            kind: self.kind,
            identity: identity::normalise(self.kind, &self.identity),
            role,
            version: self.version.clone().filter(|v| !v.is_empty()),
            target: self.target.clone(),
            origin: self.origin,
            evidence: self
                .evidence
                .iter()
                .map(|e| Evidence {
                    path: e.path.clone(),
                    start_line: e.line.unwrap_or(1),
                    end_line: e.end_line.or(e.line).unwrap_or(1),
                })
                .take(MAX_EVIDENCE)
                .collect(),
            note: self.note.clone(),
        }
    }

    /// Whether two entries record the same fact: kind, identity and target.
    pub fn same(&self, kind: Kind, identity: &str, target: Option<&str>) -> bool {
        self.kind == kind
            && identity::normalise(self.kind, &self.identity) == identity::normalise(kind, identity)
            && target_key(self.target.as_ref()).as_deref() == target
    }
}

impl MeshFile {
    /// Reads a mesh file; a missing file records nothing yet.
    pub fn load(path: &Path) -> io::Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    pub fn parse(text: &str) -> io::Result<Self> {
        if text.trim().is_empty() {
            return Ok(Self::default());
        }
        serde_saphyr::from_str(text).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{FILE_NAME} is not valid: {error}"),
            )
        })
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        std::fs::create_dir_all(parent)?;
        let text = serde_saphyr::to_string(self).map_err(io::Error::other)?;
        let temporary = parent.join(".mesh.yaml.tmp");
        std::fs::write(&temporary, format!("{HEADER}{text}"))?;
        std::fs::rename(&temporary, path)
    }

    pub fn is_empty(&self) -> bool {
        self.provides.is_empty() && self.consumes.is_empty() && self.externals.is_empty()
    }

    pub fn entries_mut(&mut self, side: Side) -> &mut Vec<Entry> {
        match side {
            Side::Provides => &mut self.provides,
            Side::Consumes => &mut self.consumes,
        }
    }

    /// Adds or replaces the entry for the same kind, identity and target.
    pub fn upsert(&mut self, side: Side, entry: Entry) {
        let key = target_key(entry.target.as_ref());
        let entries = self.entries_mut(side);
        match entries
            .iter_mut()
            .find(|existing| existing.same(entry.kind, &entry.identity, key.as_deref()))
        {
            Some(existing) => *existing = entry,
            None => entries.push(entry),
        }
    }

    /// Removes entries of `kind` and `identity`, only the one pointing at `target` when given;
    /// returns how many were removed.
    pub fn remove(
        &mut self,
        side: Side,
        kind: Kind,
        identity: &str,
        target: Option<&str>,
    ) -> usize {
        let entries = self.entries_mut(side);
        let before = entries.len();
        entries.retain(|existing| {
            let key = target_key(existing.target.as_ref());
            !(existing.same(kind, identity, key.as_deref())
                && target.is_none_or(|target| key.as_deref() == Some(target)))
        });
        before - entries.len()
    }

    /// Adds an outside system, or merges its name, aliases and note into the one with its id.
    pub fn upsert_external(&mut self, external: External) {
        match self.externals.iter_mut().find(|e| e.id == external.id) {
            Some(existing) => {
                existing.name = external.name;
                for alias in external.aliases {
                    if !existing.aliases.contains(&alias) {
                        existing.aliases.push(alias);
                    }
                }
                existing.aliases.sort();
                if external.note.is_some() {
                    existing.note = external.note;
                }
            }
            None => {
                self.externals.push(external);
                self.externals.sort_by(|a, b| a.id.cmp(&b.id));
            }
        }
    }

    /// Whether a dependency still points at the outside system `id`.
    pub fn uses_external(&self, id: &str) -> bool {
        self.consumes
            .iter()
            .any(|e| e.target.as_ref().and_then(|t| t.external.as_deref()) == Some(id))
    }

    pub fn items(&self) -> impl Iterator<Item = Item> + '_ {
        self.provides
            .iter()
            .map(|d| d.item(Side::Provides))
            .chain(self.consumes.iter().map(|d| d.item(Side::Consumes)))
    }

    /// The document of one project version: what the mesh file records, in canonical order.
    pub fn document(
        &self,
        project: ProjectRef,
        version: &str,
        commit: Option<String>,
        generated_at: String,
    ) -> MeshDocument {
        let mut interfaces = Vec::new();
        let mut dependencies = Vec::new();
        for item in self.items() {
            if is_interface(item.role) {
                interfaces.push(item);
            } else {
                dependencies.push(item);
            }
        }
        let order = |a: &Item, b: &Item| {
            (a.kind, &a.identity, a.target.as_ref()).cmp(&(b.kind, &b.identity, b.target.as_ref()))
        };
        interfaces.sort_by(order);
        dependencies.sort_by(order);
        let mut aliases: Vec<String> = self
            .aliases
            .iter()
            .map(|a| a.to_ascii_lowercase())
            .collect();
        aliases.sort();
        aliases.dedup();
        let mut externals = self.externals.clone();
        externals.sort_by(|a, b| a.id.cmp(&b.id));
        let description = self.description.clone().filter(|d| !d.trim().is_empty());
        let digest = {
            let content = serde_json::json!({
                "description": description, "aliases": aliases, "externals": externals,
                "interfaces": interfaces, "dependencies": dependencies,
            });
            hex::encode(Sha256::digest(content.to_string().as_bytes()))
        };
        MeshDocument {
            format: DOCUMENT_FORMAT.to_owned(),
            project,
            version: version.to_owned(),
            commit,
            generated_at,
            digest,
            description,
            aliases,
            externals,
            interfaces,
            dependencies,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_normalise_and_round_trip() {
        let text = r#"
description: Order management
aliases: [Orders-Svc]
provides:
  - kind: http
    identity: get /orders/:id
    evidence: [{ path: src/routes.rs, line: 4 }]
consumes:
  - kind: http
    identity: POST /payments
    target: { project: 01J0000000000000000000PAY, name: payments }
    evidence: [{ path: src/pay.rs, line: 12 }]
    note: found while fixing checkout
  - kind: http
    identity: POST /v1/charges
    target: { external: stripe }
    origin: person
  - kind: resource
    identity: postgresql://app@orders-db:5432/orders
externals:
  - id: stripe
    name: Stripe
    aliases: [api.stripe.com]
"#;
        let file = MeshFile::parse(text).unwrap();
        let project = ProjectRef {
            id: "orders".into(),
            name: "orders".into(),
        };
        let document = file.document(project.clone(), "main", None, "t".into());
        assert_eq!(document.interfaces[0].identity, "GET /orders/{}");
        assert_eq!(document.interfaces[0].role, Role::Serves);
        assert_eq!(document.aliases, ["orders-svc"]);
        let charges = document
            .dependencies
            .iter()
            .find(|d| d.identity == "POST /v1/charges")
            .unwrap();
        assert_eq!(charges.origin, Origin::Person);
        assert_eq!(
            charges.target.as_ref().unwrap().node().unwrap(),
            "external:stripe"
        );
        let database = document
            .dependencies
            .iter()
            .find(|d| d.kind == Kind::Resource)
            .unwrap();
        assert_eq!(database.identity, "postgres://orders-db/orders");
        assert_eq!(database.role, Role::Uses);
        // The digest ignores when the document was generated.
        let again = file.document(project, "main", None, "later".into());
        assert_eq!(again.digest, document.digest);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".graphit").join(FILE_NAME);
        file.save(&path).unwrap();
        assert_eq!(MeshFile::load(&path).unwrap(), file);
        assert!(MeshFile::parse("nope: 1").is_err());
        assert!(
            MeshFile::load(&dir.path().join("missing.yaml"))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn upsert_replaces_the_same_relation_and_remove_drops_it() {
        let mut file = MeshFile::default();
        let entry = |note: &str, external: &str| Entry {
            kind: Kind::Http,
            identity: "GET /x/{id}".into(),
            role: None,
            version: None,
            target: Some(Target {
                external: Some(external.into()),
                ..Target::default()
            }),
            origin: Origin::Agent,
            evidence: Vec::new(),
            note: Some(note.into()),
        };
        file.upsert(Side::Consumes, entry("a", "x"));
        file.upsert(Side::Consumes, entry("b", "x"));
        file.upsert(Side::Consumes, entry("c", "y"));
        assert_eq!(file.consumes.len(), 2);
        assert_eq!(file.consumes[0].note.as_deref(), Some("b"));
        assert!(file.uses_external("y"));
        assert_eq!(
            file.remove(Side::Consumes, Kind::Http, "GET /x/:id", Some("external:y")),
            1
        );
        assert_eq!(
            file.remove(Side::Consumes, Kind::Http, "GET /x/:id", None),
            1
        );
        assert!(file.consumes.is_empty());
    }
}
