//! Turns documents into a graph: each dependency is matched to the systems whose interfaces
//! satisfy it. The Broker mirrors these rules so local and shared meshes agree.

use crate::declaration::is_interface;
use crate::identity;
use crate::model::{
    Edge, EdgeStatus, Endpoint, GRAPH_FORMAT, IMPACT_FORMAT, Impact, ImpactEntry, Item, Kind,
    MAX_EVIDENCE, MeshDocument, MeshGraph, SYSTEM_FORMAT, Scope, SystemDetail, SystemNode,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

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
            let id = edge_id(from, dependency, to.as_ref());
            Edge {
                id,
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
                Kind::Http | Kind::Grpc if dependency.host().is_some() => {
                    Some(edge(EdgeStatus::External, None, Vec::new()))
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
        let systems = self
            .systems
            .keys()
            .filter_map(|system| self.node(system, None))
            .collect();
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
        let edges: Vec<Edge> = self
            .starts(Versions::Default)
            .into_iter()
            .flat_map(|d| self.edges_from(d))
            .filter(|e| {
                matches!(
                    e.status,
                    EdgeStatus::Resolved | EdgeStatus::Ambiguous | EdgeStatus::Drift
                )
            })
            .collect();
        let points_to = |edge: &Edge, target: &str| {
            edge.to.as_ref().is_some_and(|to| to.system == target)
                || edge.candidates.iter().any(|c| c.system == target)
        };
        let mut seen = BTreeSet::from([system.to_owned()]);
        let mut queue: VecDeque<(String, usize, Vec<String>)> = VecDeque::new();
        let mut systems = Vec::new();
        for edge in &edges {
            let direct = points_to(edge, system)
                && edge.kind == kind
                && (identity.is_empty()
                    || identity::matches(kind, &edge.identity, &normalise(kind, identity)));
            if direct && seen.insert(edge.from.system.clone()) {
                queue.push_back((edge.from.system.clone(), 1, vec![edge.id.clone()]));
            }
        }
        while let Some((current, depth, path)) = queue.pop_front() {
            if depth < max_depth {
                for edge in &edges {
                    if points_to(edge, &current) && seen.insert(edge.from.system.clone()) {
                        let mut next = path.clone();
                        next.push(edge.id.clone());
                        queue.push_back((edge.from.system.clone(), depth + 1, next));
                    }
                }
            }
            if let Some(node) = self.node(&current, None) {
                systems.push(ImpactEntry {
                    system: node,
                    depth,
                    path,
                });
            }
        }
        Some(Impact {
            format: IMPACT_FORMAT.to_owned(),
            scope,
            origin: Endpoint {
                system: system.to_owned(),
                version: document.version.clone(),
            },
            kind,
            identity: identity.to_owned(),
            systems,
        })
    }
}

fn normalise(kind: Kind, identity: &str) -> String {
    crate::declaration::normalise_identity(kind, identity)
}

fn satisfied_by(provider: &MeshDocument, dependency: &Item) -> bool {
    provider.interfaces.iter().any(|interface| {
        is_interface(interface.role)
            && interface.kind == dependency.kind
            && identity::matches(dependency.kind, &dependency.identity, &interface.identity)
    })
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
        if !visible(&system.id) {
            let alias = format!("anon:{}", names.len() + 1);
            names.insert(system.id.clone(), alias);
        }
    }
    let hidden = |id: &str| names.get(id).cloned();
    graph.edges.retain(|e| {
        !(hidden(&e.from.system).is_some()
            && e.to.as_ref().is_none_or(|to| hidden(&to.system).is_some()))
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
            Some(alias) => {
                *system = SystemNode {
                    id: alias.clone(),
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
