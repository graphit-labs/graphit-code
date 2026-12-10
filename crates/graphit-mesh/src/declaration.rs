//! `mesh.yaml` in the project's brand directory (`.graphit/mesh.yaml`): aliases, relations code cannot show, agent findings and suppressions.
//! It lives in the checkout, so it is versioned and reviewed with the code it describes.

use crate::identity;
use crate::model::{Confidence, Evidence, Item, Kind, Origin, Role, Target};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::Path;

/// The declarations file, inside the project's brand directory.
pub const FILE_NAME: &str = "mesh.yaml";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Declarations {
    /// Host names and service names this system answers to (`orders-svc`, `orders.internal`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub provides: Vec<Declared>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub consumes: Vec<Declared>,
    /// Extracted items that are wrong for this system (false positives).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignore: Vec<Ignored>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Declared {
    pub kind: Kind,
    pub identity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Target>,
    #[serde(default = "declared", skip_serializing_if = "is_declared")]
    pub origin: Origin,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<DeclaredEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

fn declared() -> Origin {
    Origin::Declared
}

fn is_declared(origin: &Origin) -> bool {
    *origin == Origin::Declared
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeclaredEvidence {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_line: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ignored {
    pub kind: Kind,
    /// An exact identity, or a prefix ending in `*`.
    pub identity: String,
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

/// The identity as the extractors would write it, so a declaration matches extracted items.
pub fn normalise_identity(kind: Kind, identity: &str) -> String {
    let identity = identity.trim();
    match kind {
        Kind::Http => match identity.split_once(char::is_whitespace) {
            Some((method, path)) => identity::http(method, path.trim()),
            None => identity::http("*", identity),
        },
        Kind::Database => identity
            .split_once(':')
            .and_then(|(engine, table)| identity::table(Some(engine), table))
            .or_else(|| identity::table(None, identity))
            .unwrap_or_else(|| identity.to_owned()),
        // A URL, or `engine host[/name]`.
        Kind::Resource => identity::resource_url(identity)
            .or_else(|| {
                let (engine, rest) = identity.split_once(char::is_whitespace)?;
                let rest = rest.trim();
                let (host, name) = rest
                    .split_once('/')
                    .map_or((rest, None), |(h, n)| (h, Some(n)));
                identity::resource(engine, Some(host), name)
            })
            .unwrap_or_else(|| identity.to_ascii_lowercase()),
        _ => identity.to_owned(),
    }
}

impl Declared {
    pub fn item(&self, side: Side) -> Item {
        let role = self
            .role
            .filter(|role| side.accepts(*role))
            .unwrap_or_else(|| side.default_role(self.kind));
        Item {
            kind: self.kind,
            identity: normalise_identity(self.kind, &self.identity),
            role,
            version: self.version.clone().filter(|v| !v.is_empty()),
            attributes: self.attributes.clone(),
            target: self.target.clone(),
            origin: self.origin,
            confidence: Confidence::High,
            evidence: self
                .evidence
                .iter()
                .map(|e| Evidence {
                    path: e.path.clone(),
                    start_line: e.line.unwrap_or(1),
                    end_line: e.end_line.or(e.line).unwrap_or(1),
                })
                .take(crate::model::MAX_EVIDENCE)
                .collect(),
            note: self.note.clone(),
        }
    }

    fn same(&self, other: &Declared) -> bool {
        self.kind == other.kind
            && normalise_identity(self.kind, &self.identity)
                == normalise_identity(other.kind, &other.identity)
            && self.target == other.target
    }
}

impl Ignored {
    pub fn matches(&self, item: &Item) -> bool {
        item.kind == self.kind
            && match self.identity.strip_suffix('*') {
                Some(prefix) => item.identity.starts_with(prefix),
                None => item.identity == normalise_identity(self.kind, &self.identity),
            }
    }
}

impl Declarations {
    /// Reads a declarations file; a missing file declares nothing.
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
        std::fs::write(
            &temporary,
            format!("# Graphit service mesh declarations. See docs/guides/mesh.md.\n{text}"),
        )?;
        std::fs::rename(&temporary, path)
    }

    pub fn entries_mut(&mut self, side: Side) -> &mut Vec<Declared> {
        match side {
            Side::Provides => &mut self.provides,
            Side::Consumes => &mut self.consumes,
        }
    }

    /// Adds or replaces the entry for the same kind, identity and target.
    pub fn upsert(&mut self, side: Side, entry: Declared) {
        let entries = self.entries_mut(side);
        match entries.iter_mut().find(|existing| existing.same(&entry)) {
            Some(existing) => *existing = entry,
            None => entries.push(entry),
        }
    }

    /// Removes the entry for the same kind, identity and target; returns whether one existed.
    pub fn remove(
        &mut self,
        side: Side,
        kind: Kind,
        identity: &str,
        target: Option<&Target>,
    ) -> bool {
        let probe = Declared {
            kind,
            identity: identity.to_owned(),
            role: None,
            version: None,
            attributes: BTreeMap::new(),
            target: target.cloned(),
            origin: Origin::Declared,
            evidence: Vec::new(),
            note: None,
        };
        let entries = self.entries_mut(side);
        let before = entries.len();
        entries.retain(|existing| !existing.same(&probe));
        before != entries.len()
    }

    pub fn items(&self) -> impl Iterator<Item = Item> + '_ {
        self.provides
            .iter()
            .map(|d| d.item(Side::Provides))
            .chain(self.consumes.iter().map(|d| d.item(Side::Consumes)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_normalise_and_round_trip() {
        let text = r#"
aliases: [orders-svc]
provides:
  - kind: http
    identity: get /orders/:id
consumes:
  - kind: http
    identity: POST /payments
    target: { project: payments }
    origin: agent
    evidence: [{ path: src/pay.rs, line: 12 }]
    note: found while fixing checkout
ignore:
  - kind: database
    identity: "sql:tmp_*"
"#;
        let declarations = Declarations::parse(text).unwrap();
        let items: Vec<_> = declarations.items().collect();
        assert_eq!(items[0].identity, "GET /orders/{}");
        assert_eq!(items[0].role, Role::Serves);
        assert_eq!(items[1].origin, Origin::Agent);
        assert_eq!(items[1].evidence[0].start_line, 12);
        assert_eq!(items[1].target.as_ref().unwrap().project, "payments");
        let mut probe = Item::new(Kind::Database, "sql:tmp_x", Role::Reads);
        assert!(declarations.ignore[0].matches(&probe));
        probe.identity = "sql:orders".into();
        assert!(!declarations.ignore[0].matches(&probe));

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".graphit").join(FILE_NAME);
        declarations.save(&file).unwrap();
        assert_eq!(Declarations::load(&file).unwrap(), declarations);
        assert!(Declarations::parse("nope: 1").is_err());
    }

    #[test]
    fn upsert_replaces_the_same_relation_and_remove_drops_it() {
        let mut declarations = Declarations::default();
        let entry = |note: &str| Declared {
            kind: Kind::Http,
            identity: "GET /x/{id}".into(),
            role: None,
            version: None,
            attributes: BTreeMap::new(),
            target: None,
            origin: Origin::Agent,
            evidence: Vec::new(),
            note: Some(note.into()),
        };
        declarations.upsert(Side::Consumes, entry("a"));
        declarations.upsert(Side::Consumes, entry("b"));
        assert_eq!(declarations.consumes.len(), 1);
        assert_eq!(declarations.consumes[0].note.as_deref(), Some("b"));
        assert!(declarations.remove(Side::Consumes, Kind::Http, "GET /x/:id", None));
        assert!(declarations.consumes.is_empty());
    }
}
