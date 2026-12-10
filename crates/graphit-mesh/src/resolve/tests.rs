use super::*;
use crate::file::MeshFile;
use crate::model::{Origin, ProjectRef};

fn doc(id: &str, version: &str, text: &str) -> MeshDocument {
    MeshFile::parse(text).unwrap().document(
        ProjectRef {
            id: id.into(),
            name: id.trim_start_matches("id-").into(),
        },
        version,
        None,
        format!("2026-12-10T00:00:0{}Z", version.len() % 10),
    )
}

fn edge_of<'g>(graph: &'g MeshGraph, from: &str, identity: &str) -> &'g Edge {
    graph
        .edges
        .iter()
        .find(|e| e.from.system == from && e.identity == identity)
        .unwrap_or_else(|| panic!("no edge {from} {identity}"))
}

fn corpus_documents() -> Vec<MeshDocument> {
    vec![
        doc(
            "id-orders",
            "main",
            r#"
description: Orders API
aliases: [orders-svc]
provides:
  - { kind: http, identity: "GET /orders/{id}" }
  - { kind: resource, identity: "postgres://orders-db" }
consumes:
  - kind: http
    identity: POST /pay
    target: { project: id-payments, name: payments }
    evidence: [{ path: src/pay.rs, line: 3 }]
  - { kind: http, identity: POST /refunds, target: { project: id-payments } }
  - { kind: http, identity: GET /stock, target: { project: id-inventory, name: inventory } }
  - { kind: http, identity: POST /v1/charges, target: { external: stripe } }
  - { kind: resource, identity: "postgresql://app@orders-db:5432/orders" }
  - { kind: resource, identity: "redis://localhost:6379" }
  - { kind: http, identity: GET /self, target: { project: id-orders } }
  - { kind: topic, identity: "kafka:nowhere" }
externals:
  - { id: stripe, name: Stripe, aliases: [api.stripe.com] }
"#,
        ),
        doc(
            "id-payments",
            "main",
            r#"
provides:
  - { kind: http, identity: POST /pay }
consumes:
  - { kind: resource, identity: "postgres://orders-db/ledger" }
  - { kind: resource, identity: "redis://localhost" }
"#,
        ),
        doc(
            "id-payments",
            "v2",
            r#"
provides:
  - { kind: http, identity: POST /pay }
  - { kind: http, identity: POST /refunds }
"#,
        ),
        doc(
            "id-reports",
            "main",
            r#"
consumes:
  - { kind: http, identity: "GET /orders/42", target: { project: id-orders, name: orders } }
"#,
        ),
    ]
}

#[test]
fn targets_resolve_drift_stay_unmapped_or_go_outside() {
    let documents = corpus_documents();
    let corpus = Corpus::new(&documents);
    let graph = corpus.graph(Scope::Local, Versions::Default);
    let pay = edge_of(&graph, "id-orders", "POST /pay");
    assert_eq!(pay.status, EdgeStatus::Resolved);
    assert_eq!(pay.to.as_ref().unwrap().system, "id-payments");
    assert_eq!(pay.evidence[0].start_line, 3);
    assert_eq!(pay.origins, [Origin::Agent]);
    // payments' default version does not serve the refund route: one side is out of date.
    assert_eq!(
        edge_of(&graph, "id-orders", "POST /refunds").status,
        EdgeStatus::Drift
    );
    let stock = edge_of(&graph, "id-orders", "GET /stock");
    assert_eq!(stock.status, EdgeStatus::Unresolved);
    assert_eq!(stock.to.as_ref().unwrap().system, "id-inventory");
    let charges = edge_of(&graph, "id-orders", "POST /v1/charges");
    assert_eq!(charges.status, EdgeStatus::External);
    assert_eq!(charges.to.as_ref().unwrap().system, "external:stripe");
    let nowhere = edge_of(&graph, "id-orders", "kafka:nowhere");
    assert_eq!(nowhere.status, EdgeStatus::Unresolved);
    assert!(nowhere.to.is_none());
    assert!(
        !graph.edges.iter().any(|e| e.identity == "GET /self"),
        "a system does not depend on itself"
    );
    assert_eq!(
        edge_of(&graph, "id-reports", "GET /orders/{}").status,
        EdgeStatus::Resolved
    );

    let node = |id: &str| graph.systems.iter().find(|s| s.id == id).unwrap();
    let inventory = node("id-inventory");
    assert!(!inventory.mapped);
    assert_eq!(inventory.name.as_deref(), Some("inventory"));
    assert_eq!(node("id-orders").description.as_deref(), Some("Orders API"));
    let stripe = node("external:stripe");
    assert_eq!(stripe.node, NodeType::External);
    assert_eq!(stripe.name.as_deref(), Some("Stripe"));
    assert_eq!(stripe.aliases, ["api.stripe.com"]);
}

#[test]
fn resources_are_shared_nodes_unless_local_and_record_their_owners() {
    let documents = corpus_documents();
    let graph = Corpus::new(&documents).graph(Scope::Local, Versions::Default);
    let shared = "resource:postgres://orders-db";
    let users: BTreeSet<&str> = graph
        .edges
        .iter()
        .filter(|e| e.to.as_ref().is_some_and(|t| t.system == shared))
        .map(|e| e.from.system.as_str())
        .collect();
    assert_eq!(users, BTreeSet::from(["id-orders", "id-payments"]));
    let db = graph.systems.iter().find(|s| s.id == shared).unwrap();
    assert_eq!(db.node, NodeType::Resource);
    assert_eq!(db.labels["engine"], ["postgres"]);
    assert_eq!(db.labels["owner"], ["id-orders"]);
    // `localhost` is a different cache for each system that names it.
    let caches: BTreeSet<&str> = graph
        .systems
        .iter()
        .filter(|s| s.id.starts_with("resource:redis://"))
        .map(|s| s.id.as_str())
        .collect();
    assert_eq!(caches.len(), 2);
    assert!(caches.iter().all(|c| c.contains('@')));
}

#[test]
fn versions_systems_and_impact() {
    let documents = corpus_documents();
    let corpus = Corpus::new(&documents);
    assert_eq!(corpus.find("Orders-Svc"), Some("id-orders"));
    assert_eq!(corpus.find("payments"), Some("id-payments"));
    let all = corpus.graph(Scope::Local, Versions::All);
    assert!(all.edges.iter().all(|e| e.from.version == "main"));
    // A pinned provider version resolves against that version.
    let pinned = doc(
        "id-billing",
        "main",
        "consumes:\n  - { kind: http, identity: POST /refunds, target: { project: id-payments, version: v2 } }\n",
    );
    let mut more = documents.clone();
    more.push(pinned);
    let graph = Corpus::new(&more).graph(Scope::Local, Versions::Default);
    let refunds = edge_of(&graph, "id-billing", "POST /refunds");
    assert_eq!(refunds.status, EdgeStatus::Resolved);
    assert_eq!(refunds.to.as_ref().unwrap().version, "v2");

    let detail = corpus.system(Scope::Local, "payments", None).unwrap();
    assert_eq!(detail.inbound.len(), 2);
    assert_eq!(detail.outbound.len(), 2);
    let impact = corpus
        .impact(
            Scope::Local,
            "orders",
            None,
            Kind::Http,
            "GET /orders/:id",
            3,
        )
        .unwrap();
    assert_eq!(impact.systems[0].system.id, "id-reports");
    assert_eq!(impact.edges.len(), 1);
}

#[test]
fn anonymise_hides_systems_their_evidence_and_their_owners() {
    let documents = corpus_documents();
    let graph = Corpus::new(&documents).graph(Scope::Local, Versions::Default);

    let mut hidden = graph.clone();
    anonymise(&mut hidden, |id| id != "id-payments");
    let pay = hidden
        .edges
        .iter()
        .find(|e| e.identity == "POST /pay")
        .unwrap();
    assert!(pay.to.as_ref().unwrap().system.starts_with("anon:"));
    assert!(pay.evidence.is_empty());
    let anon = hidden.systems.iter().find(|s| s.anonymous).unwrap();
    assert!(anon.name.is_none());
    // payments' own local cache reveals nothing once payments is hidden.
    assert!(
        !hidden
            .systems
            .iter()
            .any(|s| s.labels.get("local_to") == Some(&vec!["id-payments".to_owned()]))
    );

    // Hiding the owner keeps the database (payments reaches it) without naming its owner.
    let mut ownerless = graph.clone();
    anonymise(&mut ownerless, |id| id != "id-orders");
    let db = ownerless
        .systems
        .iter()
        .find(|s| s.id == "resource:postgres://orders-db")
        .unwrap();
    assert!(!db.labels.contains_key("owner"));
}
