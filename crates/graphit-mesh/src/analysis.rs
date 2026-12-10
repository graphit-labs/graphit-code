//! Questions answered over a resolved graph, so the local mesh and the Broker's answer them the
//! same way: what breaks if an interface changes, and what is affected if a system goes down.

use crate::identity;
use crate::model::{
    Edge, EdgeStatus, Effect, Endpoint, IMPACT_FORMAT, Impact, ImpactEntry, Kind, MeshGraph,
    OUTAGE_FORMAT, Outage, OutageEntry, SystemNode,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Whether `edge` reaches `system`, as its provider or one of its ambiguous candidates.
fn points_to(edge: &Edge, system: &str) -> bool {
    edge.to.as_ref().is_some_and(|to| to.system == system)
        || edge.candidates.iter().any(|c| c.system == system)
}

/// Edges a change or an outage travels along: those that reach a provider. Unresolved edges
/// name none; external ones only matter for an outage of the outside host.
fn live(edge: &Edge, external: bool) -> bool {
    match edge.status {
        EdgeStatus::Resolved | EdgeStatus::Ambiguous | EdgeStatus::Drift => true,
        EdgeStatus::External => external,
        EdgeStatus::Unresolved => false,
    }
}

/// Breadth-first walk from `origin` against the edges' direction (provider to consumer),
/// following only edges `follow` admits. Returns each reached system with its depth and path.
fn walk(
    edges: &[&Edge],
    origin: &str,
    max_depth: usize,
    first: impl Fn(&Edge) -> bool,
    follow: impl Fn(&Edge) -> bool,
) -> BTreeMap<String, (usize, Vec<String>)> {
    let mut reached: BTreeMap<String, (usize, Vec<String>)> = BTreeMap::new();
    let mut queue: VecDeque<(String, usize, Vec<String>)> = VecDeque::new();
    for edge in edges {
        if points_to(edge, origin)
            && first(edge)
            && edge.from.system != origin
            && !reached.contains_key(&edge.from.system)
        {
            let path = vec![edge.id.clone()];
            reached.insert(edge.from.system.clone(), (1, path.clone()));
            queue.push_back((edge.from.system.clone(), 1, path));
        }
    }
    while let Some((current, depth, path)) = queue.pop_front() {
        if depth >= max_depth {
            continue;
        }
        for edge in edges {
            if points_to(edge, &current)
                && follow(edge)
                && edge.from.system != origin
                && !reached.contains_key(&edge.from.system)
            {
                let mut next = path.clone();
                next.push(edge.id.clone());
                reached.insert(edge.from.system.clone(), (depth + 1, next.clone()));
                queue.push_back((edge.from.system.clone(), depth + 1, next));
            }
        }
    }
    reached
}

fn node<'g>(graph: &'g MeshGraph, id: &str) -> Option<&'g SystemNode> {
    graph.systems.iter().find(|s| s.id == id)
}

fn path_edges<'p>(graph: &MeshGraph, paths: impl Iterator<Item = &'p Vec<String>>) -> Vec<Edge> {
    let ids: BTreeSet<&String> = paths.flatten().collect();
    graph
        .edges
        .iter()
        .filter(|e| ids.contains(&e.id))
        .cloned()
        .collect()
}

/// Systems that break, directly or through others, if an interface of `origin` changes: the
/// consumers of a matching interface, then whoever depends on them. An empty `identity` means
/// every interface of `kind`.
pub fn impact(
    graph: &MeshGraph,
    origin: &Endpoint,
    kind: Kind,
    identity: &str,
    max_depth: usize,
) -> Option<Impact> {
    node(graph, &origin.system)?;
    let wanted = crate::declaration::normalise_identity(kind, identity);
    let edges: Vec<&Edge> = graph.edges.iter().filter(|e| live(e, false)).collect();
    let reached = walk(
        &edges,
        &origin.system,
        max_depth,
        |edge| {
            edge.kind == kind
                && (identity.is_empty()
                    || identity::matches(kind, &edge.identity, &wanted)
                    || identity::matches(kind, &wanted, &edge.identity))
        },
        // A consumer that breaks breaks whoever needs it at run time or build time.
        |_| true,
    );
    let mut systems: Vec<ImpactEntry> = reached
        .iter()
        .filter_map(|(id, (depth, path))| {
            Some(ImpactEntry {
                system: node(graph, id)?.clone(),
                depth: *depth,
                path: path.clone(),
            })
        })
        .collect();
    systems.sort_by(|a, b| (a.depth, &a.system.id).cmp(&(b.depth, &b.system.id)));
    Some(Impact {
        format: IMPACT_FORMAT.to_owned(),
        scope: graph.scope,
        origin: origin.clone(),
        kind,
        identity: identity.to_owned(),
        edges: path_edges(graph, systems.iter().map(|s| &s.path)),
        systems,
    })
}

/// Whether an outage travels along an edge, and how: synchronous kinds make the consumer fail,
/// a topic only stops or delays its messages, and a package is linked at build time.
fn carries(kind: Kind) -> Option<Effect> {
    match kind {
        Kind::Http | Kind::Grpc | Kind::Graphql | Kind::Database | Kind::Resource => {
            Some(Effect::Down)
        }
        Kind::Topic => Some(Effect::Degraded),
        Kind::Package => None,
    }
}

/// Systems affected, directly or through others, if `system` (a project, resource or outside
/// host id) becomes unavailable. A system reached only through synchronous dependencies is
/// `down`; one reached through a topic anywhere on every path is `degraded`.
pub fn outage(graph: &MeshGraph, system: &str, max_depth: usize) -> Option<Outage> {
    let origin = node(graph, system)?.clone();
    let edges: Vec<&Edge> = graph.edges.iter().filter(|e| live(e, true)).collect();
    let down = walk(
        &edges,
        system,
        max_depth,
        |e| carries(e.kind) == Some(Effect::Down),
        |e| carries(e.kind) == Some(Effect::Down),
    );
    let any = walk(
        &edges,
        system,
        max_depth,
        |e| carries(e.kind).is_some(),
        |e| carries(e.kind).is_some(),
    );
    let mut systems: Vec<OutageEntry> = any
        .iter()
        .filter_map(|(id, reach)| {
            let (effect, (depth, path)) = match down.get(id) {
                Some(reach) => (Effect::Down, reach),
                None => (Effect::Degraded, reach),
            };
            Some(OutageEntry {
                system: node(graph, id)?.clone(),
                effect,
                depth: *depth,
                path: path.clone(),
            })
        })
        .collect();
    systems
        .sort_by(|a, b| (a.effect, a.depth, &a.system.id).cmp(&(b.effect, b.depth, &b.system.id)));
    Some(Outage {
        format: OUTAGE_FORMAT.to_owned(),
        scope: graph.scope,
        edges: path_edges(graph, systems.iter().map(|s| &s.path)),
        origin,
        systems,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{GRAPH_FORMAT, NodeType, Scope};

    fn system(id: &str, node: NodeType) -> SystemNode {
        SystemNode {
            id: id.into(),
            node,
            name: Some(id.into()),
            anonymous: false,
            version: None,
            versions: Vec::new(),
            aliases: Vec::new(),
            labels: BTreeMap::new(),
            interfaces: 0,
            dependencies: 0,
            updated_at: None,
        }
    }

    fn edge(
        id: &str,
        kind: Kind,
        identity: &str,
        from: &str,
        to: &str,
        status: EdgeStatus,
    ) -> Edge {
        Edge {
            id: id.into(),
            kind,
            identity: identity.into(),
            from: Endpoint {
                system: from.into(),
                version: "main".into(),
            },
            to: Some(Endpoint {
                system: to.into(),
                version: "main".into(),
            }),
            status,
            origins: Vec::new(),
            version: None,
            target: None,
            candidates: Vec::new(),
            evidence: Vec::new(),
        }
    }

    /// web -http-> orders -resource-> db; billing -topic-> orders; reports -http-> billing;
    /// app -package-> orders; orders -http-> stripe (external).
    fn graph() -> MeshGraph {
        let p = NodeType::Project;
        MeshGraph {
            format: GRAPH_FORMAT.into(),
            scope: Scope::Local,
            systems: vec![
                system("web", p),
                system("orders", p),
                system("billing", p),
                system("reports", p),
                system("app", p),
                system("resource:postgres://db", NodeType::Resource),
                system("external:api.stripe.com", NodeType::External),
            ],
            edges: vec![
                edge(
                    "e1",
                    Kind::Http,
                    "GET /orders/{}",
                    "web",
                    "orders",
                    EdgeStatus::Resolved,
                ),
                edge(
                    "e2",
                    Kind::Resource,
                    "postgres://db/orders",
                    "orders",
                    "resource:postgres://db",
                    EdgeStatus::Resolved,
                ),
                edge(
                    "e3",
                    Kind::Topic,
                    "kafka:orders",
                    "billing",
                    "orders",
                    EdgeStatus::Resolved,
                ),
                edge(
                    "e4",
                    Kind::Http,
                    "POST /invoices",
                    "reports",
                    "billing",
                    EdgeStatus::Resolved,
                ),
                edge(
                    "e5",
                    Kind::Package,
                    "cargo:orders-client",
                    "app",
                    "orders",
                    EdgeStatus::Resolved,
                ),
                edge(
                    "e6",
                    Kind::Http,
                    "POST /v1/charges",
                    "orders",
                    "external:api.stripe.com",
                    EdgeStatus::External,
                ),
            ],
        }
    }

    #[test]
    fn an_outage_follows_sync_edges_as_down_and_topics_as_degraded() {
        let graph = graph();
        let down = super::outage(&graph, "resource:postgres://db", 5).unwrap();
        let seen: Vec<_> = down
            .systems
            .iter()
            .map(|s| (s.system.id.as_str(), s.effect, s.depth))
            .collect();
        assert_eq!(
            seen,
            [
                ("orders", Effect::Down, 1),
                ("web", Effect::Down, 2),
                ("billing", Effect::Degraded, 2),
                ("reports", Effect::Degraded, 3),
            ]
        );
        assert_eq!(down.systems[1].path, ["e2", "e1"]);
        assert_eq!(down.edges.len(), 4, "package edge e5 carries nothing");
        let stripe = super::outage(&graph, "external:api.stripe.com", 1).unwrap();
        assert_eq!(stripe.systems.len(), 1);
        assert_eq!(stripe.systems[0].system.id, "orders");
        assert!(super::outage(&graph, "nope", 3).is_none());
    }

    #[test]
    fn impact_starts_at_matching_consumers_and_returns_their_edges() {
        let graph = graph();
        let origin = Endpoint {
            system: "orders".into(),
            version: "main".into(),
        };
        let found = super::impact(&graph, &origin, Kind::Http, "GET /orders/:id", 3).unwrap();
        assert_eq!(found.systems.len(), 1);
        assert_eq!(found.systems[0].system.id, "web");
        assert_eq!(found.edges[0].id, "e1");
        let topics = super::impact(&graph, &origin, Kind::Topic, "", 3).unwrap();
        let ids: Vec<_> = topics
            .systems
            .iter()
            .map(|s| s.system.id.as_str())
            .collect();
        assert_eq!(ids, ["billing", "reports"]);
    }
}
