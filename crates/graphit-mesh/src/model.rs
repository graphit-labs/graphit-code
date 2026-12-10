//! Wire shapes of the mesh (`graphit.mesh/v1` and friends), mirrored by the Broker.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const DOCUMENT_FORMAT: &str = "graphit.mesh/v1";
pub const GRAPH_FORMAT: &str = "graphit.mesh.graph/v1";
pub const SYSTEM_FORMAT: &str = "graphit.mesh.system/v1";
pub const IMPACT_FORMAT: &str = "graphit.mesh.impact/v1";
pub const OUTAGE_FORMAT: &str = "graphit.mesh.outage/v1";
/// At most this many evidence locations are kept per item or edge.
pub const MAX_EVIDENCE: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Http,
    Grpc,
    Graphql,
    Topic,
    Package,
    /// A table or view in a SQL schema.
    Database,
    /// Infrastructure a system connects to: a database server, cache, search engine, object
    /// store or message broker, named `engine://host[/name]`.
    Resource,
}

impl Kind {
    pub const ALL: [Kind; 7] = [
        Kind::Http,
        Kind::Grpc,
        Kind::Graphql,
        Kind::Topic,
        Kind::Package,
        Kind::Database,
        Kind::Resource,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Http => "http",
            Kind::Grpc => "grpc",
            Kind::Graphql => "graphql",
            Kind::Topic => "topic",
            Kind::Package => "package",
            Kind::Database => "database",
            Kind::Resource => "resource",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == text)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    // Interfaces.
    Serves,
    Publishes,
    Owns,
    Exports,
    // Dependencies.
    Calls,
    Subscribes,
    Links,
    Reads,
    Writes,
    /// Connects to a resource.
    Uses,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    #[default]
    Extracted,
    Declared,
    Agent,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    High,
    #[default]
    Medium,
    Low,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    /// A project id or a case-insensitive project name.
    pub project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub kind: Kind,
    pub identity: String,
    pub role: Role,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Target>,
    #[serde(default)]
    pub origin: Origin,
    #[serde(default)]
    pub confidence: Confidence,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<Evidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl Item {
    pub fn new(kind: Kind, identity: impl Into<String>, role: Role) -> Self {
        Self {
            kind,
            identity: identity.into(),
            role,
            version: None,
            attributes: BTreeMap::new(),
            target: None,
            origin: Origin::Extracted,
            confidence: Confidence::Medium,
            evidence: Vec::new(),
            note: None,
        }
    }

    pub fn attribute(mut self, key: &str, value: impl Into<String>) -> Self {
        let value = value.into();
        if !value.is_empty() {
            self.attributes.insert(key.to_owned(), value);
        }
        self
    }

    pub fn version(mut self, version: Option<impl Into<String>>) -> Self {
        self.version = version.map(Into::into).filter(|v: &String| !v.is_empty());
        self
    }

    pub fn confidence(mut self, confidence: Confidence) -> Self {
        self.confidence = confidence;
        self
    }

    pub fn at(mut self, path: &str, start_line: u32, end_line: u32) -> Self {
        self.evidence.push(Evidence {
            path: path.to_owned(),
            start_line,
            end_line: end_line.max(start_line),
        });
        self
    }

    /// Items with the same key describe the same fact and are merged.
    pub fn key(&self) -> (Kind, &str, Role, Option<&Target>) {
        (self.kind, &self.identity, self.role, self.target.as_ref())
    }

    pub fn host(&self) -> Option<&str> {
        self.attributes.get("host").map(String::as_str)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectRef {
    pub id: String,
    pub name: String,
}

/// What one project version provides and consumes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeshDocument {
    pub format: String,
    pub project: ProjectRef,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    pub generated_at: String,
    pub digest: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub interfaces: Vec<Item>,
    #[serde(default)]
    pub dependencies: Vec<Item>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeStatus {
    Resolved,
    Ambiguous,
    External,
    Drift,
    Unresolved,
}

impl EdgeStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            EdgeStatus::Resolved => "resolved",
            EdgeStatus::Ambiguous => "ambiguous",
            EdgeStatus::External => "external",
            EdgeStatus::Drift => "drift",
            EdgeStatus::Unresolved => "unresolved",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Endpoint {
    pub system: String,
    pub version: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edge {
    pub id: String,
    pub kind: Kind,
    pub identity: String,
    pub from: Endpoint,
    pub to: Option<Endpoint>,
    pub status: EdgeStatus,
    pub origins: Vec<Origin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<Endpoint>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<Evidence>,
}

/// What a graph node stands for.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum NodeType {
    /// A Graphit project.
    #[default]
    Project,
    /// A resource systems connect to (`resource:<engine>://<host>`, or
    /// `resource:<identity>@<system>` when the host is local or a placeholder).
    Resource,
    /// A host outside the mesh that systems call (`external:<host>`).
    External,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemNode {
    pub id: String,
    #[serde(default)]
    pub node: NodeType,
    pub name: Option<String>,
    pub anonymous: bool,
    pub version: Option<String>,
    #[serde(default)]
    pub versions: Vec<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub labels: BTreeMap<String, Vec<String>>,
    pub interfaces: usize,
    pub dependencies: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Local,
    Broker,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeshGraph {
    pub format: String,
    pub scope: Scope,
    pub systems: Vec<SystemNode>,
    pub edges: Vec<Edge>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemDetail {
    pub format: String,
    pub scope: Scope,
    pub system: SystemNode,
    pub document: MeshDocument,
    pub inbound: Vec<Edge>,
    pub outbound: Vec<Edge>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImpactEntry {
    pub system: SystemNode,
    pub depth: usize,
    /// Edge ids from the changed interface to this system.
    pub path: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Impact {
    pub format: String,
    pub scope: Scope,
    pub origin: Endpoint,
    pub kind: Kind,
    pub identity: String,
    pub systems: Vec<ImpactEntry>,
    /// Every edge on a path, with the consumer's evidence: where each consumer uses it.
    #[serde(default)]
    pub edges: Vec<Edge>,
}

/// How an outage reaches a system.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// Reached only through synchronous dependencies (HTTP, gRPC, GraphQL, resources, tables):
    /// its calls fail.
    Down,
    /// Reached through a topic somewhere on every path: messages stop or queue up.
    Degraded,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutageEntry {
    pub system: SystemNode,
    pub effect: Effect,
    pub depth: usize,
    /// Edge ids from the failed system to this one, nearest first.
    pub path: Vec<String>,
}

/// Systems affected, directly or through others, when one system becomes unavailable.
/// Packages are linked at build time, so they never carry an outage.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Outage {
    pub format: String,
    pub scope: Scope,
    pub origin: SystemNode,
    pub systems: Vec<OutageEntry>,
    /// Every edge on a path.
    pub edges: Vec<Edge>,
}
