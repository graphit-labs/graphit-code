//! Native `mesh_read`, `mesh_save` and `mesh_delete`: the local service mesh of the selected
//! project, resolved against the other local projects the caller can read.
use super::*;
use crate::mesh_local::{self, LocalSystem};
use graphit_core::ignore_rules::IgnoreScope;
use graphit_core::project_paths::ProjectPaths;
use graphit_core::version_context::VersionContext;

type Selection = (
    ProjectPaths,
    graphit_core::project_identity::ProjectId,
    VersionContext,
);

impl TaskServer {
    /// The files of a checkout the mesh reads.
    fn mesh_scope(paths: &ProjectPaths) -> io::Result<IgnoreScope> {
        graphit_mesh::scope(paths.root(), paths.brand().directory())
    }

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
            declarations: paths
                .brand_directory()
                .join(graphit_mesh::declaration::FILE_NAME),
        })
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
        let refresh = |paths: &ProjectPaths,
                       system: &LocalSystem|
         -> Result<graphit_mesh::Refresh, ReadFailure> {
            let scope = Self::mesh_scope(paths).map_err(|_| fail("mesh_unavailable"))?;
            system.refresh(&scope).map_err(|_| fail("mesh_unavailable"))
        };
        match operation {
            "mesh_save" | "mesh_delete" => {
                authorize(principal, Permission::MutateModule(Module::Ast)).map_err(denied)?;
                let mut value = if operation == "mesh_save" {
                    let mut input = input;
                    let origin = match input.as_object_mut().and_then(|i| i.remove("origin")) {
                        Some(Value::String(origin)) if origin == "declared" => {
                            graphit_mesh::Origin::Declared
                        }
                        _ => graphit_mesh::Origin::Agent,
                    };
                    let input =
                        serde_json::from_value(input).map_err(|_| fail("invalid_arguments"))?;
                    mesh_local::save(&current.declarations, input, origin)
                } else {
                    let input =
                        serde_json::from_value(input).map_err(|_| fail("invalid_arguments"))?;
                    mesh_local::delete(&current.declarations, input)
                }
                .map_err(fail)?;
                let document = refresh(paths, &current)?.document;
                value["file"] = json!(relative_file(paths, &current));
                value["system"] = json!(document.project);
                value["version"] = json!(document.version);
                value["digest"] = json!(document.digest);
                Ok(value)
            }
            "mesh_read" => {
                authorize(principal, Permission::Read(Module::Ast)).map_err(denied)?;
                let input: mesh_local::ReadInput =
                    serde_json::from_value(input).map_err(|_| fail("invalid_arguments"))?;
                refresh(paths, &current)?;
                let mut stores = std::collections::BTreeSet::new();
                let mut documents = Vec::new();
                for (index, (other_paths, other_id, other_version)) in projects.iter().enumerate() {
                    original
                        .check()
                        .map_err(|_| fail("request_cancelled_or_expired"))?;
                    let Ok(project) = PublicationScope::project(other_paths, *other_id) else {
                        continue;
                    };
                    let readable = caller
                        .with_project(ProjectSelection {
                            scope: &project,
                            version: other_version,
                        })
                        .is_ok_and(|admitted| {
                            authorize(&admitted, Permission::Read(Module::Ast)).is_ok()
                        });
                    if !readable
                        || !self
                            .0
                            .live_projects
                            .is_active(other_paths, *other_id, other_version)
                            .unwrap_or(false)
                    {
                        continue;
                    }
                    let Ok(system) =
                        Self::mesh_system(other_paths, *other_id, other_version, &names)
                    else {
                        continue;
                    };
                    // Another checkout is refreshed too; one that cannot be read keeps its last document.
                    if index != selected {
                        let _ = refresh(other_paths, &system);
                    }
                    if stores.insert(system.store.clone())
                        && let Ok(stored) = system.store().documents()
                    {
                        documents.extend(stored);
                    }
                }
                let mut value = mesh_local::read(input, &current, &documents).map_err(fail)?;
                if value["format"] == json!("graphit.mesh.declarations/v1") {
                    value["file"] = json!(relative_file(paths, &current));
                }
                Ok(value)
            }
            _ => Err(fail("unknown_operation")),
        }
    }
}

/// The declarations file, relative to the checkout and written with `/`.
fn relative_file(paths: &ProjectPaths, system: &LocalSystem) -> String {
    system
        .declarations
        .strip_prefix(paths.root())
        .unwrap_or(&system.declarations)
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
        let scope = Self::mesh_scope(paths).map_err(|_| "mesh_unavailable")?;
        current.refresh(&scope).map_err(|_| "mesh_unavailable")?;
        let documents = current
            .store()
            .documents()
            .map_err(|_| "mesh_unavailable")?;
        mesh_local::read(input, &current, &documents)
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
        // The serializer is not Send: finish the path before awaiting.
        let path = {
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            let system = || input.system.clone().ok_or_else(|| fail("system_required"));
            let path = match input.operation {
                Op::Declarations => return Err(fail("mesh_declarations_local_only")),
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
                    let system: String =
                        url::form_urlencoded::byte_serialize(system()?.as_bytes()).collect();
                    format!("/v1/mesh/projects/{system}")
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
                    Some("forbidden") => "forbidden",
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
                    let identity = graphit_mesh::declaration::normalise_identity(kind, identity);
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
            Op::Consumers | Op::Providers => {
                let side = if input.operation == Op::Consumers {
                    "inbound"
                } else {
                    "outbound"
                };
                json!({"format": graphit_mesh::GRAPH_FORMAT, "scope": "broker",
                    "system": value["system"].take(), "edges": narrow(value[side].take())})
            }
            Op::Drift => {
                let edges: Vec<Value> = narrow(value["edges"].take())
                    .as_array()
                    .map(|edges| {
                        edges
                            .iter()
                            .filter(|e| {
                                matches!(
                                    e["status"].as_str(),
                                    Some("drift" | "unresolved" | "ambiguous")
                                ) && input.system.as_deref().is_none_or(|s| {
                                    e["from"]["system"] == json!(s) || e["to"]["system"] == json!(s)
                                })
                            })
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                json!({"format": graphit_mesh::GRAPH_FORMAT, "scope": "broker",
                    "systems": value["systems"].take(), "edges": edges})
            }
            _ => value,
        })
    }
}
