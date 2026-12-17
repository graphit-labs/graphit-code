//! Turns documents into a graph. Every dependency names the system it points at, so resolution
//! only checks that the target provides what is used: nothing is guessed. The Broker mirrors
//! these rules so local and shared meshes agree.

use crate::file::is_interface;
use crate::identity;
use crate::model::{
    EXTERNAL_PREFIX, Edge, EdgeStatus, Endpoint, External, GRAPH_FORMAT, Impact, Item, Kind,
    MAX_EVIDENCE, MeshDocument, MeshGraph, NodeType, RESOURCE_PREFIX, Role, SYSTEM_FORMAT, Scope,
    SystemDetail, SystemNode,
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

    /// Every document of the default versions.
    pub fn defaults(&self) -> impl Iterator<Item = &'a MeshDocument> + '_ {
        self.systems
            .keys()
            .filter_map(|system| self.default_document(system))
    }

    /// The system a reference names: its id, or a case-insensitive name or alias.
    pub fn find(&self, reference: &str) -> Option<&'a str> {
        let lower = reference.trim().to_ascii_lowercase();
        self.systems
            .iter()
            .find(|(id, docs)| {
                **id == reference
                    || docs.iter().any(|d| {
                        d.project.name.to_ascii_lowercase() == lower || d.aliases.contains(&lower)
                    })
            })
            .map(|(id, docs)| docs.first().map_or(*id, |d| d.project.id.as_str()))
    }

    /// Outside systems as every default document registers them, merged by id.
    pub fn externals(&self) -> BTreeMap<String, External> {
        let mut externals: BTreeMap<String, External> = BTreeMap::new();
        for document in self.defaults() {
            for external in &document.externals {
                let merged = externals
                    .entry(external.id.clone())
                    .or_insert_with(|| External {
                        aliases: Vec::new(),
                        ..external.clone()
                    });
                for alias in &external.aliases {
                    if !merged.aliases.contains(alias) {
                        merged.aliases.push(alias.clone());
                    }
                }
                merged.aliases.sort();
            }
        }
        externals
    }

    fn starts(&self, versions: Versions) -> Vec<&'a MeshDocument> {
        match versions {
            Versions::Default => self.defaults().collect(),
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
            description: document.description.clone(),
            anonymous: false,
            version: Some(document.version.clone()),
            versions: versions.iter().map(|d| d.version.clone()).collect(),
            aliases: document.aliases.clone(),
            labels: BTreeMap::new(),
            interfaces: document.interfaces.len(),
            dependencies: document.dependencies.len(),
            updated_at: Some(document.generated_at.clone()),
            mapped: true,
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
            return Some(edge(from, dependency, EdgeStatus::Resolved, Some(to)));
        }
        let Some(target) = dependency.target.as_ref().and_then(|t| t.node()) else {
            return Some(edge(from, dependency, EdgeStatus::Unresolved, None));
        };
        if target == from.project.id {
            return None;
        }
        if !is_project_node(&target) {
            let to = Endpoint {
                system: target,
                version: String::new(),
            };
            return Some(edge(from, dependency, EdgeStatus::External, Some(to)));
        }
        let wanted = dependency
            .target
            .as_ref()
            .and_then(|t| t.version.as_deref());
        let provider = wanted
            .and_then(|version| self.document(&target, version))
            .or_else(|| self.default_document(&target));
        let (status, version) = match provider {
            Some(provider) if satisfied_by(provider, dependency) => {
                (EdgeStatus::Resolved, provider.version.clone())
            }
            Some(provider) => (EdgeStatus::Drift, provider.version.clone()),
            None => (
                EdgeStatus::Unresolved,
                wanted.unwrap_or_default().to_owned(),
            ),
        };
        let to = Endpoint {
            system: target,
            version,
        };
        Some(edge(from, dependency, status, Some(to)))
    }

    /// Nodes the edges reach that have no document here: resources (with their engine, the
    /// systems that own them and, for a local one, the system it belongs to), outside systems
    /// and projects whose mesh is not in this view.
    fn synthetic_nodes(&self, edges: &[Edge], starts: &[&MeshDocument]) -> Vec<SystemNode> {
        let externals = self.externals();
        // A project only others point at is named as they wrote it.
        let mut hints: BTreeMap<&str, &str> = BTreeMap::new();
        for document in starts {
            for dependency in &document.dependencies {
                if let Some(target) = &dependency.target
                    && let (Some(project), Some(name)) = (&target.project, &target.name)
                {
                    hints.entry(project.as_str()).or_insert(name.as_str());
                }
            }
        }
        let mut nodes: BTreeMap<String, SystemNode> = BTreeMap::new();
        for edge in edges {
            let Some(to) = &edge.to else { continue };
            if nodes.contains_key(&to.system) || self.systems.contains_key(to.system.as_str()) {
                continue;
            }
            let mut node = SystemNode {
                id: to.system.clone(),
                node: NodeType::Project,
                name: None,
                description: None,
                anonymous: false,
                version: None,
                versions: Vec::new(),
                aliases: Vec::new(),
                labels: BTreeMap::new(),
                interfaces: 0,
                dependencies: 0,
                updated_at: None,
                mapped: true,
            };
            if let Some(rest) = to.system.strip_prefix(RESOURCE_PREFIX) {
                let (identity, local) = match rest.rsplit_once('@') {
                    Some((identity, system)) => (identity, Some(system)),
                    None => (rest, None),
                };
                node.node = NodeType::Resource;
                node.name = Some(identity.to_owned());
                if let Some((engine, _, _)) = identity::resource_parts(identity) {
                    node.labels
                        .insert("engine".to_owned(), vec![engine.to_owned()]);
                }
                if let Some(system) = local {
                    node.labels
                        .insert("local_to".to_owned(), vec![system.to_owned()]);
                }
                let owners: Vec<String> = self
                    .defaults()
                    .filter(|document| {
                        document.interfaces.iter().any(|i| {
                            i.kind == Kind::Resource
                                && i.role == Role::Owns
                                && (identity::matches(Kind::Resource, identity, &i.identity)
                                    || identity::matches(Kind::Resource, &i.identity, identity))
                        })
                    })
                    .map(|document| document.project.id.clone())
                    .collect();
                if !owners.is_empty() {
                    node.labels.insert("owner".to_owned(), owners);
                }
            } else if let Some(id) = to.system.strip_prefix(EXTERNAL_PREFIX) {
                node.node = NodeType::External;
                match externals.get(id) {
                    Some(external) => {
                        node.name = Some(external.name.clone());
                        node.aliases = external.aliases.clone();
                        node.description = external.note.clone();
                    }
                    None => node.name = Some(id.to_owned()),
                }
            } else {
                node.mapped = false;
                node.name = hints.get(to.system.as_str()).map(|n| (*n).to_owned());
            }
            nodes.insert(to.system.clone(), node);
        }
        nodes.into_values().collect()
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
        systems.extend(self.synthetic_nodes(&edges, &starts));
        MeshGraph {
            format: GRAPH_FORMAT.to_owned(),
            scope,
            as_of: None,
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
            })
            .collect();
        Some(SystemDetail {
            format: SYSTEM_FORMAT.to_owned(),
            scope,
            as_of: None,
            revision: None,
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

fn edge(from: &MeshDocument, dependency: &Item, status: EdgeStatus, to: Option<Endpoint>) -> Edge {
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
        evidence: dependency.evidence.clone(),
        note: dependency.note.clone(),
    }
}

fn satisfied_by(provider: &MeshDocument, dependency: &Item) -> bool {
    provider.interfaces.iter().any(|interface| {
        is_interface(interface.role)
            && interface.kind == dependency.kind
            && identity::matches(dependency.kind, &dependency.identity, &interface.identity)
    })
}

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

/// Whether a node id names a Graphit project rather than a resource or an outside system.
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
    if existing.note.is_none() {
        existing.note = other.note;
    }
}

/// Hides systems the reader may not see: each becomes `anon:<n>` with no name, versions or
/// counts, edges between two hidden systems are dropped, and evidence and notes on edges
/// touching a hidden system are removed. A resource or outside system stays only when a visible
/// system reaches it, and never names a hidden owner.
pub fn anonymise(graph: &mut MeshGraph, visible: impl Fn(&str) -> bool) {
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    for system in &graph.systems {
        if is_project_node(&system.id) && !visible(&system.id) {
            let alias = format!("anon:{}", names.len() + 1);
            names.insert(system.id.clone(), alias);
        }
    }
    let hidden = |id: &str| names.get(id).cloned();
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
        if touched {
            edge.evidence.clear();
            edge.note = None;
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
                    description: None,
                    anonymous: true,
                    version: None,
                    versions: Vec::new(),
                    aliases: Vec::new(),
                    labels: BTreeMap::new(),
                    interfaces: 0,
                    dependencies: 0,
                    updated_at: None,
                    mapped: system.mapped,
                };
                referenced.contains(alias)
            }
            None => true,
        });
}

#[cfg(test)]
mod tests;
