//! Agent catalogue calls from a Broker user over web MCP (Claude web, ChatGPT and other
//! remote clients). They run through the same Broker-mode reads and writes as the web UI:
//! each project is admitted by the Broker's per-project, per-module decision.
use super::super::request::Selection;
use super::*;
use crate::agent_catalog as catalog;
use serde_json::Map;

/// Catalogue tools a Broker MCP caller can use today.
pub(crate) const TOOLS: [&str; 7] = [
    catalog::PROJECTS,
    catalog::TASK_FIND,
    catalog::TASK_GET,
    catalog::MEMORY_SEARCH,
    catalog::MEMORY_GET,
    catalog::MEMORY_SAVE,
    catalog::MEMORY_DELETE,
];

impl TaskServer {
    /// Run one catalogue tool for a Broker principal. `project` selects a local project by
    /// name, id, directory or `id@version`; without it the current project is used.
    pub(crate) async fn broker_tool(
        &self,
        tool: &str,
        mut args: Map<String, Value>,
        principal: &graphit_auth::Principal,
        backend: &BrokerProjectAccess,
        original: &RequestContext<'_>,
    ) -> Result<BrowserReadOutput, ReadFailure> {
        let failure = |code| ReadFailure::task(Failure::new(code));
        let project = match args.remove("project") {
            Some(Value::String(project)) => Some(project),
            None => None,
            Some(_) => return Err(failure("invalid_project")),
        };
        let selection = || -> Result<Selection, ReadFailure> {
            let snapshot = self.record_snapshot()?;
            let index = match project.as_deref() {
                None => snapshot
                    .current
                    .ok_or_else(|| failure("selection_unavailable"))?,
                Some(project) => {
                    match catalog::resolve_project(project, &snapshot.projects, snapshot.current)
                        .map_err(failure)?
                    {
                        catalog::Target::Local(index) => index,
                        catalog::Target::Context { .. } => {
                            return Err(failure("project_context_unsupported"));
                        }
                    }
                }
            };
            let (paths, id, version) = &snapshot.projects[index];
            Ok(Selection {
                project_dir: Some(
                    graphit_core::native_path::NativePath::new(paths.root().to_owned())
                        .map_err(|_| failure("invalid_selection"))?,
                ),
                project_id: Some(*id),
                project_version: Some(version.version().to_owned()),
            })
        };
        let (operation, arguments) = match tool {
            catalog::PROJECTS => (
                "contexts",
                Arguments {
                    selection: Selection::default(),
                    input: None,
                },
            ),
            catalog::TASK_FIND | catalog::TASK_GET => (
                if tool == catalog::TASK_FIND {
                    "find"
                } else {
                    "get"
                },
                Arguments {
                    selection: selection()?,
                    input: Some(Value::Object(args)),
                },
            ),
            catalog::MEMORY_SEARCH
            | catalog::MEMORY_GET
            | catalog::MEMORY_SAVE
            | catalog::MEMORY_DELETE => {
                let user = args.remove("scope") == Some(Value::String("user".into()));
                let (operation, input) = catalog::memory_input(tool, args);
                let query = super::super::native_records::query(operation, input)
                    .ok_or_else(|| failure("unknown_operation"))?;
                if user {
                    if project.is_some() {
                        return Err(failure("user_scope_has_no_project"));
                    }
                    let operation = match operation {
                        "memory_list" => "user_memory_list",
                        "memory_get" => "user_memory_get",
                        "memory_history" => "user_memory_history",
                        "memory_search" => "user_memory_search",
                        _ => "user_memory_mutation",
                    };
                    (
                        operation,
                        Arguments {
                            selection: Selection::default(),
                            input: Some(query),
                        },
                    )
                } else {
                    (
                        operation,
                        Arguments {
                            selection: selection()?,
                            input: Some(query),
                        },
                    )
                }
            }
            _ => return Err(failure("tool_unavailable_for_broker_callers")),
        };
        Box::pin(self.read_broker(
            arguments,
            operation,
            principal,
            backend,
            original,
            #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
            None,
        ))
        .await
    }
}
