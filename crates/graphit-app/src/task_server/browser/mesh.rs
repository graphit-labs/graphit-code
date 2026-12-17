//! Native `mesh_read`, `mesh_save` and `mesh_delete`: the local service mesh of the selected
//! project, resolved against the other local projects the caller can read, and strict writes to
//! its `.graphit/mesh.yaml` checked against every system registered here.
use super::*;
use crate::mesh_local::{self, LocalSystem};
use graphit_core::project_paths::ProjectPaths;
use graphit_core::version_context::VersionContext;

type Selection = (
    ProjectPaths,
    graphit_core::project_identity::ProjectId,
    VersionContext,
);

impl From<mesh_local::MeshError> for Failure {
    fn from(error: mesh_local::MeshError) -> Self {
        let mut failure = Failure::new(error.code);
        if let Some(message) = error.message {
            failure.message = message.into();
        }
        failure
    }
}

impl TaskServer {
    fn mesh_system(
        paths: &ProjectPaths,
        id: graphit_core::project_identity::ProjectId,
        version: &VersionContext,
        names: &[crate::live_project_selections::ProjectName],
    ) -> io::Result<LocalSystem> {
        let name = names
            .iter()
            .find(|n| n.project_id == id)
            .map_or_else(|| id.to_string(), |n| n.name.clone());
        Ok(LocalSystem {
            project: graphit_mesh::ProjectRef {
                id: id.to_string(),
                name,
            },
            version: version.version().to_owned(),
            commit: None,
            store: paths.project_runtime(id, &["mesh"])?,
            file: paths.brand_directory().join(graphit_mesh::file::FILE_NAME),
        })
    }

    /// The meshes of the local projects the caller can read, each active checkout read again
    /// first; one that cannot be read keeps its last revision.
    fn local_mesh_stores(
        &self,
        projects: &[Selection],
        names: &[crate::live_project_selections::ProjectName],
        caller: &Principal,
        original: &RequestContext<'_>,
    ) -> Result<Vec<(graphit_mesh::ProjectRef, graphit_mesh::Store)>, ReadFailure> {
        let fail = |code| ReadFailure::task(Failure::new(code));
        let mut seen = std::collections::BTreeSet::new();
        let mut stores = Vec::new();
        for (paths, id, version) in projects {
            original
                .check()
                .map_err(|_| fail("request_cancelled_or_expired"))?;
            let Ok(project) = PublicationScope::project(paths, *id) else {
                continue;
            };
            let readable = caller
                .with_project(ProjectSelection {
                    scope: &project,
                    version,
                })
                .is_ok_and(|admitted| authorize(&admitted, Permission::Read(Module::Ast)).is_ok());
            if !readable
                || !self
                    .0
                    .live_projects
                    .is_active(paths, *id, version)
                    .unwrap_or(false)
            {
                continue;
            }
            let Ok(system) = Self::mesh_system(paths, *id, version, names) else {
                continue;
            };
            let _ = system.refresh();
            if seen.insert(system.store.clone()) {
                stores.push((system.project.clone(), system.store()));
            }
        }
        Ok(stores)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn local_mesh(
        &self,
        operation: &str,
        input: Option<Value>,
        projects: &[Selection],
        selected: usize,
        caller: &Principal,
        principal: &Principal,
        original: &RequestContext<'_>,
    ) -> Result<Value, ReadFailure> {
        let fail = |code| ReadFailure::task(Failure::new(code));
        let mesh_fail = |error: mesh_local::MeshError| ReadFailure::task(error.into());
        let denied = |e| ReadFailure::task(Failure::auth(e));
        let input = input.ok_or_else(|| fail("invalid_arguments"))?;
        let names =
            crate::live_project_selections::project_names(projects.iter(), original.snapshot())
                .map_err(|_| fail("selection_unavailable"))?;
        let (paths, id, version) = projects
            .get(selected)
            .ok_or_else(|| fail("selection_unavailable"))?;
        let current = Self::mesh_system(paths, *id, version, &names)
            .map_err(|_| fail("selection_unavailable"))?;
        let write = operation == "mesh_save" || operation == "mesh_delete";
        if write {
            authorize(principal, Permission::MutateModule(Module::Ast)).map_err(denied)?;
        } else if operation == "mesh_read" {
            authorize(principal, Permission::Read(Module::Ast)).map_err(denied)?;
        } else {
            return Err(fail("unknown_operation"));
        }
        // What the file says now is recorded before a write changes it.
        let checkout = current
            .refresh()
            .map_err(|_| fail("mesh_unavailable"))?
            .document;
        let sources = mesh_local::Sources {
            current: &current,
            checkout,
            systems: self.local_mesh_stores(projects, &names, caller, original)?,
            installed: names
                .iter()
                .map(|n| (n.project_id.to_string(), n.name.clone()))
                .collect(),
        };
        let own = current.project.id.clone();
        if write {
            let registry = sources.registry(&sources.documents(None));
            let mut value = if operation == "mesh_save" {
                let mut input = input;
                let origin = match input.as_object_mut().and_then(|i| i.remove("origin")) {
                    Some(Value::String(origin)) if origin == "person" => {
                        graphit_mesh::Origin::Person
                    }
                    _ => graphit_mesh::Origin::Agent,
                };
                let input = serde_json::from_value(input).map_err(|_| fail("invalid_arguments"))?;
                mesh_local::save(&current.file, &own, input, origin, &registry)
            } else {
                let input = serde_json::from_value(input).map_err(|_| fail("invalid_arguments"))?;
                mesh_local::delete(&current.file, input, &registry)
            }
            .map_err(mesh_fail)?;
            let document = current
                .refresh()
                .map_err(|_| fail("mesh_unavailable"))?
                .document;
            let revision = current
                .store()
                .revision(&document.version, None)
                .ok()
                .flatten();
            value["file"] = json!(relative_file(paths, &current));
            value["system"] = json!(document.project);
            value["version"] = json!(document.version);
            value["digest"] = json!(document.digest);
            value["revision"] = json!(revision.map(|r| r.at.revision));
            return Ok(value);
        }
        let input: mesh_local::ReadInput =
            serde_json::from_value(input).map_err(|_| fail("invalid_arguments"))?;
        let mut value = mesh_local::read(input, &sources).map_err(mesh_fail)?;
        if value["format"] == json!(graphit_mesh::FILE_FORMAT) {
            value["file"] = json!(relative_file(paths, &current));
        }
        Ok(value)
    }
}

/// The mesh file, relative to the checkout and written with `/`.
fn relative_file(paths: &ProjectPaths, system: &LocalSystem) -> String {
    system
        .file
        .strip_prefix(paths.root())
        .unwrap_or(&system.file)
        .to_string_lossy()
        .replace('\\', "/")
}

impl TaskServer {
    /// `mesh_read` for a Role: the selected project alone (every version it has a mesh of),
    /// since a Role is bound to one project. `principal` is already admitted to it.
    pub(crate) fn role_mesh(
        selected: &Selection,
        principal: &Principal,
        input: Option<Value>,
        original: &RequestContext<'_>,
    ) -> Result<Value, &'static str> {
        authorize(principal, Permission::Read(Module::Ast))
            .map_err(|_| "authentication_or_permission_denied")?;
        let input: mesh_local::ReadInput =
            serde_json::from_value(input.unwrap_or_else(|| json!({})))
                .map_err(|_| "invalid_arguments")?;
        let names = crate::live_project_selections::project_names(
            std::iter::once(selected),
            original.snapshot(),
        )
        .map_err(|_| "selection_unavailable")?;
        let (paths, id, version) = selected;
        let current =
            Self::mesh_system(paths, *id, version, &names).map_err(|_| "selection_unavailable")?;
        let checkout = current.refresh().map_err(|_| "mesh_unavailable")?.document;
        let sources = mesh_local::Sources {
            current: &current,
            checkout,
            systems: vec![(current.project.clone(), current.store())],
            installed: vec![(current.project.id.clone(), current.project.name.clone())],
        };
        mesh_local::read(input, &sources).map_err(|e| e.code)
    }

    /// `mesh_read` for a signed-in Broker user: the Broker's complete mesh, as that user may
    /// see it. Consumers, providers and drift are narrowed here from the system and graph reads.
    pub(super) async fn broker_mesh(
        &self,
        input: Option<Value>,
        principal: &Principal,
        backend: &BrokerProjectAccess,
        original: &RequestContext<'_>,
    ) -> Result<Value, ReadFailure> {
        use mesh_local::ReadOperation as Op;
        let fail = |code: &'static str| ReadFailure::task(Failure::new(code));
        let input: mesh_local::ReadInput =
            serde_json::from_value(input.ok_or_else(|| fail("invalid_arguments"))?)
                .map_err(|_| fail("invalid_arguments"))?;
        let identity = principal
            .identity()
            .ok_or_else(|| fail("broker_identity_required"))?;
        let at = input
            .moment()
            .map_err(|error| ReadFailure::task(error.into()))?;
        // The serializer is not Send: finish the path before awaiting.
        let path = {
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            let system = || input.system.clone().ok_or_else(|| fail("system_required"));
            let project = || -> Result<String, ReadFailure> {
                let system: String =
                    url::form_urlencoded::byte_serialize(system()?.as_bytes()).collect();
                Ok(format!("/v1/mesh/projects/{system}"))
            };
            if let Some(at) = &at
                && input.operation != Op::Compare
            {
                query.append_pair("at", at);
            }
            if let Some(revision) = input.revision
                && input.operation != Op::Compare
            {
                query.append_pair("revision", &revision.to_string());
            }
            let path = match input.operation {
                Op::File => return Err(fail("mesh_file_local_only")),
                Op::Lookup => "/v1/mesh".to_owned(),
                Op::Graph | Op::Drift | Op::Outage => {
                    let versions = match input.operation {
                        Op::Drift => Some("all"),
                        Op::Outage => None,
                        _ => input.versions.as_deref(),
                    };
                    if let Some(versions) = versions {
                        query.append_pair("version", versions);
                    }
                    "/v1/mesh".to_owned()
                }
                Op::System | Op::Consumers | Op::Providers => {
                    if let Some(version) = &input.version {
                        query.append_pair("version", version);
                    }
                    project()?
                }
                Op::History => {
                    if let Some(version) = &input.version {
                        query.append_pair("version", version);
                    }
                    for (name, value) in [
                        ("before", input.before.map(|n| n.to_string())),
                        ("limit", input.limit.map(|n| n.to_string())),
                    ] {
                        if let Some(value) = value {
                            query.append_pair(name, &value);
                        }
                    }
                    format!("{}/history", project()?)
                }
                Op::Compare => {
                    if let Some(version) = &input.version {
                        query.append_pair("version", version);
                    }
                    for (name, value) in [
                        ("from", input.revision.map(|n| n.to_string())),
                        ("at", at.clone()),
                        ("to", input.to_revision.map(|n| n.to_string())),
                    ] {
                        if let Some(value) = value {
                            query.append_pair(name, &value);
                        }
                    }
                    format!("{}/compare", project()?)
                }
                Op::Search => {
                    for (name, value) in [
                        ("q", input.query.clone()),
                        ("project", input.system.clone()),
                        ("version", input.version.clone()),
                        ("kind", input.kind.map(|k| k.as_str().to_owned())),
                        ("limit", input.limit.map(|n| n.to_string())),
                    ] {
                        if let Some(value) = value {
                            query.append_pair(name, &value);
                        }
                    }
                    "/v1/mesh/search".to_owned()
                }
                Op::Impact => {
                    query.append_pair("project", &system()?);
                    if let Some(version) = &input.version {
                        query.append_pair("version", version);
                    }
                    let kind = input.kind.ok_or_else(|| fail("kind_required"))?;
                    query.append_pair("kind", kind.as_str());
                    query.append_pair("identity", input.identity.as_deref().unwrap_or(""));
                    query.append_pair("depth", &input.depth.unwrap_or(3).to_string());
                    "/v1/mesh/impact".to_owned()
                }
            };
            let query = query.finish();
            if query.is_empty() {
                path
            } else {
                format!("{path}?{query}")
            }
        };
        let (status, body) = backend
            .mesh(identity, &path, original)
            .await
            .map_err(|_| fail("mesh_unavailable"))?;
        if !status.is_success() {
            return Err(fail(
                match graphit_auth::broker::error_code(&body).as_deref() {
                    Some("mesh_system_not_found") => "mesh_system_not_found",
                    Some("mesh_revision_not_found") => "mesh_revision_not_found",
                    Some("forbidden") => "project_access_denied",
                    Some("invalid_arguments") => "invalid_arguments",
                    _ => "mesh_unavailable",
                },
            ));
        }
        let mut value: Value =
            serde_json::from_slice(&body).map_err(|_| fail("mesh_unavailable"))?;
        let filter = |edge: &Value| {
            input
                .kind
                .is_none_or(|kind| edge["kind"] == json!(kind.as_str()))
                && input.identity.as_deref().is_none_or(|identity| {
                    let kind = input.kind.unwrap_or(
                        graphit_mesh::Kind::parse(edge["kind"].as_str().unwrap_or(""))
                            .unwrap_or(graphit_mesh::Kind::Http),
                    );
                    let identity = graphit_mesh::identity::normalise(kind, identity);
                    let found = edge["identity"].as_str().unwrap_or("");
                    graphit_mesh::identity::matches(kind, found, &identity)
                        || graphit_mesh::identity::matches(kind, &identity, found)
                })
        };
        let narrow = |edges: Value| -> Value {
            Value::Array(
                edges
                    .as_array()
                    .map(|edges| edges.iter().filter(|e| filter(e)).cloned().collect())
                    .unwrap_or_default(),
            )
        };
        Ok(match input.operation {
            Op::Outage => {
                let graph: graphit_mesh::MeshGraph =
                    serde_json::from_value(value).map_err(|_| fail("mesh_unavailable"))?;
                let reference = input
                    .system
                    .as_deref()
                    .ok_or_else(|| fail("system_required"))?;
                let node = mesh_local::outage_node(&graph, None, reference)
                    .ok_or_else(|| fail("mesh_system_not_found"))?;
                let depth = input
                    .depth
                    .unwrap_or(mesh_local::OUTAGE_DEPTH)
                    .clamp(1, mesh_local::MAX_OUTAGE_DEPTH);
                let outage = graphit_mesh::analysis::outage(&graph, &node, depth)
                    .ok_or_else(|| fail("mesh_system_not_found"))?;
                serde_json::to_value(outage).map_err(|_| fail("mesh_unavailable"))?
            }
            Op::Lookup => {
                // Every system the Broker's mesh shows the reader, as a registry.
                let graph: graphit_mesh::MeshGraph =
                    serde_json::from_value(value).map_err(|_| fail("mesh_unavailable"))?;
                let known = graph
                    .systems
                    .iter()
                    .filter(|s| !s.anonymous)
                    .map(|s| graphit_mesh::Known {
                        id: s.id.clone(),
                        node: s.node,
                        name: s.name.clone(),
                        aliases: s.aliases.clone(),
                        mapped: s.mapped,
                    })
                    .collect();
                serde_json::to_value(
                    graphit_mesh::Registry::from_known(known)
                        .lookup(input.query.as_deref().unwrap_or(""), input.node),
                )
                .map_err(|_| fail("mesh_unavailable"))?
            }
            Op::Consumers | Op::Providers => {
                let side = if input.operation == Op::Consumers {
                    "inbound"
                } else {
                    "outbound"
                };
                json!({"format": graphit_mesh::GRAPH_FORMAT, "scope": "broker",
                    "as_of": value["as_of"].take(), "system": value["system"].take(), "edges": narrow(value[side].take())})
            }
            Op::Drift => {
                let edges: Vec<Value> = narrow(value["edges"].take())
                    .as_array()
                    .map(|edges| {
                        edges
                            .iter()
                            .filter(|e| {
                                matches!(e["status"].as_str(), Some("drift" | "unresolved"))
                                    && input.system.as_deref().is_none_or(|s| {
                                        e["from"]["system"] == json!(s)
                                            || e["to"]["system"] == json!(s)
                                    })
                            })
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                json!({"format": graphit_mesh::GRAPH_FORMAT, "scope": "broker",
                    "as_of": value["as_of"].take(), "systems": value["systems"].take(), "edges": edges})
            }
            _ => value,
        })
    }
}
