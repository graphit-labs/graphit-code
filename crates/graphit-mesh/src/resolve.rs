//! Turns documents into a graph: each dependency is matched to the systems whose interfaces
//! satisfy it. The Broker mirrors these rules so local and shared meshes agree.

use crate::declaration::is_interface;
use crate::identity;
use crate::model::{
    Edge, EdgeStatus, Endpoint, GRAPH_FORMAT, Impact, Item, Kind, MAX_EVIDENCE, MeshDocument,
    MeshGraph, NodeType, Role, SYSTEM_FORMAT, Scope, SystemDetail, SystemNode,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// Which versions of each system the graph starts from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Versions {
    /// Each system's default version (`main`, else `master`, else the most recently updated).
    Default,
    All,
}

/// Every document of every system, grouped by project id.
pub struct Corpus<'a> {
    systems: BTreeMap<&'a str, Vec<&'a MeshDocument>>,
}

impl<'a> Corpus<'a> {
    pub fn new(documents: &'a [MeshDocument]) -> Self {
        let mut systems: BTreeMap<&str, Vec<&MeshDocument>> = BTreeMap::new();
        for document in documents {
            systems
                .entry(document.project.id.as_str())
                .or_default()
                .push(document);
        }
        for versions in systems.values_mut() {
            versions.sort_by(|a, b| a.version.cmp(&b.version));
        }
        Self { systems }
    }

    pub fn document(&self, system: &str, version: &str) -> Option<&'a MeshDocument> {
        self.systems
            .get(system)?
            .iter()
            .copied()
            .find(|d| d.version == version)
    }

    pub fn default_document(&self, system: &str) -> Option<&'a MeshDocument> {
        let versions = self.systems.get(system)?;
        ["main", "master"]
            .iter()
            .find_map(|name| versions.iter().copied().find(|d| d.version == *name))
            .or_else(|| {
                versions
                    .iter()
                    .copied()
                    .max_by(|a, b| a.generated_at.cmp(&b.generated_at))
            })
    }

    /// The system a project reference (id or case-insensitive name) names.
    pub fn find(&self, reference: &str) -> Option<&'a str> {
        let lower = reference.to_ascii_lowercase();
        self.systems
            .iter()
            .find(|(id, docs)| {
                **id == reference
                    || docs
                        .iter()
                        .any(|d| d.project.name.to_ascii_lowercase() == lower)
            })
            .map(|(id, docs)| docs.first().map_or(*id, |d| d.project.id.as_str()))
    }

    /// The system a host name points to: a name or alias, whole or as the first DNS label.
    fn by_host(&self, host: &str) -> Option<&'a str> {
        let host = host.to_ascii_lowercase();
        let label = host.split('.').next().unwrap_or(&host).to_owned();
        self.systems.iter().find_map(|(_, docs)| {
            let names = docs.iter().flat_map(|d| {
                std::iter::once(d.project.name.to_ascii_lowercase())
                    .chain(d.aliases.iter().map(|a| a.to_ascii_lowercase()))
            });
            let names: BTreeSet<String> = names.collect();
            (names.contains(&host) || names.contains(&label)).then(|| docs[0].project.id.as_str())
        })
    }

    /// The provider version a dependency binds to.
    fn provider(&self, system: &str, dependency: &Item) -> Option<&'a MeshDocument> {
        if dependency.kind == Kind::Package
            && let Some(constraint) = dependency
                .version
                .as_deref()
                .and_then(|v| semver::VersionReq::parse(v).ok())
        {
            let best =
                self.systems
                    .get(system)?
                    .iter()
                    .copied()
                    .filter_map(|document| {
                        let exported = document.interfaces.iter().find(|i| {
                            i.kind == Kind::Package && i.identity == dependency.identity
                        })?;
                        let version = semver::Version::parse(exported.version.as_deref()?).ok()?;
                        constraint.matches(&version).then_some((version, document))
                    });
            if let Some((_, document)) = best.max_by(|a, b| a.0.cmp(&b.0)) {
                return Some(document);
            }
        }
        self.default_document(system)
    }

    fn starts(&self, versions: Versions) -> Vec<&'a MeshDocument> {
        match versions {
            Versions::Default => self
                .systems
                .keys()
                .filter_map(|system| self.default_document(system))
                .collect(),
            Versions::All => self.systems.values().flatten().copied().collect(),
        }
    }

    fn node(&self, system: &str, version: Option<&str>) -> Option<SystemNode> {
        let versions = self.systems.get(system)?;
        let document = version
            .and_then(|v| self.document(system, v))
            .or_else(|| self.default_document(system))?;
        Some(SystemNode {
            id: document.project.id.clone(),
            node: NodeType::Project,
            name: Some(document.project.name.clone()),
            anonymous: false,
            version: Some(document.version.clone()),
            versions: versions.iter().map(|d| d.version.clone()).collect(),
            aliases: document.aliases.clone(),
            labels: BTreeMap::new(),
            interfaces: document.interfaces.len(),
            dependencies: document.dependencies.len(),
            updated_at: Some(document.generated_at.clone()),
        })
    }

    /// Outbound edges of one document.
    pub fn edges_from(&self, from: &MeshDocument) -> Vec<Edge> {
        let mut edges: Vec<Edge> = Vec::new();
        for dependency in &from.dependencies {
            if let Some(edge) = self.resolve(from, dependency) {
                match edges.iter_mut().find(|e| e.id == edge.id) {
                    Some(existing) => merge_edge(existing, edge),
                    None => edges.push(edge),
                }
            }
        }
        edges
    }

    fn resolve(&self, from: &MeshDocument, dependency: &Item) -> Option<Edge> {
        if dependency.kind == Kind::Resource {
            // Resources are nodes of their own: every system naming the same server meets there.
            let to = Endpoint {
                system: resource_node(&from.project.id, &dependency.identity)?,
                version: String::new(),
            };
            return Some(self.edge(from, dependency, EdgeStatus::Resolved, Some(to), Vec::new()));
        }
        if satisfied_by(from, dependency) {
            return None; // The system provides it to itself.
        }
        let own = from.project.id.as_str();
        // An explicit target, else the host, pins the provider.
        let pinned = match (&dependency.target, dependency.host()) {
            (Some(target), _) => Some(self.find(&target.project).ok_or(())),
            (None, Some(host)) => self.by_host(host).map(Ok),
            (None, None) => None,
        };
        let edge = |status: EdgeStatus, to: Option<Endpoint>, candidates: Vec<Endpoint>| {
            self.edge(from, dependency, status, to, candidates)
        };
        match pinned {
            Some(Err(())) => return Some(edge(EdgeStatus::Unresolved, None, Vec::new())),
            Some(Ok(system)) if system == own => return None,
            Some(Ok(system)) => {
                let provider = self.pinned_provider(system, dependency)?;
                let to = Endpoint {
                    system: system.to_owned(),
                    version: provider.version.clone(),
                };
                let status = if satisfied_by(provider, dependency) {
                    EdgeStatus::Resolved
                } else {
                    EdgeStatus::Drift
                };
                return Some(edge(status, Some(to), Vec::new()));
            }
            None => {}
        }
        let candidates: Vec<Endpoint> = self
            .systems
            .keys()
            .filter(|system| **system != own)
            .filter_map(|system| {
                let provider = self.provider(system, dependency)?;
                satisfied_by(provider, dependency).then(|| Endpoint {
                    system: (*system).to_owned(),
                    version: provider.version.clone(),
                })
            })
            .collect();
        match candidates.len() {
            0 => match dependency.kind {
                Kind::Database => None,
                Kind::Package => Some(edge(EdgeStatus::External, None, Vec::new())),
                // A host outside the mesh is a node, so its outage can be followed.
                Kind::Http | Kind::Grpc | Kind::Graphql if dependency.host().is_some() => {
                    let host = dependency.host().unwrap_or_default();
                    let to = Endpoint {
                        system: format!("{EXTERNAL_PREFIX}{host}"),
                        version: String::new(),
                    };
                    Some(edge(EdgeStatus::External, Some(to), Vec::new()))
                }
                _ => Some(edge(EdgeStatus::Unresolved, None, Vec::new())),
            },
            1 => Some(edge(
                EdgeStatus::Resolved,
                candidates.into_iter().next(),
                Vec::new(),
            )),
            _ => {
                let mut by_name = candidates.clone();
                by_name.sort_by_key(|c| {
                    self.default_document(&c.system)
                        .map(|d| d.project.name.to_ascii_lowercase())
                });
                Some(edge(
                    EdgeStatus::Ambiguous,
                    by_name.first().cloned(),
                    by_name,
                ))
            }
        }
    }

    fn edge(
        &self,
        from: &MeshDocument,
        dependency: &Item,
        status: EdgeStatus,
        to: Option<Endpoint>,
        candidates: Vec<Endpoint>,
    ) -> Edge {
        Edge {
            id: edge_id(from, dependency, to.as_ref()),
            kind: dependency.kind,
            identity: dependency.identity.clone(),
            from: Endpoint {
                system: from.project.id.clone(),
                version: from.version.clone(),
            },
            to,
            status,
            origins: vec![dependency.origin],
            version: dependency.version.clone(),
            // The project a declaration names, else the host the code called.
            target: dependency
                .target
                .as_ref()
                .map(|t| t.project.clone())
                .or_else(|| dependency.host().map(str::to_owned)),
            candidates,
            evidence: dependency.evidence.clone(),
        }
    }

    /// Resource and external nodes the edges reach, with each resource's engine, the systems
    /// that own it (an `owns` interface naming its server or a database on it) and, for a local
    /// one, the system it belongs to.
    fn synthetic_nodes(&self, edges: &[Edge]) -> Vec<SystemNode> {
        let mut nodes: BTreeMap<String, SystemNode> = BTreeMap::new();
        for edge in edges {
            let Some(to) = &edge.to else { continue };
            if nodes.contains_key(&to.system) {
                continue;
            }
            let (node, name, mut labels) =
                if let Some(rest) = to.system.strip_prefix(RESOURCE_PREFIX) {
                    let (identity, local) = match rest.rsplit_once('@') {
                        Some((identity, system)) => (identity, Some(system)),
                        None => (rest, None),
                    };
                    let mut labels = BTreeMap::new();
                    if let Some((engine, _, _)) = identity::resource_parts(identity) {
                        labels.insert("engine".to_owned(), vec![engine.to_owned()]);
                    }
                    if let Some(system) = local {
                        labels.insert("local_to".to_owned(), vec![system.to_owned()]);
                    }
                    (NodeType::Resource, identity.to_owned(), labels)
                } else if let Some(host) = to.system.strip_prefix(EXTERNAL_PREFIX) {
                    (NodeType::External, host.to_owned(), BTreeMap::new())
                } else {
                    continue;
                };
            if node == NodeType::Resource {
                let owners: Vec<String> = self
                    .systems
                    .keys()
                    .filter_map(|system| self.default_document(system))
                    .filter(|document| {
                        document.interfaces.iter().any(|i| {
                            i.kind == Kind::Resource
                                && i.role == Role::Owns
                                && (identity::matches(Kind::Resource, &name, &i.identity)
                                    || identity::matches(Kind::Resource, &i.identity, &name))
                        })
                    })
                    .map(|document| document.project.id.clone())
                    .collect();
                if !owners.is_empty() {
                    labels.insert("owner".to_owned(), owners);
                }
            }
            nodes.insert(
                to.system.clone(),
                SystemNode {
                    id: to.system.clone(),
                    node,
                    name: Some(name),
                    anonymous: false,
                    version: None,
                    versions: Vec::new(),
                    aliases: Vec::new(),
                    labels,
                    interfaces: 0,
                    dependencies: 0,
                    updated_at: None,
                },
            );
        }
        nodes.into_values().collect()
    }

    fn pinned_provider(&self, system: &str, dependency: &Item) -> Option<&'a MeshDocument> {
        let wanted = dependency
            .target
            .as_ref()
            .and_then(|t| t.version.as_deref());
        wanted
            .and_then(|version| self.document(system, version))
            .or_else(|| self.provider(system, dependency))
    }

    pub fn graph(&self, scope: Scope, versions: Versions) -> MeshGraph {
        let starts = self.starts(versions);
        let mut edges: Vec<Edge> = starts.iter().flat_map(|d| self.edges_from(d)).collect();
        edges.sort_by(|a, b| (&a.from, a.kind, &a.identity).cmp(&(&b.from, b.kind, &b.identity)));
        let mut systems: Vec<SystemNode> = self
            .systems
            .keys()
            .filter_map(|system| self.node(system, None))
            .collect();
        systems.extend(self.synthetic_nodes(&edges));
        MeshGraph {
            format: GRAPH_FORMAT.to_owned(),
            scope,
            systems,
            edges,
        }
    }

    pub fn system(
        &self,
        scope: Scope,
        reference: &str,
        version: Option<&str>,
    ) -> Option<SystemDetail> {
        let system = self.find(reference)?;
        let document = match version {
            Some(version) => self.document(system, version)?,
            None => self.default_document(system)?,
        };
        let outbound = self.edges_from(document);
        let inbound = self
            .starts(Versions::Default)
            .into_iter()
            .filter(|d| d.project.id != system)
            .flat_map(|d| self.edges_from(d))
            .filter(|e| {
                e.to.as_ref()
                    .is_some_and(|to| to.system == system && to.version == document.version)
                    || e.candidates.iter().any(|c| c.system == system)
            })
            .collect();
        Some(SystemDetail {
            format: SYSTEM_FORMAT.to_owned(),
            scope,
            system: self.node(system, Some(&document.version))?,
            document: document.clone(),
            inbound,
            outbound,
        })
    }

    /// Systems that break, directly or through others, if an interface of `reference` changes.
    /// An empty `identity` means every interface of `kind`.
    pub fn impact(
        &self,
        scope: Scope,
        reference: &str,
        version: Option<&str>,
        kind: Kind,
        identity: &str,
        max_depth: usize,
    ) -> Option<Impact> {
        let system = self.find(reference)?;
        let document = match version {
            Some(version) => self.document(system, version)?,
            None => self.default_document(system)?,
        };
        let graph = self.graph(scope, Versions::Default);
        crate::analysis::impact(
            &graph,
            &Endpoint {
                system: system.to_owned(),
                version: document.version.clone(),
            },
            kind,
            identity,
            max_depth,
        )
    }
}

fn satisfied_by(provider: &MeshDocument, dependency: &Item) -> bool {
    provider.interfaces.iter().any(|interface| {
        is_interface(interface.role)
            && interface.kind == dependency.kind
            && identity::matches(dependency.kind, &dependency.identity, &interface.identity)
    })
}

/// Graph node ids of resources and of hosts outside the mesh start with these.
pub const RESOURCE_PREFIX: &str = "resource:";
pub const EXTERNAL_PREFIX: &str = "external:";

/// The node a resource dependency reaches: its server (`resource:postgres://orders-db`), shared
/// by every system naming it, or, when the host is local or a placeholder, the resource as that
/// system names it (`resource:postgres://local/orders@<system>`), since nothing shows that two
/// systems mean the same one.
pub fn resource_node(system: &str, identity: &str) -> Option<String> {
    let (engine, host, _) = identity::resource_parts(identity)?;
    Some(if host == identity::LOCAL_HOST {
        format!("{RESOURCE_PREFIX}{identity}@{system}")
    } else {
        format!("{RESOURCE_PREFIX}{engine}://{host}")
    })
}

/// Whether a node id names a Graphit project rather than a resource or an outside host.
pub fn is_project_node(id: &str) -> bool {
    !id.starts_with(RESOURCE_PREFIX) && !id.starts_with(EXTERNAL_PREFIX)
}

pub fn edge_id(from: &MeshDocument, dependency: &Item, to: Option<&Endpoint>) -> String {
    let mut hasher = Sha256::new();
    for part in [
        from.project.id.as_str(),
        from.version.as_str(),
        dependency.kind.as_str(),
        dependency.identity.as_str(),
        to.map_or("", |t| t.system.as_str()),
    ] {
        hasher.update(part.as_bytes());
        hasher.update([0]);
    }
    hex::encode(&hasher.finalize()[..16])
}

fn merge_edge(existing: &mut Edge, other: Edge) {
    for origin in other.origins {
        if !existing.origins.contains(&origin) {
            existing.origins.push(origin);
        }
    }
    existing.origins.sort();
    for evidence in other.evidence {
        if existing.evidence.len() < MAX_EVIDENCE && !existing.evidence.contains(&evidence) {
            existing.evidence.push(evidence);
        }
    }
    if existing.version.is_none() {
        existing.version = other.version;
    }
}

/// Hides systems the reader may not see: each becomes `anon:<n>` with no name, versions or
/// counts, edges between two hidden systems are dropped, and evidence on edges touching a hidden
/// system is removed.
pub fn anonymise(graph: &mut MeshGraph, visible: impl Fn(&str) -> bool) {
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    for system in &graph.systems {
        if is_project_node(&system.id) && !visible(&system.id) {
            let alias = format!("anon:{}", names.len() + 1);
            names.insert(system.id.clone(), alias);
        }
    }
    let hidden = |id: &str| names.get(id).cloned();
    // A resource or outside host stays only if a visible system reaches it: one only hidden
    // systems use would reveal their infrastructure.
    let shown: BTreeSet<String> = graph
        .edges
        .iter()
        .filter(|e| hidden(&e.from.system).is_none())
        .filter_map(|e| e.to.as_ref().map(|to| to.system.clone()))
        .filter(|id| !is_project_node(id))
        .collect();
    graph.edges.retain(|e| {
        let to_hidden = e.to.as_ref().is_none_or(|to| {
            hidden(&to.system).is_some()
                || (!is_project_node(&to.system) && !shown.contains(&to.system))
        });
        !(hidden(&e.from.system).is_some() && to_hidden)
    });
    for edge in &mut graph.edges {
        let mut touched = false;
        if let Some(alias) = hidden(&edge.from.system) {
            edge.from = Endpoint {
                system: alias,
                version: String::new(),
            };
            touched = true;
        }
        if let Some(to) = &mut edge.to
            && let Some(alias) = hidden(&to.system)
        {
            *to = Endpoint {
                system: alias,
                version: String::new(),
            };
            touched = true;
        }
        for candidate in &mut edge.candidates {
            if let Some(alias) = hidden(&candidate.system) {
                *candidate = Endpoint {
                    system: alias,
                    version: String::new(),
                };
            }
        }
        if touched {
            edge.evidence.clear();
            edge.target = None;
        }
    }
    let referenced: BTreeSet<String> = graph
        .edges
        .iter()
        .flat_map(|e| {
            std::iter::once(e.from.system.clone()).chain(e.to.iter().map(|t| t.system.clone()))
        })
        .collect();
    graph
        .systems
        .retain_mut(|system| match names.get(&system.id) {
            None if !is_project_node(&system.id) => {
                // An owner the reader may not see is not named.
                if let Some(owners) = system.labels.get_mut("owner") {
                    owners.retain(|owner| !names.contains_key(owner));
                    if owners.is_empty() {
                        system.labels.remove("owner");
                    }
                }
                shown.contains(&system.id)
            }
            Some(alias) => {
                *system = SystemNode {
                    id: alias.clone(),
                    node: NodeType::Project,
                    name: None,
                    anonymous: true,
                    version: None,
                    versions: Vec::new(),
                    aliases: Vec::new(),
                    labels: BTreeMap::new(),
                    interfaces: 0,
                    dependencies: 0,
                    updated_at: None,
                };
                referenced.contains(alias)
            }
            None => true,
        });
}

#[cfg(test)]
mod tests;
