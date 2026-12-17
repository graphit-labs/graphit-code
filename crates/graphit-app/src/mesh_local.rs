//! The local service mesh: each local project's `.graphit/mesh.yaml`, kept current by agents and
//! people, resolved against the other local projects (a partial view; the Broker holds the whole
//! mesh). Writes are strict: a relation points at a registered system, and a system is never
//! recorded under a second name.

use graphit_mesh::history::{
    self, Comparison, HISTORY_PAGE, History, MAX_HISTORY_PAGE, MAX_SEARCH_LIMIT, RevisionRef,
    RevisionSummary, SEARCH_LIMIT, Timeline,
};
use graphit_mesh::registry::describe;
use graphit_mesh::{
    Corpus, EXTERNAL_PREFIX, EdgeStatus, Entry, External, FileEvidence, Kind, Known, MeshDocument,
    MeshFile, NodeType, Origin, ProjectRef, RESOURCE_PREFIX, Refresh, Registry, Revision, Role,
    Scope, Side, Store, Target, Versions,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// One local project checkout as the mesh sees it.
pub(crate) struct LocalSystem {
    pub project: ProjectRef,
    pub version: String,
    pub commit: Option<String>,
    /// `<project runtime>/mesh`.
    pub store: PathBuf,
    /// `<checkout>/<brand directory>/mesh.yaml`.
    pub file: PathBuf,
}

impl LocalSystem {
    pub(crate) fn store(&self) -> Store {
        Store::new(&self.store)
    }

    /// Reads the checkout's mesh file into the version's document.
    pub(crate) fn refresh(&self) -> std::io::Result<Refresh> {
        self.store().refresh(
            &self.file,
            self.project.clone(),
            &self.version,
            self.commit.clone(),
        )
    }
}

/// A failed mesh call: a stable code and, when the caller has a choice to make, the message
/// that explains it (the candidates a name may mean, what to do next).
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct MeshError {
    pub code: &'static str,
    pub message: Option<String>,
}

impl From<&'static str> for MeshError {
    fn from(code: &'static str) -> Self {
        Self {
            code,
            message: None,
        }
    }
}

fn explain(code: &'static str, message: String) -> MeshError {
    MeshError {
        code,
        message: Some(message),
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
    /// What is affected if a system, resource or outside system becomes unavailable.
    Outage,
    /// Registered systems a name, alias, host or id may refer to.
    Lookup,
    /// The selected project's own mesh file.
    File,
    /// The revisions of one system version, newest first, with what each changed.
    History,
    /// What changed in a system version between two revisions.
    Compare,
    /// Entries of every revision that match a query, current or not.
    Search,
}

/// Default and largest depth an outage is followed to.
pub(crate) const OUTAGE_DEPTH: usize = 6;
pub(crate) const MAX_OUTAGE_DEPTH: usize = 12;

/// The node an outage starts from: a project (id, name or alias) or a resource or outside
/// system id.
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
                || s.aliases.contains(&lower)
        })
        .map(|s| s.id.clone())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReadInput {
    pub operation: ReadOperation,
    /// A project id, name or alias, or a resource or outside system id; omitted: the selected
    /// project.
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
    /// Lookup: a name, alias, host or id; empty lists every registered system.
    #[serde(default)]
    pub query: Option<String>,
    /// Lookup: only projects, resources or outside systems.
    #[serde(default)]
    pub node: Option<NodeType>,
    /// Read the mesh as it was then: an RFC 3339 time, or a date for the end of that day (UTC).
    #[serde(default)]
    pub at: Option<String>,
    /// One system's revision: the mesh as of when it was recorded. Compare: the older one.
    #[serde(default)]
    pub revision: Option<u64>,
    /// Compare: the newer revision; omitted: the latest.
    #[serde(default)]
    pub to_revision: Option<u64>,
    /// History: only revisions older than this one.
    #[serde(default)]
    pub before: Option<u64>,
    /// History and search: the most to return.
    #[serde(default)]
    pub limit: Option<usize>,
}

impl ReadInput {
    /// The moment `at` names, refused together with `revision` and where neither applies.
    pub(crate) fn moment(&self) -> Result<Option<String>, MeshError> {
        use ReadOperation as Op;
        let op = self.operation;
        if op == Op::File && (self.at.is_some() || self.revision.is_some()) {
            return Err(explain(
                "mesh_file_is_current",
                "The mesh file is the checkout's current one: read an older state with the system operation and `revision` or `at`.".into(),
            ));
        }
        if self.revision.is_some()
            && !matches!(
                op,
                Op::System | Op::Consumers | Op::Providers | Op::Impact | Op::Compare
            )
        {
            return Err(explain(
                "revision_needs_system",
                "A revision belongs to one system version: pass its `recorded_at` as `at` instead."
                    .into(),
            ));
        }
        if self.at.is_some() && (self.revision.is_some() || matches!(op, Op::History | Op::Search))
        {
            return Err(explain(
                "at_not_allowed",
                "Pass `at` or `revision`, not both; history and search always cover every revision."
                    .into(),
            ));
        }
        self.at
            .as_deref()
            .map(|at| {
                history::parse_moment(at).ok_or_else(|| {
                    explain(
                        "invalid_time",
                        "`at` is an RFC 3339 time (2026-12-17T10:00:00Z) or a date (2026-12-17)."
                            .into(),
                    )
                })
            })
            .transpose()
    }
}

/// The query of the UI's `GET /api/mesh...` routes, the same for the local mesh and the Broker's:
/// `project` names the system (an id or name).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HttpQuery {
    pub project: Option<String>,
    pub version: Option<String>,
    kind: Option<String>,
    identity: Option<String>,
    depth: Option<usize>,
    query: Option<String>,
    node: Option<String>,
    at: Option<String>,
    revision: Option<u64>,
    to_revision: Option<u64>,
    before: Option<u64>,
    limit: Option<usize>,
}

impl HttpQuery {
    /// The read input of `path`, `None` for a route that is not a mesh read. The graph filters
    /// kinds in the page, so its `version` chooses default or every version.
    pub(crate) fn input(&self, path: &str) -> Option<Value> {
        let operation = match path.strip_prefix("/api/mesh")? {
            "" => {
                return Some(
                    json!({"operation": "graph", "versions": self.version, "at": self.at}),
                );
            }
            "/lookup" => {
                return Some(json!({
                    "operation": "lookup", "query": self.query, "node": self.node, "at": self.at,
                }));
            }
            "/file" => return Some(json!({"operation": "file", "at": self.at})),
            "/system" => "system",
            "/impact" => "impact",
            "/outage" => "outage",
            "/history" => "history",
            "/compare" => "compare",
            "/search" => "search",
            _ => return None,
        };
        Some(json!({
            "operation": operation, "system": self.project, "version": self.version,
            "kind": self.kind, "identity": self.identity, "depth": self.depth,
            "query": self.query, "at": self.at, "revision": self.revision,
            "to_revision": self.to_revision, "before": self.before, "limit": self.limit,
        }))
    }
}

/// The local meshes a read covers: the selected project's and every other one the caller may
/// read, each with its revisions.
pub(crate) struct Sources<'a> {
    pub current: &'a LocalSystem,
    /// What the selected checkout's mesh file says now.
    pub checkout: MeshDocument,
    pub systems: Vec<(ProjectRef, Store)>,
    /// Every project installed here, by id and name: registered whether mapped or not.
    pub installed: Vec<(String, String)>,
}

const UNAVAILABLE: &str = "mesh_unavailable";

impl Sources<'_> {
    /// Every system version's document, as of `at` or now.
    pub(crate) fn documents(&self, at: Option<&str>) -> Vec<MeshDocument> {
        let mut documents = Vec::new();
        for (project, store) in &self.systems {
            match store.documents(at) {
                Ok(stored) => documents.extend(stored.into_iter().map(|document| MeshDocument {
                    project: project.clone(),
                    ..document
                })),
                // One unreadable store does not hide the others.
                Err(error) => {
                    tracing::warn!(project = project.id, %error, "a system's mesh history could not be read");
                }
            }
        }
        if at.is_none() {
            // Another checkout of the same version may have recorded its own state since.
            match documents.iter_mut().find(|d| {
                d.project.id == self.checkout.project.id && d.version == self.checkout.version
            }) {
                Some(stored) if stored.digest != self.checkout.digest => {
                    stored.clone_from(&self.checkout);
                }
                Some(_) => {}
                None => documents.push(self.checkout.clone()),
            }
        }
        documents
    }

    pub(crate) fn registry(&self, documents: &[MeshDocument]) -> Registry {
        Registry::new(
            self.installed
                .iter()
                .map(|(id, name)| (id.as_str(), name.as_str())),
            documents,
        )
    }

    /// The system a reference names, its store and the version meant: the one asked for, the
    /// checkout's for the selected project, else the system's default one.
    fn locate(
        &self,
        reference: Option<&str>,
        version: Option<&str>,
    ) -> Result<(&ProjectRef, &Store, String), MeshError> {
        let documents = self.documents(None);
        let corpus = Corpus::new(&documents);
        let id = match reference {
            None => self.current.project.id.as_str(),
            Some(reference) => corpus.find(reference).unwrap_or(reference),
        };
        let (project, store) = self
            .systems
            .iter()
            .find(|(project, _)| project.id == id || project.name.eq_ignore_ascii_case(id))
            .ok_or("mesh_system_not_found")?;
        let version = version
            .or_else(|| (reference.is_none()).then_some(self.current.version.as_str()))
            .or_else(|| {
                corpus
                    .default_document(&project.id)
                    .map(|d| d.version.as_str())
            })
            .ok_or("mesh_system_not_found")?
            .to_owned();
        Ok((project, store, version))
    }

    fn history(&self, input: &ReadInput) -> Result<History, MeshError> {
        let (project, store, version) =
            self.locate(input.system.as_deref(), input.version.as_deref())?;
        let recorded = store.history().map_err(|_| UNAVAILABLE)?;
        let revisions = recorded
            .iter()
            .find(|(name, _)| *name == version)
            .map(|(_, revisions)| revisions.as_slice())
            .ok_or("mesh_system_not_found")?;
        let limit = input
            .limit
            .unwrap_or(HISTORY_PAGE)
            .clamp(1, MAX_HISTORY_PAGE);
        let latest = revisions.last().map(|r| r.at.revision);
        let mut older = revisions
            .iter()
            .rev()
            .filter(|r| input.before.is_none_or(|before| r.at.revision < before));
        let page: Vec<RevisionSummary> = older
            .by_ref()
            .take(limit)
            .map(|r| RevisionSummary {
                latest: Some(r.at.revision) == latest,
                ..RevisionSummary::new(r.at.clone(), r.document.commit.clone(), &r.changes)
            })
            .collect();
        Ok(History {
            format: history::HISTORY_FORMAT.to_owned(),
            scope: Scope::Local,
            system: project.clone(),
            version,
            versions: recorded.iter().map(|(name, _)| name.clone()).collect(),
            next: older.next().and(page.last().map(|r| r.revision)),
            revisions: page,
        })
    }

    fn compare(&self, input: &ReadInput, at: Option<&str>) -> Result<Comparison, MeshError> {
        let (project, store, version) =
            self.locate(input.system.as_deref(), input.version.as_deref())?;
        let revisions = store.revisions(&version).map_err(|_| UNAVAILABLE)?;
        let find = |number: u64| -> Result<&Revision, MeshError> {
            Ok(revisions
                .iter()
                .find(|r| r.at.revision == number)
                .ok_or("mesh_revision_not_found")?)
        };
        let to = match input.to_revision {
            Some(number) => find(number)?,
            None => revisions.last().ok_or("mesh_system_not_found")?,
        };
        let from = match (input.revision, at) {
            (Some(number), _) => find(number)?,
            (None, Some(at)) => revisions
                .iter()
                .rev()
                .find(|r| r.at.recorded_at.as_str() <= at)
                .ok_or("mesh_revision_not_found")?,
            (None, None) => find(to.at.revision.saturating_sub(1))?,
        };
        Ok(Comparison {
            format: history::COMPARE_FORMAT.to_owned(),
            scope: Scope::Local,
            system: project.clone(),
            version,
            from: from.at.clone(),
            to: to.at.clone(),
            changes: history::compare(Some(&from.document), Some(&to.document)),
        })
    }

    fn search(&self, input: &ReadInput) -> Result<history::SearchResult, MeshError> {
        let only = match &input.system {
            Some(system) => Some(self.locate(Some(system), None)?.0.id.clone()),
            None => None,
        };
        let mut timelines = Vec::new();
        for (project, store) in &self.systems {
            if only.as_ref().is_some_and(|id| *id != project.id) {
                continue;
            }
            for (version, revisions) in store.history().map_err(|_| UNAVAILABLE)? {
                if input.version.as_ref().is_some_and(|v| *v != version) {
                    continue;
                }
                timelines.push(Timeline {
                    system: project.clone(),
                    version,
                    revisions: revisions.into_iter().map(|r| (r.at, r.changes)).collect(),
                });
            }
        }
        Ok(history::search(
            Scope::Local,
            &timelines,
            input.query.as_deref().unwrap_or(""),
            input.kind,
            input
                .limit
                .unwrap_or(SEARCH_LIMIT)
                .clamp(1, MAX_SEARCH_LIMIT),
        ))
    }

    /// The revision a system version had as of `at`, or has now.
    fn revision(&self, document: &MeshDocument, at: Option<&str>) -> Option<RevisionRef> {
        let (_, store) = self
            .systems
            .iter()
            .find(|(project, _)| project.id == document.project.id)?;
        let revision = store.revision(&document.version, at).ok().flatten()?;
        (revision.document.digest == document.digest).then_some(revision.at)
    }
}

/// Answers a read over the local meshes, as they are or as they were.
pub(crate) fn read(input: ReadInput, sources: &Sources<'_>) -> Result<Value, MeshError> {
    let mut at = input.moment()?;
    let answer = |value: serde_json::Result<Value>| value.map_err(|_| "invalid_response".into());
    match input.operation {
        ReadOperation::History => return answer(serde_json::to_value(sources.history(&input)?)),
        ReadOperation::Compare => {
            return answer(serde_json::to_value(
                sources.compare(&input, at.as_deref())?,
            ));
        }
        ReadOperation::Search => return answer(serde_json::to_value(sources.search(&input)?)),
        _ => {}
    }
    let current = sources.current;
    let mut pinned = None;
    if let Some(number) = input.revision {
        let (project, store, version) =
            sources.locate(input.system.as_deref(), input.version.as_deref())?;
        let revision = store
            .revisions(&version)
            .map_err(|_| UNAVAILABLE)?
            .into_iter()
            .find(|r| r.at.revision == number)
            .ok_or("mesh_revision_not_found")?;
        at = Some(revision.at.recorded_at);
        pinned = Some((project.id.clone(), version));
    }
    let documents = sources.documents(at.as_deref());
    let corpus = Corpus::new(&documents);
    let system = match &pinned {
        Some((id, _)) => id.as_str(),
        None => input.system.as_deref().unwrap_or(&current.project.id),
    };
    let version = match (&pinned, &input.version, input.system.is_none()) {
        (Some((_, version)), ..) => Some(version.as_str()),
        (None, Some(version), _) => Some(version.as_str()),
        // The checked-out branch may not have existed then: the default version answers.
        (None, None, true) => Some(current.version.as_str())
            .filter(|v| at.is_none() || corpus.document(system, v).is_some()),
        (None, None, false) => None,
    };
    let filter = |edge: &graphit_mesh::Edge| {
        input.kind.is_none_or(|kind| edge.kind == kind)
            && input.identity.as_deref().is_none_or(|identity| {
                let kind = input.kind.unwrap_or(edge.kind);
                let identity = graphit_mesh::identity::normalise(kind, identity);
                graphit_mesh::identity::matches(kind, &edge.identity, &identity)
                    || graphit_mesh::identity::matches(kind, &identity, &edge.identity)
            })
    };
    let value = match input.operation {
        ReadOperation::Graph => {
            let versions = match input.versions.as_deref() {
                None | Some("default") => Versions::Default,
                Some("all") => Versions::All,
                Some(_) => return Err("invalid_versions".into()),
            };
            let mut graph = corpus.graph(Scope::Local, versions);
            graph.as_of = at;
            serde_json::to_value(graph)
        }
        ReadOperation::System => {
            let mut detail = corpus
                .system(Scope::Local, system, version)
                .ok_or("mesh_system_not_found")?;
            detail.revision = sources.revision(&detail.document, at.as_deref());
            detail.as_of = at;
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
                json!({"format": graphit_mesh::GRAPH_FORMAT, "scope": Scope::Local, "as_of": at, "system": detail.system, "edges": edges}),
            )
        }
        ReadOperation::Impact => {
            let kind = input.kind.ok_or("kind_required")?;
            let mut impact = corpus
                .impact(
                    Scope::Local,
                    system,
                    version,
                    kind,
                    input.identity.as_deref().unwrap_or(""),
                    input.depth.unwrap_or(3).clamp(1, 8),
                )
                .ok_or("mesh_system_not_found")?;
            impact.as_of = at;
            serde_json::to_value(impact)
        }
        ReadOperation::Outage => {
            let mut graph = corpus.graph(Scope::Local, Versions::Default);
            graph.as_of = at;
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
        ReadOperation::Lookup => serde_json::to_value(
            sources
                .registry(&documents)
                .lookup(input.query.as_deref().unwrap_or(""), input.node),
        ),
        ReadOperation::File => {
            if input
                .version
                .as_deref()
                .is_some_and(|v| !v.is_empty() && v != current.version)
            {
                return Err(MeshError {
                    code: "mesh_version_not_checked_out",
                    message: Some(format!(
                        "Only the checked-out version `{}` has its mesh file here.",
                        current.version
                    )),
                });
            }
            let mesh = MeshFile::load(&current.file).map_err(|_| "invalid_mesh_file")?;
            Ok(json!({
                "format": graphit_mesh::FILE_FORMAT,
                "system": current.project,
                "version": current.version,
                "mesh": mesh,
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
                .filter(|e| matches!(e.status, EdgeStatus::Drift | EdgeStatus::Unresolved))
                .filter(|e| {
                    named.is_none_or(|s| {
                        e.from.system == s || e.to.as_ref().is_some_and(|t| t.system == s)
                    })
                })
                .filter(|e| filter(e))
                .collect();
            Ok(
                json!({"format": graphit_mesh::GRAPH_FORMAT, "scope": Scope::Local, "as_of": at, "systems": graph.systems, "edges": edges}),
            )
        }
        ReadOperation::History | ReadOperation::Compare | ReadOperation::Search => {
            unreachable!("answered above")
        }
    };
    answer(value)
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WriteSide {
    Provides,
    Consumes,
    /// A name or host other systems use for this one.
    Alias,
    /// A system outside Graphit that this one uses.
    External,
    /// What this system is for, in one sentence.
    Description,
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
    /// The interface or dependency identity; the alias; the outside system's id; the
    /// description.
    pub identity: String,
    #[serde(default)]
    pub role: Option<Role>,
    #[serde(default)]
    pub version: Option<String>,
    /// The system a dependency points at: a project id, name or alias, or `external:<id>`.
    #[serde(default)]
    pub target: Option<String>,
    /// The name of a project outside this machine named by its id.
    #[serde(default)]
    pub target_name: Option<String>,
    #[serde(default)]
    pub target_version: Option<String>,
    /// An outside system's display name.
    #[serde(default)]
    pub name: Option<String>,
    /// An outside system's other names and hosts.
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub evidence: Vec<EvidenceInput>,
    #[serde(default)]
    pub note: Option<String>,
    /// Systems a lookup offered as similar that were checked and are not this one.
    #[serde(default)]
    pub confirm_distinct: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeleteInput {
    pub side: WriteSide,
    #[serde(default)]
    pub kind: Option<Kind>,
    #[serde(default)]
    pub identity: String,
    /// Only the entry pointing at this system (id, name or `external:<id>`).
    #[serde(default)]
    pub target: Option<String>,
}

fn side(side: WriteSide) -> Option<Side> {
    match side {
        WriteSide::Provides => Some(Side::Provides),
        WriteSide::Consumes => Some(Side::Consumes),
        _ => None,
    }
}

/// Candidates not yet confirmed as different systems.
fn unconfirmed<'r>(candidates: Vec<&'r Known>, confirmed: &[String]) -> Vec<&'r Known> {
    candidates
        .into_iter()
        .filter(|k| !confirmed.iter().any(|c| c == &k.id))
        .collect()
}

const CONFIRM: &str = "If you checked and it is a different system, repeat the call with its id in `confirm_distinct`.";

/// The system a dependency points at, strictly: exactly one registered system, never a guess.
fn resolve_target(
    input: &SaveInput,
    registry: &Registry,
    own: &str,
) -> Result<(Target, Option<External>), MeshError> {
    let reference = input
        .target
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| {
            explain(
                "target_required",
                "A dependency names the system it uses: pass `target` (a project id, name or alias, or `external:<id>`). Find it with the lookup operation; register a system outside Graphit with side `external` first.".into(),
            )
        })?;
    let version = input
        .target_version
        .clone()
        .filter(|v| !v.trim().is_empty());
    let project = |known: &Known| Target {
        project: Some(known.id.clone()),
        name: known.name.clone(),
        external: None,
        version: version.clone(),
    };
    let external = |known: &Known| -> (Target, Option<External>) {
        let id = known.id.trim_start_matches(EXTERNAL_PREFIX).to_owned();
        (
            Target {
                external: Some(id.clone()),
                version: None,
                ..Target::default()
            },
            Some(External {
                id,
                name: known.name.clone().unwrap_or_default(),
                aliases: known.aliases.clone(),
                note: None,
            }),
        )
    };
    let chosen = if let Some(known) = registry.get(reference) {
        known
    } else if reference
        .parse::<graphit_core::project_identity::ProjectId>()
        .is_ok()
    {
        // A project not on this machine, by the id Hub search or the Broker gave.
        let name = input
            .target_name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .ok_or_else(|| {
                explain(
                    "target_name_required",
                    format!("Project {reference} is not installed here: pass its name in `target_name` as the Hub or the Broker shows it."),
                )
            })?;
        let clashes = unconfirmed(
            registry
                .exact(name)
                .into_iter()
                .chain(registry.similar(name))
                .filter(|k| k.id != reference && k.node != NodeType::Resource)
                .collect(),
            &input.confirm_distinct,
        );
        if !clashes.is_empty() {
            return Err(explain(
                "target_conflicts",
                format!(
                    "`{name}` may already be registered as {}. Point at that system instead, or {}",
                    describe(&clashes),
                    CONFIRM.to_ascii_lowercase()
                ),
            ));
        }
        return Ok((
            Target {
                project: Some(reference.to_owned()),
                name: Some(name.to_owned()),
                external: None,
                version,
            },
            None,
        ));
    } else {
        let exact: Vec<&Known> = registry
            .exact(reference)
            .into_iter()
            .filter(|k| k.node != NodeType::Resource)
            .collect();
        match exact.as_slice() {
            [one] => *one,
            [] => {
                let similar: Vec<&Known> = registry
                    .similar(reference)
                    .into_iter()
                    .filter(|k| k.node != NodeType::Resource)
                    .collect();
                let hint = if similar.is_empty() {
                    String::new()
                } else {
                    format!(" Similar: {}.", describe(&similar))
                };
                return Err(explain(
                    "target_unknown",
                    format!(
                        "No registered system is named `{reference}`.{hint} Use one of their ids; for a Graphit project not installed here pass its project id (from Hub search) with `target_name`; register a system outside Graphit with side `external` first."
                    ),
                ));
            }
            many => {
                return Err(explain(
                    "target_ambiguous",
                    format!(
                        "`{reference}` names {} systems: {}. Pass the id of the one meant.",
                        many.len(),
                        describe(many)
                    ),
                ));
            }
        }
    };
    if chosen.id == own {
        return Err("target_is_self".into());
    }
    match chosen.node {
        NodeType::Project => Ok((project(chosen), None)),
        NodeType::External => Ok(external(chosen)),
        NodeType::Resource => Err(explain(
            "target_is_resource",
            "A resource is its own dependency: save it with kind `resource` and its identity, without a target.".into(),
        )),
    }
}

/// A resource identity as stored, refused when it names no engine and host, or when another
/// registered resource looks like the same server.
fn check_resource(input: &SaveInput, registry: &Registry, own: &str) -> Result<String, MeshError> {
    let identity = graphit_mesh::identity::normalise(Kind::Resource, &input.identity);
    graphit_mesh::identity::resource_parts(&identity).ok_or_else(|| {
        explain(
            "invalid_resource_identity",
            "A resource is `engine://host[/name]` (postgres://orders-db/orders) or a connection URL.".into(),
        )
    })?;
    let node = graphit_mesh::resource_node(own, &identity).unwrap_or_default();
    let clashes = unconfirmed(
        registry
            .exact(&identity)
            .into_iter()
            .chain(registry.similar(&identity))
            .filter(|k| k.node == NodeType::Resource && k.id != node)
            .collect(),
        &input.confirm_distinct,
    );
    if !clashes.is_empty() {
        return Err(explain(
            "resource_conflicts",
            format!(
                "`{identity}` may be a server already registered as {}. Use its identity, or {}",
                describe(&clashes),
                CONFIRM.to_ascii_lowercase()
            ),
        ));
    }
    Ok(identity)
}

/// The slug an outside system's id is written as.
fn slug(text: &str) -> String {
    let mut slug = String::new();
    for c in text.trim().trim_start_matches(EXTERNAL_PREFIX).chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    slug.trim_end_matches('-').to_owned()
}

/// Records an interface, a dependency, an alias, an outside system or the description in the
/// checkout's mesh file. `own` is the selected project's id.
pub(crate) fn save(
    file: &Path,
    own: &str,
    input: SaveInput,
    origin: Origin,
    registry: &Registry,
) -> Result<Value, MeshError> {
    let identity = input.identity.trim().to_owned();
    if identity.len() > 512 || (identity.is_empty() && input.side != WriteSide::Description) {
        return Err("invalid_identity".into());
    }
    let mut mesh = MeshFile::load(file).map_err(|_| "invalid_mesh_file")?;
    let mut result = json!({"saved": true});
    match input.side {
        WriteSide::Description => {
            mesh.description = Some(identity).filter(|d| !d.is_empty());
        }
        WriteSide::Alias => {
            let alias = identity.to_ascii_lowercase();
            let taken: Vec<&Known> = registry
                .exact(&alias)
                .into_iter()
                .filter(|k| k.id != own)
                .collect();
            if !taken.is_empty() {
                return Err(explain(
                    "alias_taken",
                    format!("`{alias}` already names {}.", describe(&taken)),
                ));
            }
            let clashes = unconfirmed(
                registry
                    .similar(&alias)
                    .into_iter()
                    .filter(|k| k.id != own && k.node != NodeType::Resource)
                    .collect(),
                &input.confirm_distinct,
            );
            if !clashes.is_empty() {
                return Err(explain(
                    "alias_conflicts",
                    format!("`{alias}` looks like {}. {CONFIRM}", describe(&clashes)),
                ));
            }
            if !mesh.aliases.contains(&alias) {
                mesh.aliases.push(alias);
                mesh.aliases.sort();
            }
        }
        WriteSide::External => {
            let id = slug(&identity);
            if id.is_empty() {
                return Err("invalid_identity".into());
            }
            let node = format!("{EXTERNAL_PREFIX}{id}");
            let known = registry.get(&node);
            let name = input
                .name
                .as_deref()
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .map(str::to_owned)
                .or_else(|| known.and_then(|k| k.name.clone()))
                .ok_or_else(|| {
                    explain(
                        "name_required",
                        "A new outside system needs a `name`.".into(),
                    )
                })?;
            let aliases: Vec<String> = input
                .aliases
                .iter()
                .map(|a| a.trim().to_ascii_lowercase())
                .filter(|a| !a.is_empty())
                .collect();
            let names: Vec<&str> = std::iter::once(id.as_str())
                .chain(std::iter::once(name.as_str()))
                .chain(aliases.iter().map(String::as_str))
                .collect();
            let others = |k: &&Known| k.id != node && k.node != NodeType::Resource;
            let taken: Vec<&Known> = names
                .iter()
                .flat_map(|n| registry.exact(n))
                .filter(others)
                .collect();
            if !taken.is_empty() {
                return Err(explain(
                    "external_taken",
                    format!(
                        "`{name}` is already registered as {}: point at that system instead of registering it again.",
                        describe(&dedup(taken))
                    ),
                ));
            }
            let clashes = unconfirmed(
                dedup(
                    names
                        .iter()
                        .flat_map(|n| registry.similar(n))
                        .filter(others)
                        .collect(),
                ),
                &input.confirm_distinct,
            );
            if !clashes.is_empty() {
                return Err(explain(
                    "external_conflicts",
                    format!(
                        "`{name}` may already be registered as {}. Point at that system instead, or {}",
                        describe(&clashes),
                        CONFIRM.to_ascii_lowercase()
                    ),
                ));
            }
            mesh.upsert_external(External {
                id: id.clone(),
                name,
                aliases,
                note: input.note.clone().filter(|n| !n.trim().is_empty()),
            });
            result["external"] = json!(node);
        }
        WriteSide::Provides | WriteSide::Consumes => {
            let kind = input.kind.ok_or("kind_required")?;
            let side = side(input.side).expect("relation side");
            if input.role.is_some_and(|role| !side.accepts(role)) {
                return Err("role_does_not_fit_side".into());
            }
            if origin == Origin::Agent && input.evidence.is_empty() {
                return Err(explain(
                    "evidence_required",
                    "Pass `evidence`: the file (and line) where the code provides or uses it."
                        .into(),
                ));
            }
            let (identity, target) = if kind == Kind::Resource {
                if input.target.is_some() {
                    return Err(explain(
                        "target_not_allowed",
                        "A resource is its own node: save it without a target.".into(),
                    ));
                }
                (check_resource(&input, registry, own)?, None)
            } else if side == Side::Provides {
                if input.target.is_some() {
                    return Err("target_not_allowed".into());
                }
                (graphit_mesh::identity::normalise(kind, &identity), None)
            } else {
                let (target, external) = resolve_target(&input, registry, own)?;
                if let Some(external) = external
                    && !mesh.externals.iter().any(|e| e.id == external.id)
                {
                    mesh.upsert_external(external);
                }
                (
                    graphit_mesh::identity::normalise(kind, &identity),
                    Some(target),
                )
            };
            if let Some(target) = &target {
                result["target"] = json!(target);
            }
            result["identity"] = json!(identity);
            mesh.upsert(
                side,
                Entry {
                    kind,
                    identity,
                    role: input.role,
                    version: input.version.filter(|v| !v.trim().is_empty()),
                    target,
                    origin,
                    evidence: input
                        .evidence
                        .into_iter()
                        .take(graphit_mesh::MAX_EVIDENCE)
                        .map(|e| FileEvidence {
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
    mesh.save(file).map_err(|_| "mesh_file_unwritable")?;
    Ok(result)
}

fn dedup(mut systems: Vec<&Known>) -> Vec<&Known> {
    systems.sort_by(|a, b| a.id.cmp(&b.id));
    systems.dedup_by(|a, b| a.id == b.id);
    systems
}

/// Removes an interface, a dependency, an alias, an outside system or the description from the
/// checkout's mesh file.
pub(crate) fn delete(
    file: &Path,
    input: DeleteInput,
    registry: &Registry,
) -> Result<Value, MeshError> {
    let mut mesh = MeshFile::load(file).map_err(|_| "invalid_mesh_file")?;
    let identity = input.identity.trim();
    let removed = match input.side {
        WriteSide::Description => mesh.description.take().is_some(),
        WriteSide::Alias => {
            let alias = identity.to_ascii_lowercase();
            let before = mesh.aliases.len();
            mesh.aliases.retain(|a| *a != alias);
            before != mesh.aliases.len()
        }
        WriteSide::External => {
            let id = slug(identity);
            if mesh.uses_external(&id) {
                return Err(explain(
                    "external_in_use",
                    format!(
                        "Dependencies still point at external:{id}: delete or retarget them first."
                    ),
                ));
            }
            let before = mesh.externals.len();
            mesh.externals.retain(|e| e.id != id);
            before != mesh.externals.len()
        }
        WriteSide::Provides | WriteSide::Consumes => {
            let kind = input.kind.ok_or("kind_required")?;
            let target = input.target.as_deref().map(str::trim).map(|t| {
                if t.starts_with(EXTERNAL_PREFIX) || t.starts_with(RESOURCE_PREFIX) {
                    return t.to_owned();
                }
                match registry.exact(t).as_slice() {
                    [one] => one.id.clone(),
                    _ => t.to_owned(),
                }
            });
            mesh.remove(
                side(input.side).expect("relation side"),
                kind,
                identity,
                target.as_deref(),
            ) > 0
        }
    };
    if !removed {
        return Err("mesh_entry_not_found".into());
    }
    mesh.save(file).map_err(|_| "mesh_file_unwritable")?;
    Ok(json!({"deleted": true}))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAYMENTS: &str = "01J0000000000000000000PAYS";

    fn system(dir: &Path, id: &str, name: &str) -> LocalSystem {
        LocalSystem {
            project: ProjectRef {
                id: id.into(),
                name: name.into(),
            },
            version: "main".into(),
            commit: None,
            store: dir.join("store").join(name),
            file: dir.join(name).join(".graphit/mesh.yaml"),
        }
    }

    fn from<T: serde::de::DeserializeOwned>(value: Value) -> T {
        serde_json::from_value(value).unwrap()
    }

    /// Every system's file read again, as a request does.
    fn sources<'a>(current: &'a LocalSystem, systems: &[&LocalSystem]) -> Sources<'a> {
        for system in systems {
            system.refresh().unwrap();
        }
        Sources {
            current,
            checkout: current.refresh().unwrap().document,
            systems: systems
                .iter()
                .map(|s| (s.project.clone(), s.store()))
                .collect(),
            installed: systems
                .iter()
                .map(|s| (s.project.id.clone(), s.project.name.clone()))
                .collect(),
        }
    }

    #[test]
    fn reads_answer_for_the_latest_mesh_or_for_any_moment_before_it() {
        let dir = tempfile::tempdir().unwrap();
        let orders = system(dir.path(), "01J0000000000000000000ORDS", "orders");
        let payments = system(dir.path(), PAYMENTS, "payments");
        let write = |system: &LocalSystem, text: &str| {
            std::fs::create_dir_all(system.file.parent().unwrap()).unwrap();
            std::fs::write(&system.file, text).unwrap();
            system.refresh().unwrap();
        };
        let calls = |identity: &str| {
            format!(
                "consumes:\n  - {{ kind: http, identity: {identity}, target: {{ project: {PAYMENTS}, name: payments }} }}\n"
            )
        };
        write(
            &payments,
            "provides:\n  - { kind: http, identity: POST /pay }\n",
        );
        write(&orders, &calls("POST /pay"));
        // payments renames its route, then orders follows.
        write(
            &payments,
            "provides:\n  - { kind: http, identity: POST /charges }\n",
        );
        write(&orders, &calls("POST /charges"));
        let ask = |value: Value| read(from(value), &sources(&orders, &[&orders, &payments]));
        let statuses = |value: Value| -> Vec<(String, String)> {
            ask(value).unwrap()["edges"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| {
                    let text = |v: &Value| v.as_str().unwrap().to_owned();
                    (text(&e["identity"]), text(&e["status"]))
                })
                .collect()
        };
        let edge = |identity: &str, status: &str| vec![(identity.to_owned(), status.to_owned())];

        let history = ask(json!({"operation": "history", "system": "payments"})).unwrap();
        assert_eq!(history["versions"], json!(["main"]));
        let revisions = history["revisions"].as_array().unwrap();
        assert_eq!(
            revisions
                .iter()
                .map(|r| (r["revision"].as_u64().unwrap(), r["latest"] == true))
                .collect::<Vec<_>>(),
            [(2, true), (1, false)]
        );
        assert_eq!(
            (&revisions[0]["added"], &revisions[0]["removed"]),
            (&json!(1), &json!(1))
        );
        let page = ask(json!({"operation": "history", "system": "payments", "limit": 1})).unwrap();
        assert_eq!(page["next"], 2);
        let rest = ask(json!({"operation": "history", "system": "payments", "before": 2})).unwrap();
        assert_eq!(rest["next"], Value::Null);
        assert_eq!(rest["revisions"][0]["revision"], 1);

        // Latest; between the two changes, when the call had drifted; and before either.
        assert_eq!(
            statuses(json!({"operation": "graph"})),
            edge("POST /charges", "resolved")
        );
        let renamed = revisions[0]["recorded_at"].as_str().unwrap();
        assert_eq!(
            statuses(json!({"operation": "graph", "at": renamed})),
            edge("POST /pay", "drift")
        );
        assert_eq!(
            statuses(json!({"operation": "graph", "at": "2020-01-01"})),
            []
        );
        assert_eq!(
            statuses(json!({"operation": "providers", "revision": 1})),
            edge("POST /pay", "resolved")
        );
        let impact = ask(
            json!({"operation": "impact", "system": "payments", "kind": "http",
            "identity": "POST /charges", "revision": 2}),
        )
        .unwrap();
        assert_eq!(impact["systems"], json!([]));
        assert_eq!(impact["as_of"], json!(renamed));
        let first = ask(json!({"operation": "system", "system": "payments", "revision": 1}));
        let first = first.unwrap();
        assert_eq!(first["revision"]["revision"], 1);
        assert_eq!(first["document"]["interfaces"][0]["identity"], "POST /pay");
        let now = ask(json!({"operation": "system", "system": "payments"})).unwrap();
        assert_eq!(now["revision"]["revision"], 2);
        assert!(now.get("as_of").is_none());

        let compared = ask(json!({"operation": "compare", "system": "payments"})).unwrap();
        assert_eq!(
            (&compared["from"]["revision"], &compared["to"]["revision"]),
            (&json!(1), &json!(2))
        );
        assert_eq!(compared["changes"].as_array().unwrap().len(), 2);
        let found = ask(json!({"operation": "search", "query": "post /pay"})).unwrap();
        assert_eq!(found["total"], 2);
        assert!(
            found["hits"]
                .as_array()
                .unwrap()
                .iter()
                .all(|h| h["current"] == false && h["removed"]["revision"] == 2)
        );

        let code = |value: Value| ask(value).unwrap_err().code;
        assert_eq!(
            code(json!({"operation": "system", "system": "payments", "revision": 9})),
            "mesh_revision_not_found"
        );
        assert_eq!(
            code(json!({"operation": "graph", "revision": 1})),
            "revision_needs_system"
        );
        assert_eq!(
            code(json!({"operation": "system", "revision": 1, "at": renamed})),
            "at_not_allowed"
        );
        assert_eq!(
            code(json!({"operation": "graph", "at": "soon"})),
            "invalid_time"
        );
        assert_eq!(
            code(json!({"operation": "file", "at": renamed})),
            "mesh_file_is_current"
        );
    }

    #[test]
    fn strict_writes_lookup_read_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        let orders = system(dir.path(), "01J0000000000000000000ORDS", "orders");
        let payments = system(dir.path(), PAYMENTS, "payments");
        let projects = [
            (orders.project.id.as_str(), "orders"),
            (PAYMENTS, "payments"),
        ];
        let state = || -> (Vec<MeshDocument>, Registry) {
            let documents: Vec<MeshDocument> = [&orders, &payments]
                .iter()
                .map(|s| s.refresh().unwrap().document)
                .collect();
            let registry = Registry::new(projects, &documents);
            (documents, registry)
        };
        let save_as = |system: &LocalSystem, value: Value, origin: Origin| {
            let (_, registry) = state();
            save(
                &system.file,
                &system.project.id,
                from(value),
                origin,
                &registry,
            )
        };
        let read_as = |system: &LocalSystem, value: Value| {
            read(from(value), &sources(system, &[&orders, &payments]))
        };

        // payments serves the route; orders calls it, naming payments by name.
        save_as(
            &payments,
            json!({"side": "provides", "kind": "http", "identity": "post /pay",
                "evidence": [{"path": "server.js", "line": 2}]}),
            Origin::Agent,
        )
        .unwrap();
        let missing_evidence = save_as(
            &orders,
            json!({"side": "consumes", "kind": "http", "identity": "POST /pay", "target": "payments"}),
            Origin::Agent,
        );
        assert_eq!(missing_evidence.unwrap_err().code, "evidence_required");
        let saved = save_as(
            &orders,
            json!({"side": "consumes", "kind": "http", "identity": "POST /pay", "target": "payments",
                "evidence": [{"path": "index.js", "line": 1}]}),
            Origin::Agent,
        )
        .unwrap();
        assert_eq!(saved["target"]["project"], PAYMENTS);
        let providers = read_as(&orders, json!({"operation": "providers"})).unwrap();
        assert_eq!(providers["edges"][0]["status"], "resolved");

        // An unknown or similar name is refused with the candidates, never guessed.
        let unknown = save_as(
            &orders,
            json!({"side": "consumes", "kind": "http", "identity": "GET /x", "target": "payment-svc",
                "evidence": [{"path": "index.js"}]}),
            Origin::Agent,
        )
        .unwrap_err();
        assert_eq!(unknown.code, "target_unknown");
        assert!(unknown.message.unwrap().contains(PAYMENTS));

        // An outside system is registered once; a second name for it is refused.
        save_as(
            &orders,
            json!({"side": "external", "identity": "Stripe", "name": "Stripe", "aliases": ["api.stripe.com"]}),
            Origin::Person,
        )
        .unwrap();
        let again = save_as(
            &payments,
            json!({"side": "external", "identity": "stripe-api", "name": "Stripe API"}),
            Origin::Agent,
        )
        .unwrap_err();
        assert_eq!(again.code, "external_conflicts");
        let distinct = save_as(
            &payments,
            json!({"side": "external", "identity": "stripe-api", "name": "Stripe API",
                "confirm_distinct": ["external:stripe"]}),
            Origin::Agent,
        );
        assert!(distinct.is_ok());
        // payments uses the Stripe orders registered, by host: the registration is copied.
        let charges = save_as(
            &payments,
            json!({"side": "consumes", "kind": "http", "identity": "POST /v1/charges",
                "target": "api.stripe.com", "evidence": [{"path": "pay.js", "line": 9}]}),
            Origin::Agent,
        )
        .unwrap();
        assert_eq!(charges["target"]["external"], "stripe");
        let file = read_as(&payments, json!({"operation": "file"})).unwrap();
        assert_eq!(file["mesh"]["externals"].as_array().unwrap().len(), 2);
        let deleted_in_use = delete(
            &payments.file,
            from(json!({"side": "external", "identity": "stripe"})),
            &state().1,
        );
        assert_eq!(deleted_in_use.unwrap_err().code, "external_in_use");

        // A project not on this machine is named by id and name.
        let needs_name = save_as(
            &orders,
            json!({"side": "consumes", "kind": "topic", "identity": "kafka:stock.changed",
                "target": "01J0000000000000000000NVTY", "evidence": [{"path": "a.js"}]}),
            Origin::Agent,
        )
        .unwrap_err();
        assert_eq!(needs_name.code, "target_name_required");
        save_as(
            &orders,
            json!({"side": "consumes", "kind": "topic", "identity": "kafka:stock.changed",
                "target": "01J0000000000000000000NVTY", "target_name": "inventory",
                "evidence": [{"path": "a.js"}]}),
            Origin::Agent,
        )
        .unwrap();
        let lookup = read_as(
            &orders,
            json!({"operation": "lookup", "query": "Inventory"}),
        )
        .unwrap();
        assert_eq!(lookup["systems"][0]["id"], "01J0000000000000000000NVTY");
        assert_eq!(lookup["systems"][0]["mapped"], false);
        let drift = read_as(&orders, json!({"operation": "drift"})).unwrap();
        assert_eq!(drift["edges"][0]["identity"], "kafka:stock.changed");
        assert_eq!(drift["edges"][0]["status"], "unresolved");

        // Both use one database server: its outage takes both down.
        save_as(
            &payments,
            json!({"side": "consumes", "kind": "resource",
                "identity": "postgresql://ledger@payments-db:5432/ledger", "evidence": [{"path": "db.js"}]}),
            Origin::Agent,
        )
        .unwrap();
        let near = save_as(
            &orders,
            json!({"side": "consumes", "kind": "resource", "identity": "postgres://payments_database/reports",
                "evidence": [{"path": "r.js"}]}),
            Origin::Agent,
        )
        .unwrap_err();
        assert_eq!(near.code, "resource_conflicts");
        save_as(
            &orders,
            json!({"side": "consumes", "kind": "resource", "identity": "postgres://payments-db/reports",
                "evidence": [{"path": "r.js"}]}),
            Origin::Agent,
        )
        .unwrap();
        let outage = read_as(
            &orders,
            json!({"operation": "outage", "system": "resource:postgres://payments-db"}),
        )
        .unwrap();
        let hit: Vec<(&str, &str)> = outage["systems"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["system"]["name"].as_str().unwrap(),
                    s["effect"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(hit, [("orders", "down"), ("payments", "down")]);

        // Aliases cannot take another system's name.
        let taken = save_as(
            &orders,
            json!({"side": "alias", "identity": "payments"}),
            Origin::Person,
        )
        .unwrap_err();
        assert_eq!(taken.code, "alias_taken");

        let removed = delete(
            &orders.file,
            from(
                json!({"side": "consumes", "kind": "http", "identity": "POST /pay", "target": "payments"}),
            ),
            &state().1,
        );
        assert!(removed.is_ok());
        assert_eq!(
            delete(
                &orders.file,
                from(json!({"side": "alias", "identity": "x"})),
                &state().1
            )
            .unwrap_err()
            .code,
            "mesh_entry_not_found"
        );
        assert_eq!(
            read_as(&orders, json!({"operation": "outage", "system": "nowhere"}))
                .unwrap_err()
                .code,
            "mesh_system_not_found"
        );
    }
}
