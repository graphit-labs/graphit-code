//! Agent catalogue calls from a Broker user over web MCP (Claude web, ChatGPT and other
//! remote clients). They run through the same Broker-mode reads and writes as the web UI:
//! each project is admitted by the Broker's per-project, per-module decision.
use super::super::request::Selection;
use super::*;
use crate::agent_catalog as catalog;
use serde_json::Map;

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
        let project = args.remove("project");
        let selection = || -> Result<Selection, ReadFailure> {
            let snapshot = self.record_snapshot()?;
            let (paths, id, version) =
                catalog::local_project(&snapshot, project.clone()).map_err(failure)?;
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
            catalog::MESH => {
                // The Broker's mesh; `system` defaults to the selected project, except for a
                // search, which covers every system.
                if !args.contains_key("system")
                    && args.get("operation").and_then(Value::as_str) != Some("search")
                    && let Some(id) = selection().ok().and_then(|selected| selected.project_id)
                {
                    args.insert("system".into(), id.to_string().into());
                }
                (
                    "mesh_read",
                    Arguments {
                        selection: Selection::default(),
                        input: Some(Value::Object(args)),
                    },
                )
            }
            catalog::TASK_FIND | catalog::TASK_GET | catalog::TASK_SAVE | catalog::TASK_NOTE => (
                tool.strip_prefix("task_").expect("task tool"),
                Arguments {
                    selection: selection()?,
                    input: Some(Value::Object(args)),
                },
            ),
            catalog::KNOWLEDGE_SEARCH => {
                let mut input = Map::new();
                for (from, to) in [("query", "query"), ("mode", "mode"), ("limit", "page_size")] {
                    if let Some(value) = args.remove(from) {
                        input.insert(to.into(), value);
                    }
                }
                input.entry("mode").or_insert_with(|| "fts".into());
                if let Some(cursor) =
                    catalog::decode_cursor(args.remove("cursor")).map_err(failure)?
                {
                    input.insert("cursor".into(), cursor);
                }
                (
                    "knowledge_search",
                    Arguments {
                        selection: selection()?,
                        input: Some(serde_json::json!({ "Search": input })),
                    },
                )
            }
            catalog::KNOWLEDGE_GET => {
                let slug = match (args.remove("slug"), args.remove("path")) {
                    (Some(Value::String(slug)), None) => slug,
                    (None, Some(path)) => crate::knowledge_id::calculate(
                        Some(serde_json::json!({ "path": path })),
                        self.0.policy.content,
                    )
                    .ok()
                    .and_then(|value| value["id"].as_str().map(str::to_owned))
                    .ok_or_else(|| failure("invalid_path"))?,
                    _ => return Err(failure("slug_or_path_required")),
                };
                (
                    "knowledge_page",
                    Arguments {
                        selection: selection()?,
                        input: Some(serde_json::json!({ "Page": { "slug": slug } })),
                    },
                )
            }
            catalog::KNOWLEDGE_LIST => {
                let limit = args.remove("limit");
                let view = args.remove("view");
                let (operation, query) = match view.as_ref().map(Value::as_str) {
                    None | Some(Some("heads")) => {
                        let mut list = Map::new();
                        if let Some(limit) = limit {
                            list.insert("page_size".into(), limit);
                        }
                        if let Some(cursor) =
                            catalog::decode_cursor(args.remove("cursor")).map_err(failure)?
                        {
                            list.insert("cursor".into(), cursor);
                        }
                        ("knowledge_list", serde_json::json!({ "List": list }))
                    }
                    Some(Some("lint")) => ("knowledge_lint", serde_json::json!({ "Lint": {} })),
                    _ => {
                        return Err(failure(
                            "the Knowledge log reads the daemon's local Git history; web MCP callers can list heads or lint",
                        ));
                    }
                };
                (
                    operation,
                    Arguments {
                        selection: selection()?,
                        input: Some(query),
                    },
                )
            }
            catalog::REFERENCES => {
                let (operation, input) = catalog::references_input(args).map_err(failure)?;
                (
                    operation,
                    Arguments {
                        selection: selection()?,
                        input: Some(input),
                    },
                )
            }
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
            catalog::ANSWER_SEARCH
            | catalog::ANSWER_GET
            | catalog::ANSWER_SAVE
            | catalog::ANSWER_DELETE
            | catalog::ANSWER_SHARE => {
                let (operation, scope, input) =
                    catalog::answer_input(tool, args, "user").map_err(failure)?;
                let operation = if scope == "user" {
                    match operation {
                        "answer_list" => "user_answer_list",
                        "answer_get" => "user_answer_get",
                        "answer_search" => "user_answer_search",
                        "answer_save" => "user_answer_save",
                        "answer_delete" => "user_answer_delete",
                        "answer_share" => "user_answer_share",
                        "answer_shares" => "user_answer_shares",
                        other => other,
                    }
                } else {
                    operation
                };
                (
                    operation,
                    Arguments {
                        selection: selection()?,
                        input: Some(input),
                    },
                )
            }
            _ => return Err(failure("tool_unavailable_for_broker_callers")),
        };
        Box::pin(self.read_broker(arguments, operation, principal, backend, original)).await
    }
}
