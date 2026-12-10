use super::*;
use crate::model::{DOCUMENT_FORMAT, Origin, ProjectRef, Role, Target};

fn doc(id: &str, version: &str, interfaces: Vec<Item>, dependencies: Vec<Item>) -> MeshDocument {
    MeshDocument {
        format: DOCUMENT_FORMAT.into(),
        project: ProjectRef {
            id: id.into(),
            name: id.trim_start_matches("id-").into(),
        },
        version: version.into(),
        commit: None,
        generated_at: format!("2026-12-10T00:00:0{}Z", version.len() % 10),
        digest: String::new(),
        aliases: Vec::new(),
        interfaces,
        dependencies,
    }
}

fn serve(identity: &str) -> Item {
    Item::new(Kind::Http, identity, Role::Serves)
}

fn call(identity: &str) -> Item {
    Item::new(Kind::Http, identity, Role::Calls)
}

fn status_of(graph: &MeshGraph, identity: &str) -> (EdgeStatus, Option<String>) {
    let edge = graph
        .edges
        .iter()
        .find(|e| e.identity == identity)
        .unwrap_or_else(|| panic!("no edge {identity}: {:?}", graph.edges));
    (edge.status, edge.to.as_ref().map(|t| t.system.clone()))
}

#[test]
fn resolution_statuses() {
    let mut payments = doc(
        "id-payments",
        "main",
        vec![serve("POST /pay"), serve("GET /pay/{}")],
        vec![],
    );
    payments.aliases = vec!["payments-svc".into()];
    let stock = doc(
        "id-stock",
        "main",
        vec![
            serve("GET /stock/{}"),
            Item::new(Kind::Database, "sql:stock", Role::Owns),
        ],
        vec![],
    );
    let stock_copy = doc("id-stock2", "main", vec![serve("GET /stock/{}")], vec![]);
    let orders = doc(
        "id-orders",
        "main",
        vec![serve("GET /orders/{}")],
        vec![
            call("POST /pay").attribute("host", "payments-svc.internal"),
            call("GET /stock/{}"),
            call("DELETE /pay").attribute("host", "payments-svc"),
            call("GET /v1/charges").attribute("host", "api.stripe.com"),
            Item::new(Kind::Package, "npm:left-pad", Role::Links),
            Item::new(Kind::Database, "sql:audit", Role::Writes),
            Item::new(Kind::Topic, "kafka:nobody", Role::Subscribes),
            call("GET /orders/{}"),
            call("GET /x").attribute("host", "nowhere"),
        ],
    );
    let docs = [payments, stock, stock_copy, orders];
    let corpus = Corpus::new(&docs);
    let graph = corpus.graph(Scope::Local, Versions::Default);
    assert_eq!(
        status_of(&graph, "POST /pay"),
        (EdgeStatus::Resolved, Some("id-payments".into()))
    );
    let ambiguous = graph
        .edges
        .iter()
        .find(|e| e.identity == "GET /stock/{}")
        .unwrap();
    assert_eq!(ambiguous.status, EdgeStatus::Ambiguous);
    assert_eq!(ambiguous.to.as_ref().unwrap().system, "id-stock");
    assert_eq!(ambiguous.candidates.len(), 2);
    assert_eq!(
        status_of(&graph, "DELETE /pay"),
        (EdgeStatus::Drift, Some("id-payments".into()))
    );
    assert_eq!(
        status_of(&graph, "GET /v1/charges"),
        (EdgeStatus::External, None)
    );
    assert_eq!(
        status_of(&graph, "npm:left-pad"),
        (EdgeStatus::External, None)
    );
    assert_eq!(
        status_of(&graph, "kafka:nobody"),
        (EdgeStatus::Unresolved, None)
    );
    assert_eq!(status_of(&graph, "GET /x"), (EdgeStatus::External, None));
    assert!(
        !graph.edges.iter().any(|e| e.identity == "sql:audit"),
        "unknown table"
    );
    assert!(
        !graph.edges.iter().any(|e| e.identity == "GET /orders/{}"),
        "self call"
    );
    assert_eq!(graph.systems.len(), 4);
}

#[test]
fn targets_topics_versions_and_packages() {
    let lib_v1 = doc(
        "id-lib",
        "release/1",
        vec![Item::new(Kind::Package, "cargo:shop-lib", Role::Exports).version(Some("1.4.0"))],
        vec![],
    );
    let lib_main = doc(
        "id-lib",
        "main",
        vec![Item::new(Kind::Package, "cargo:shop-lib", Role::Exports).version(Some("2.0.0"))],
        vec![],
    );
    let events = doc(
        "id-events",
        "main",
        vec![Item::new(
            Kind::Topic,
            "kafka:orders.created",
            Role::Publishes,
        )],
        vec![],
    );
    let mut declared = call("POST /refund");
    declared.target = Some(Target {
        project: "Payments".into(),
        version: None,
    });
    declared.origin = Origin::Agent;
    let app = doc(
        "id-app",
        "feature/x",
        vec![],
        vec![
            Item::new(Kind::Package, "cargo:shop-lib", Role::Links).version(Some("^1.2")),
            Item::new(Kind::Topic, "topic:orders.created", Role::Subscribes),
            declared,
        ],
    );
    let payments = doc("id-payments", "main", vec![serve("POST /pay")], vec![]);
    let docs = [lib_v1, lib_main, events, app, payments];
    let corpus = Corpus::new(&docs);
    let all = corpus.graph(Scope::Local, Versions::All);
    let package = all.edges.iter().find(|e| e.kind == Kind::Package).unwrap();
    assert_eq!(package.status, EdgeStatus::Resolved);
    assert_eq!(package.to.as_ref().unwrap().version, "release/1");
    assert_eq!(
        status_of(&all, "topic:orders.created"),
        (EdgeStatus::Resolved, Some("id-events".into()))
    );
    let refund = all
        .edges
        .iter()
        .find(|e| e.identity == "POST /refund")
        .unwrap();
    assert_eq!(refund.status, EdgeStatus::Drift);
    assert_eq!(refund.target.as_deref(), Some("Payments"));
    assert_eq!(refund.origins, [Origin::Agent]);
    // The default view starts from each system's default version; `id-app` has only a branch.
    assert_eq!(corpus.default_document("id-lib").unwrap().version, "main");
    assert_eq!(
        corpus.default_document("id-app").unwrap().version,
        "feature/x"
    );

    let detail = corpus
        .system(Scope::Local, "lib", Some("release/1"))
        .unwrap();
    assert_eq!(detail.inbound.len(), 1);
    assert!(detail.outbound.is_empty());
    assert_eq!(detail.system.versions, ["main", "release/1"]);
}

#[test]
fn impact_follows_consumers_transitively() {
    let payments = doc(
        "id-payments",
        "main",
        vec![serve("POST /pay"), serve("GET /status")],
        vec![],
    );
    let orders = doc(
        "id-orders",
        "main",
        vec![serve("GET /orders/{}")],
        vec![call("POST /pay")],
    );
    let web = doc("id-web", "main", vec![], vec![call("GET /orders/{}")]);
    let monitor = doc("id-monitor", "main", vec![], vec![call("GET /status")]);
    let docs = [payments, orders, web, monitor];
    let corpus = Corpus::new(&docs);
    let impact = corpus
        .impact(Scope::Local, "payments", None, Kind::Http, "post /pay", 3)
        .unwrap();
    let got: Vec<_> = impact
        .systems
        .iter()
        .map(|e| (e.system.id.as_str(), e.depth, e.path.len()))
        .collect();
    assert_eq!(got, [("id-orders", 1, 1), ("id-web", 2, 2)]);
    let shallow = corpus
        .impact(Scope::Local, "payments", None, Kind::Http, "", 1)
        .unwrap();
    let ids: Vec<_> = shallow
        .systems
        .iter()
        .map(|e| e.system.id.as_str())
        .collect();
    assert_eq!(ids, ["id-monitor", "id-orders"]);
}

#[test]
fn anonymise_hides_unreadable_systems() {
    let payments = doc("id-payments", "main", vec![serve("POST /pay")], vec![]);
    let secret = doc(
        "id-secret",
        "main",
        vec![serve("GET /s")],
        vec![call("POST /pay")],
    );
    let hidden_peer = doc("id-hidden2", "main", vec![], vec![call("GET /s")]);
    let orders = doc("id-orders", "main", vec![], vec![call("GET /s")]);
    let docs = [payments, secret, hidden_peer, orders];
    let corpus = Corpus::new(&docs);
    let mut graph = corpus.graph(Scope::Broker, Versions::Default);
    anonymise(&mut graph, |id| id == "id-payments" || id == "id-orders");
    let ids: Vec<_> = graph.systems.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["id-orders", "id-payments", "anon:2"]);
    assert!(
        graph
            .systems
            .iter()
            .all(|s| !s.anonymous || s.name.is_none())
    );
    assert_eq!(graph.edges.len(), 2, "{:?}", graph.edges);
    assert!(graph.edges.iter().all(|e| e.from.system != "id-hidden2"));
    assert!(
        graph
            .edges
            .iter()
            .filter(|e| e.from.system.starts_with("anon:"))
            .all(|e| e.evidence.is_empty())
    );
}
