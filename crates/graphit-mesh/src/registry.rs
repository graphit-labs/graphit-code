//! Every system the mesh knows, so a relation always points at a registered one and a system is
//! never recorded twice under two names: Graphit projects (installed here, or named by another
//! system's entries), outside systems registered in mesh files, and resources.

use crate::identity;
use crate::model::{
    EXTERNAL_PREFIX, Kind, Known, LOOKUP_FORMAT, Lookup, LookupEntry, Match, MeshDocument,
    NodeType, RESOURCE_PREFIX,
};
use crate::resolve::Corpus;
use std::collections::BTreeMap;

/// Similarity at or above which two names may be the same system.
const SIMILAR: f64 = 0.9;

/// Words of host names that say nothing about which system it is.
const NOISE: &[&str] = &[
    "www",
    "api",
    "apis",
    "com",
    "net",
    "org",
    "io",
    "co",
    "br",
    "dev",
    "app",
    "svc",
    "service",
    "internal",
    "local",
    "cluster",
    "default",
    "prod",
    "production",
    "http",
    "https",
];

pub struct Registry {
    systems: Vec<Known>,
}

/// Lower case, letters and digits only: `Orders_Svc` and `orders-svc` compare equal.
fn compact(text: &str) -> String {
    text.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// The words of a name or host that identify a system (`api.stripe.com` → `stripe`).
fn words(text: &str) -> Vec<String> {
    let lower = text.trim().to_ascii_lowercase();
    let mut words: Vec<String> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| w.len() >= 3 && !NOISE.contains(w))
        .map(str::to_owned)
        .collect();
    let whole = compact(&lower);
    if !whole.is_empty() && !words.contains(&whole) {
        words.push(whole);
    }
    words
}

fn similar(a: &str, b: &str) -> bool {
    let (ca, cb) = (compact(a), compact(b));
    if ca.is_empty() || cb.is_empty() {
        return false;
    }
    if ca == cb {
        return true;
    }
    let wa = words(a);
    let wb = words(b);
    wa.iter().any(|x| {
        wb.iter().any(|y| {
            x == y
                || (x.len().min(y.len()) >= 5 && (x.contains(y.as_str()) || y.contains(x.as_str())))
                || strsim::jaro_winkler(x, y) >= SIMILAR
        })
    })
}

impl Known {
    fn names(&self) -> impl Iterator<Item = &str> {
        let id = self
            .id
            .strip_prefix(EXTERNAL_PREFIX)
            .or_else(|| self.id.strip_prefix(RESOURCE_PREFIX))
            .unwrap_or(&self.id);
        std::iter::once(id)
            .chain(self.name.as_deref())
            .chain(self.aliases.iter().map(String::as_str))
    }

    fn is_exactly(&self, query: &str) -> bool {
        let query = query.trim();
        self.id == query
            || self
                .names()
                .any(|name| name.eq_ignore_ascii_case(query) || compact(name) == compact(query))
    }

    fn resembles(&self, query: &str) -> bool {
        if self.node == NodeType::Resource {
            // Resources compare by engine and host: `postgres://orders-db` and
            // `postgres://orders_db` may be one server.
            let mine = self.id.strip_prefix(RESOURCE_PREFIX).unwrap_or(&self.id);
            let theirs = query.strip_prefix(RESOURCE_PREFIX).unwrap_or(query);
            return match (
                identity::resource_parts(mine),
                identity::resource_parts(&identity::normalise(Kind::Resource, theirs)),
            ) {
                (Some((e1, h1, _)), Some((e2, h2, _))) => {
                    e1 == e2 && h1 != identity::LOCAL_HOST && similar(h1, h2)
                }
                // A system name is not a server: a resource is only offered for a resource.
                _ => false,
            };
        }
        // Nor is a server a system.
        !query.contains("://") && self.names().any(|name| similar(name, query))
    }
}

impl Registry {
    /// `projects`: the projects installed here, by id and name. `documents`: every mesh
    /// document in view, whose projects, the projects their entries point at, the outside
    /// systems they register and the resources they use are known too.
    pub fn new<'p>(
        projects: impl IntoIterator<Item = (&'p str, &'p str)>,
        documents: &[MeshDocument],
    ) -> Self {
        let corpus = Corpus::new(documents);
        let mut systems: BTreeMap<String, Known> = BTreeMap::new();
        for (id, name) in projects {
            systems.insert(
                id.to_owned(),
                Known {
                    id: id.to_owned(),
                    node: NodeType::Project,
                    name: Some(name.to_owned()),
                    aliases: Vec::new(),
                    mapped: false,
                },
            );
        }
        for document in corpus.defaults() {
            let known = systems
                .entry(document.project.id.clone())
                .or_insert_with(|| Known {
                    id: document.project.id.clone(),
                    node: NodeType::Project,
                    name: Some(document.project.name.clone()),
                    aliases: Vec::new(),
                    mapped: true,
                });
            known.mapped = true;
            known.aliases = document.aliases.clone();
        }
        for document in corpus.defaults() {
            for item in document.dependencies.iter().chain(&document.interfaces) {
                if item.kind == Kind::Resource {
                    if let Some(node) =
                        crate::resolve::resource_node(&document.project.id, &item.identity)
                    {
                        systems.entry(node.clone()).or_insert_with(|| Known {
                            name: Some(
                                node.trim_start_matches(RESOURCE_PREFIX)
                                    .split('@')
                                    .next()
                                    .unwrap_or_default()
                                    .to_owned(),
                            ),
                            id: node,
                            node: NodeType::Resource,
                            aliases: Vec::new(),
                            mapped: true,
                        });
                    }
                    continue;
                }
                if let Some(target) = &item.target
                    && let Some(project) = &target.project
                {
                    systems.entry(project.clone()).or_insert_with(|| Known {
                        id: project.clone(),
                        node: NodeType::Project,
                        name: target.name.clone(),
                        aliases: Vec::new(),
                        mapped: false,
                    });
                }
            }
        }
        for (id, external) in corpus.externals() {
            let node = format!("{EXTERNAL_PREFIX}{id}");
            systems.insert(
                node.clone(),
                Known {
                    id: node,
                    node: NodeType::External,
                    name: Some(external.name),
                    aliases: external.aliases,
                    mapped: true,
                },
            );
        }
        Self {
            systems: systems.into_values().collect(),
        }
    }

    /// A registry of systems already known, such as the nodes of the Broker's graph.
    pub fn from_known(systems: Vec<Known>) -> Self {
        Self { systems }
    }

    pub fn get(&self, id: &str) -> Option<&Known> {
        self.systems.iter().find(|s| s.id == id)
    }

    /// Systems whose id, name or an alias is `query`.
    pub fn exact(&self, query: &str) -> Vec<&Known> {
        self.systems
            .iter()
            .filter(|s| s.is_exactly(query))
            .collect()
    }

    /// Systems that may be the one `query` names, but are not it exactly.
    pub fn similar(&self, query: &str) -> Vec<&Known> {
        self.systems
            .iter()
            .filter(|s| !s.is_exactly(query) && s.resembles(query))
            .collect()
    }

    /// Registered systems a name, alias, host or id may refer to, exact matches first; every
    /// system when `query` is empty. `node` narrows to one node type.
    pub fn lookup(&self, query: &str, node: Option<NodeType>) -> Lookup {
        let wanted = |s: &&Known| node.is_none_or(|n| s.node == n);
        let mut systems: Vec<LookupEntry> = if query.trim().is_empty() {
            self.systems
                .iter()
                .filter(wanted)
                .map(|s| LookupEntry {
                    system: s.clone(),
                    matched: Match::Exact,
                })
                .collect()
        } else {
            let exact = self
                .exact(query)
                .into_iter()
                .filter(wanted)
                .map(|s| LookupEntry {
                    system: s.clone(),
                    matched: Match::Exact,
                });
            let similar = self
                .similar(query)
                .into_iter()
                .filter(wanted)
                .map(|s| LookupEntry {
                    system: s.clone(),
                    matched: Match::Similar,
                });
            exact.chain(similar).collect()
        };
        systems.sort_by(|a, b| {
            (a.matched, a.system.node, &a.system.name, &a.system.id).cmp(&(
                b.matched,
                b.system.node,
                &b.system.name,
                &b.system.id,
            ))
        });
        Lookup {
            format: LOOKUP_FORMAT.to_owned(),
            query: query.trim().to_owned(),
            systems,
        }
    }
}

/// One line per system, for an error message an agent reads: `payments (01J…, project)`.
pub fn describe(systems: &[&Known]) -> String {
    systems
        .iter()
        .map(|s| {
            let kind = match s.node {
                NodeType::Project => "project",
                NodeType::Resource => "resource",
                NodeType::External => "external",
            };
            match &s.name {
                Some(name) => format!("{name} ({}, {kind})", s.id),
                None => format!("{} ({kind})", s.id),
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::MeshFile;
    use crate::model::ProjectRef;

    fn document(id: &str, text: &str) -> MeshDocument {
        MeshFile::parse(text).unwrap().document(
            ProjectRef {
                id: id.into(),
                name: id.trim_start_matches("id-").into(),
            },
            "main",
            None,
            "t".into(),
        )
    }

    #[test]
    fn lookups_find_projects_outside_systems_and_resources_by_any_name() {
        let documents = vec![document(
            "id-orders",
            r#"
aliases: [orders-svc]
consumes:
  - { kind: http, identity: POST /pay, target: { project: id-payments, name: payments } }
  - { kind: http, identity: POST /v1/charges, target: { external: stripe } }
  - { kind: resource, identity: "postgres://orders-db/orders" }
externals:
  - { id: stripe, name: Stripe, aliases: [api.stripe.com] }
"#,
        )];
        let registry = Registry::new([("id-orders", "orders"), ("id-web", "web")], &documents);
        let ids = |lookup: Lookup| -> Vec<(String, Match)> {
            lookup
                .systems
                .into_iter()
                .map(|e| (e.system.id, e.matched))
                .collect()
        };
        assert_eq!(
            ids(registry.lookup("Orders-Svc", None)),
            [("id-orders".to_owned(), Match::Exact)]
        );
        assert_eq!(
            ids(registry.lookup("api.stripe.com", None)),
            [("external:stripe".to_owned(), Match::Exact)]
        );
        // A name that looks like a known one is offered, not taken.
        assert!(
            ids(registry.lookup("stripe-payments-api", None))
                .contains(&("external:stripe".to_owned(), Match::Similar))
        );
        assert_eq!(
            ids(registry.lookup("payment", None)),
            [("id-payments".to_owned(), Match::Similar)]
        );
        assert!(!registry.get("id-payments").unwrap().mapped);
        assert!(registry.get("id-orders").unwrap().mapped);
        assert_eq!(
            ids(registry.lookup("postgres://orders_db", None)),
            [("resource:postgres://orders-db".to_owned(), Match::Exact)]
        );
        assert_eq!(
            ids(registry.lookup("postgres://orders-database", None)),
            [("resource:postgres://orders-db".to_owned(), Match::Similar)]
        );
        assert_eq!(
            registry.lookup("", Some(NodeType::Project)).systems.len(),
            3
        );
        assert!(registry.lookup("inventory", None).systems.is_empty());
        assert_eq!(
            describe(&registry.exact("stripe")),
            "Stripe (external:stripe, external)"
        );
    }
}
