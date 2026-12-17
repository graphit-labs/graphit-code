//! Wire shapes of the mesh (`graphit.mesh/v2` and friends), mirrored by the Broker.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const DOCUMENT_FORMAT: &str = "graphit.mesh/v2";
pub const GRAPH_FORMAT: &str = "graphit.mesh.graph/v2";
pub const SYSTEM_FORMAT: &str = "graphit.mesh.system/v2";
pub const IMPACT_FORMAT: &str = "graphit.mesh.impact/v2";
pub const OUTAGE_FORMAT: &str = "graphit.mesh.outage/v2";
pub const LOOKUP_FORMAT: &str = "graphit.mesh.lookup/v1";
pub const FILE_FORMAT: &str = "graphit.mesh.file/v1";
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

/// Who recorded an entry of the mesh file.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    /// An agent, while writing, editing or reading the code.
    #[default]
    Agent,
    /// A person, through the UI or the CLI.
    Person,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
}

/// The system a dependency points at: a Graphit project (by id, with its name as written when
/// the entry was recorded) or an outside system registered in `externals`.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The project's name when the entry was recorded; for reading, never for matching.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// An outside system's id (`stripe` for the node `external:stripe`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external: Option<String>,
    /// A provider version (branch) to bind to instead of its default one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

impl Target {
    /// The graph node the target names: a project id or `external:<id>`.
    pub fn node(&self) -> Option<String> {
        match (&self.project, &self.external) {
            (Some(project), None) => Some(project.clone()),
            (None, Some(external)) => Some(format!("{EXTERNAL_PREFIX}{external}")),
            _ => None,
        }
    }
}

/// Graph node ids of resources and of systems outside Graphit start with these.
pub const RESOURCE_PREFIX: &str = "resource:";
pub const EXTERNAL_PREFIX: &str = "external:";

/// A system outside Graphit that systems use: a SaaS API, a partner or a legacy system.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct External {
    /// Lower-case slug: the node is `external:<id>`.
    pub id: String,
    pub name: String,
    /// Host names and other names it goes by (`api.stripe.com`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub kind: Kind,
    pub identity: String,
    pub role: Role,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Target>,
    #[serde(default)]
    pub origin: Origin,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<Evidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectRef {
    pub id: String,
    pub name: String,
}

/// What one project version provides and consumes, as its mesh file records it.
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub externals: Vec<External>,
    #[serde(default)]
    pub interfaces: Vec<Item>,
    #[serde(default)]
    pub dependencies: Vec<Item>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeStatus {
    /// The target provides what the dependency uses.
    Resolved,
    /// The target's mesh does not list what the dependency uses: one side is out of date.
    Drift,
    /// The target is a system outside Graphit.
    External,
    /// The target's mesh is not in this view (not installed here, or no mesh file yet), or the
    /// entry names no target.
    Unresolved,
}

impl EdgeStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            EdgeStatus::Resolved => "resolved",
            EdgeStatus::Drift => "drift",
            EdgeStatus::External => "external",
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<Evidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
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
    /// A system outside Graphit (`external:<id>`).
    External,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemNode {
    pub id: String,
    #[serde(default)]
    pub node: NodeType,
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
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
    /// For a project: whether its mesh is in this view. A project only others point at is drawn
    /// from their entries, without interfaces or versions.
    #[serde(default = "mapped")]
    pub mapped: bool,
}

fn mapped() -> bool {
    true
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
    /// The moment in the past this answers for; absent: the latest mesh.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of: Option<String>,
    pub systems: Vec<SystemNode>,
    pub edges: Vec<Edge>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemDetail {
    pub format: String,
    pub scope: Scope,
    /// The moment in the past this answers for; absent: the latest mesh.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of: Option<String>,
    pub system: SystemNode,
    /// The revision `document` is; absent when none is recorded yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<crate::history::RevisionRef>,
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
    /// The moment in the past this answers for; absent: the latest mesh.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of: Option<String>,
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
    /// The moment in the past this answers for; absent: the latest mesh.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of: Option<String>,
    pub origin: SystemNode,
    pub systems: Vec<OutageEntry>,
    /// Every edge on a path.
    pub edges: Vec<Edge>,
}

/// How a registered system matched a lookup.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Match {
    /// Its id, name or an alias is the query.
    Exact,
    /// Its id, name or an alias looks like the query: maybe the same system.
    Similar,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Known {
    /// A project id, `external:<id>` or `resource:<identity>`.
    pub id: String,
    pub node: NodeType,
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    /// Whether its mesh is in this view (a project with a document here).
    pub mapped: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LookupEntry {
    #[serde(flatten)]
    pub system: Known,
    #[serde(rename = "match")]
    pub matched: Match,
}

/// Registered systems a name, alias, host or id may refer to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lookup {
    pub format: String,
    pub query: String,
    pub systems: Vec<LookupEntry>,
}
