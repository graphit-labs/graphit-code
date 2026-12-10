//! The local service mesh: each local project's document, refreshed from its checkout on read,
//! resolved against the other local projects (a partial view; the Broker holds the whole mesh).

use graphit_core::ignore_rules::IgnoreScope;
use graphit_mesh::declaration::{Declared, DeclaredEvidence, Ignored};
use graphit_mesh::{
    Corpus, Declarations, EdgeStatus, Kind, MeshDocument, Origin, ProjectRef, Refresh, Role, Scope,
    Side, Store, Target, Versions,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// One local project checkout as the mesh sees it.
pub(crate) struct LocalSystem {
    pub project: ProjectRef,
    pub version: String,
    pub commit: Option<String>,
    /// `<project runtime>/mesh`.
    pub store: PathBuf,
    /// `<checkout>/<brand directory>/mesh.yaml`.
    pub declarations: PathBuf,
}

impl LocalSystem {
    pub(crate) fn store(&self) -> Store {
        Store::new(&self.store)
    }

    /// Re-reads the checkout's changed files into the version's document.
    pub(crate) fn refresh(&self, scope: &IgnoreScope) -> std::io::Result<Refresh> {
        self.store().refresh(
            scope,
            &self.declarations,
            self.project.clone(),
            &self.version,
            self.commit.clone(),
        )
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ReadOperation {
    Graph,
    System,
    Consumers,
    Providers,
    Impact,
    Drift,
    /// What is affected if a system, resource or outside host becomes unavailable.
    Outage,
    /// The selected project's own declarations file.
    Declarations,
}

/// Default and largest depth an outage is followed to.
pub(crate) const OUTAGE_DEPTH: usize = 6;
pub(crate) const MAX_OUTAGE_DEPTH: usize = 12;

/// The node an outage starts from: a project (id or name) or a resource or outside host id.
pub(crate) fn outage_node(
    graph: &graphit_mesh::MeshGraph,
    corpus: Option<&Corpus<'_>>,
    reference: &str,
) -> Option<String> {
    if graph.systems.iter().any(|s| s.id == reference) {
        return Some(reference.to_owned());
    }
    if let Some(found) = corpus.and_then(|c| c.find(reference)) {
        return Some(found.to_owned());
    }
    let lower = reference.to_ascii_lowercase();
    graph
        .systems
        .iter()
        .find(|s| {
            s.name
                .as_deref()
                .is_some_and(|n| n.to_ascii_lowercase() == lower)
        })
        .map(|s| s.id.clone())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReadInput {
    pub operation: ReadOperation,
    /// A project id or name; omitted: the selected project.
    #[serde(default)]
    pub system: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub kind: Option<Kind>,
    #[serde(default)]
    pub identity: Option<String>,
    #[serde(default)]
    pub depth: Option<usize>,
    /// Graph: `default` (each system's default version) or `all`.
    #[serde(default)]
    pub versions: Option<String>,
}

/// Answers a read over every stored local document. `current` names the selected project.
pub(crate) fn read(
    input: ReadInput,
    current: &LocalSystem,
    documents: &[MeshDocument],
) -> Result<Value, &'static str> {
    let corpus = Corpus::new(documents);
    let system = input.system.as_deref().unwrap_or(&current.project.id);
    let version = match (&input.version, input.system.is_none()) {
        (Some(version), _) => Some(version.as_str()),
        (None, true) => Some(current.version.as_str()),
        (None, false) => None,
    };
    let filter = |edge: &graphit_mesh::Edge| {
        input.kind.is_none_or(|kind| edge.kind == kind)
            && input.identity.as_deref().is_none_or(|identity| {
                let kind = input.kind.unwrap_or(edge.kind);
                let identity = graphit_mesh::declaration::normalise_identity(kind, identity);
                graphit_mesh::identity::matches(kind, &edge.identity, &identity)
                    || graphit_mesh::identity::matches(kind, &identity, &edge.identity)
            })
    };
    let value = match input.operation {
        ReadOperation::Graph => {
            let versions = match input.versions.as_deref() {
                None | Some("default") => Versions::Default,
                Some("all") => Versions::All,
                Some(_) => return Err("invalid_versions"),
            };
            serde_json::to_value(corpus.graph(Scope::Local, versions))
        }
        ReadOperation::System => {
            let detail = corpus
                .system(Scope::Local, system, version)
                .ok_or("mesh_system_not_found")?;
            serde_json::to_value(detail)
        }
        ReadOperation::Consumers | ReadOperation::Providers => {
            let detail = corpus
                .system(Scope::Local, system, version)
                .ok_or("mesh_system_not_found")?;
            let edges: Vec<_> = if input.operation == ReadOperation::Consumers {
                detail.inbound
            } else {
                detail.outbound
            };
            let edges: Vec<_> = edges.into_iter().filter(|e| filter(e)).collect();
            Ok(
                json!({"format": graphit_mesh::GRAPH_FORMAT, "scope": Scope::Local, "system": detail.system, "edges": edges}),
            )
        }
        ReadOperation::Impact => {
            let kind = input.kind.ok_or("kind_required")?;
            let impact = corpus
                .impact(
                    Scope::Local,
                    system,
                    version,
                    kind,
                    input.identity.as_deref().unwrap_or(""),
                    input.depth.unwrap_or(3).clamp(1, 8),
                )
                .ok_or("mesh_system_not_found")?;
            serde_json::to_value(impact)
        }
        ReadOperation::Outage => {
            let graph = corpus.graph(Scope::Local, Versions::Default);
            let node = outage_node(&graph, Some(&corpus), system).ok_or("mesh_system_not_found")?;
            let depth = input
                .depth
                .unwrap_or(OUTAGE_DEPTH)
                .clamp(1, MAX_OUTAGE_DEPTH);
            serde_json::to_value(
                graphit_mesh::analysis::outage(&graph, &node, depth)
                    .ok_or("mesh_system_not_found")?,
            )
        }
        ReadOperation::Declarations => {
            let declarations =
                Declarations::load(&current.declarations).map_err(|_| "invalid_declarations")?;
            Ok(json!({
                "format": "graphit.mesh.declarations/v1",
                "system": current.project,
                "version": current.version,
                "declarations": declarations,
            }))
        }
        ReadOperation::Drift => {
            let graph = corpus.graph(Scope::Local, Versions::All);
            let named = input
                .system
                .as_deref()
                .map(|s| corpus.find(s).ok_or("mesh_system_not_found"))
                .transpose()?;
            let edges: Vec<_> = graph
                .edges
                .into_iter()
                .filter(|e| {
                    matches!(
                        e.status,
                        EdgeStatus::Drift | EdgeStatus::Unresolved | EdgeStatus::Ambiguous
                    )
                })
                .filter(|e| {
                    named.is_none_or(|s| {
                        e.from.system == s || e.to.as_ref().is_some_and(|t| t.system == s)
                    })
                })
                .filter(|e| filter(e))
                .collect();
            Ok(
                json!({"format": graphit_mesh::GRAPH_FORMAT, "scope": Scope::Local, "systems": graph.systems, "edges": edges}),
            )
        }
    };
    value.map_err(|_| "invalid_response")
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WriteSide {
    Provides,
    Consumes,
    Ignore,
    Alias,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EvidenceInput {
    pub path: String,
    #[serde(default)]
    pub line: Option<u32>,
    #[serde(default)]
    pub end_line: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SaveInput {
    pub side: WriteSide,
    #[serde(default)]
    pub kind: Option<Kind>,
    /// The interface or dependency identity; for `alias`, the alias.
    pub identity: String,
    #[serde(default)]
    pub role: Option<Role>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub attributes: BTreeMap<String, String>,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub target_version: Option<String>,
    #[serde(default)]
    pub evidence: Vec<EvidenceInput>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeleteInput {
    pub side: WriteSide,
    #[serde(default)]
    pub kind: Option<Kind>,
    pub identity: String,
    #[serde(default)]
    pub target: Option<String>,
}

fn target(project: Option<String>, version: Option<String>) -> Option<Target> {
    project
        .filter(|p| !p.trim().is_empty())
        .map(|project| Target {
            project: project.trim().to_owned(),
            version: version.filter(|v| !v.is_empty()),
        })
}

fn side(side: WriteSide) -> Option<Side> {
    match side {
        WriteSide::Provides => Some(Side::Provides),
        WriteSide::Consumes => Some(Side::Consumes),
        WriteSide::Ignore | WriteSide::Alias => None,
    }
}

/// Records a relation, suppression or alias in the checkout's declarations file.
pub(crate) fn save(file: &Path, input: SaveInput, origin: Origin) -> Result<Value, &'static str> {
    let identity = input.identity.trim().to_owned();
    if identity.is_empty() || identity.len() > 512 {
        return Err("invalid_identity");
    }
    let mut declarations = Declarations::load(file).map_err(|_| "invalid_declarations")?;
    match input.side {
        WriteSide::Alias => {
            let alias = identity.to_ascii_lowercase();
            if !declarations.aliases.contains(&alias) {
                declarations.aliases.push(alias);
                declarations.aliases.sort();
            }
        }
        WriteSide::Ignore => {
            let kind = input.kind.ok_or("kind_required")?;
            let rule = Ignored { kind, identity };
            if !declarations.ignore.contains(&rule) {
                declarations.ignore.push(rule);
            }
        }
        WriteSide::Provides | WriteSide::Consumes => {
            let kind = input.kind.ok_or("kind_required")?;
            let side = side(input.side).expect("relation side");
            if input.role.is_some_and(|role| !side.accepts(role)) {
                return Err("role_does_not_fit_side");
            }
            declarations.upsert(
                side,
                Declared {
                    kind,
                    identity,
                    role: input.role,
                    version: input.version,
                    attributes: input.attributes,
                    target: target(input.target, input.target_version),
                    origin,
                    evidence: input
                        .evidence
                        .into_iter()
                        .take(graphit_mesh::MAX_EVIDENCE)
                        .map(|e| DeclaredEvidence {
                            path: e.path,
                            line: e.line,
                            end_line: e.end_line,
                        })
                        .collect(),
                    note: input.note.filter(|n| !n.trim().is_empty()),
                },
            );
        }
    }
    declarations
        .save(file)
        .map_err(|_| "declarations_unwritable")?;
    Ok(json!({"saved": true}))
}

/// Removes a relation, suppression or alias from the checkout's declarations file.
pub(crate) fn delete(file: &Path, input: DeleteInput) -> Result<Value, &'static str> {
    let mut declarations = Declarations::load(file).map_err(|_| "invalid_declarations")?;
    let identity = input.identity.trim();
    let removed = match input.side {
        WriteSide::Alias => {
            let alias = identity.to_ascii_lowercase();
            let before = declarations.aliases.len();
            declarations.aliases.retain(|a| *a != alias);
            before != declarations.aliases.len()
        }
        WriteSide::Ignore => {
            let kind = input.kind.ok_or("kind_required")?;
            let before = declarations.ignore.len();
            declarations
                .ignore
                .retain(|rule| !(rule.kind == kind && rule.identity == identity));
            before != declarations.ignore.len()
        }
        WriteSide::Provides | WriteSide::Consumes => {
            let kind = input.kind.ok_or("kind_required")?;
            let target = target(input.target, None);
            declarations.remove(
                side(input.side).expect("relation side"),
                kind,
                identity,
                target.as_ref(),
            )
        }
    };
    if !removed {
        return Err("declaration_not_found");
    }
    declarations
        .save(file)
        .map_err(|_| "declarations_unwritable")?;
    Ok(json!({"deleted": true}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn system(dir: &Path, id: &str, version: &str) -> LocalSystem {
        LocalSystem {
            project: ProjectRef {
                id: id.into(),
                name: id.into(),
            },
            version: version.into(),
            commit: None,
            store: dir.join("store").join(id),
            declarations: dir.join(id).join(".graphit/mesh.yaml"),
        }
    }

    fn scope(root: &Path) -> IgnoreScope {
        IgnoreScope::load(root, "", Some(".astignore"), &[".git/"]).unwrap()
    }

    #[test]
    fn save_refresh_read_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        let orders = system(dir.path(), "orders", "main");
        let payments = system(dir.path(), "payments", "main");
        for (system, source) in [
            (
                &orders,
                "fetch('http://payments/pay', { method: 'POST' });\n",
            ),
            (&payments, "const app = express();\napp.post('/pay', h);\n"),
        ] {
            let root = dir.path().join(&system.project.id);
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(root.join("index.js"), source).unwrap();
        }
        let input = |operation: &str, extra: Value| -> ReadInput {
            let mut value = json!({"operation": operation});
            value
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            serde_json::from_value(value).unwrap()
        };
        let refresh_all = || -> Vec<MeshDocument> {
            [&orders, &payments]
                .iter()
                .map(|s| {
                    s.refresh(&scope(&dir.path().join(&s.project.id)))
                        .unwrap()
                        .document
                })
                .collect()
        };
        let documents = refresh_all();
        let providers = read(input("providers", json!({})), &orders, &documents).unwrap();
        assert_eq!(providers["edges"][0]["status"], "resolved");
        assert_eq!(providers["edges"][0]["to"]["system"], "payments");
        let consumers = read(
            input(
                "consumers",
                json!({"system": "payments", "kind": "http", "identity": "POST /pay"}),
            ),
            &orders,
            &documents,
        )
        .unwrap();
        assert_eq!(consumers["edges"].as_array().unwrap().len(), 1);
        let impact = read(
            input(
                "impact",
                json!({"system": "payments", "kind": "http", "identity": "POST /pay"}),
            ),
            &orders,
            &documents,
        )
        .unwrap();
        assert_eq!(impact["systems"][0]["system"]["id"], "orders");

        let saved: SaveInput = serde_json::from_value(json!({
            "side": "consumes", "kind": "topic", "identity": "kafka:payments.done",
            "evidence": [{"path": "index.js", "line": 1}], "note": "listener added in this change"
        }))
        .unwrap();
        save(&orders.declarations, saved, Origin::Agent).unwrap();
        let documents = refresh_all();
        let drift = read(input("drift", json!({})), &orders, &documents).unwrap();
        assert_eq!(drift["edges"][0]["identity"], "kafka:payments.done");
        assert_eq!(drift["edges"][0]["status"], "unresolved");
        assert_eq!(drift["edges"][0]["origins"][0], "agent");

        let deleted: DeleteInput = serde_json::from_value(
            json!({"side": "consumes", "kind": "topic", "identity": "kafka:payments.done"}),
        )
        .unwrap();
        delete(&orders.declarations, deleted).unwrap();
        let documents = refresh_all();
        let drift = read(input("drift", json!({})), &orders, &documents).unwrap();
        assert!(drift["edges"].as_array().unwrap().is_empty());
        let missing: DeleteInput =
            serde_json::from_value(json!({"side": "alias", "identity": "x"})).unwrap();
        assert_eq!(
            delete(&orders.declarations, missing),
            Err("declaration_not_found")
        );

        // A person declares that payments uses a database: its outage takes payments down,
        // and orders with it.
        let database: SaveInput = serde_json::from_value(json!({
            "side": "consumes", "kind": "resource", "identity": "postgresql://payments-db:5432/ledger"
        }))
        .unwrap();
        save(&payments.declarations, database, Origin::Declared).unwrap();
        let documents = refresh_all();
        let declared = read(input("declarations", json!({})), &payments, &documents).unwrap();
        assert_eq!(
            declared["declarations"]["consumes"][0]["identity"],
            "postgresql://payments-db:5432/ledger"
        );
        let outage = read(
            input(
                "outage",
                json!({"system": "resource:postgres://payments-db"}),
            ),
            &orders,
            &documents,
        )
        .unwrap();
        assert_eq!(outage["format"], "graphit.mesh.outage/v1");
        let hit: Vec<_> = outage["systems"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["system"]["id"].as_str().unwrap(),
                    s["effect"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(hit, [("payments", "down"), ("orders", "down")]);
        let by_name = read(
            input("outage", json!({"system": "payments"})),
            &orders,
            &documents,
        )
        .unwrap();
        assert_eq!(by_name["systems"][0]["system"]["id"], "orders");
        assert_eq!(
            read(
                input("outage", json!({"system": "nowhere"})),
                &orders,
                &documents
            ),
            Err("mesh_system_not_found")
        );
    }
}
