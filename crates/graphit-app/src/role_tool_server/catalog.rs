//! Role handlers for the agent catalogue. Each lean input maps onto one Role operation.
use crate::agent_catalog::{self as catalog, Entry};
use serde_json::{Map, Value, json};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Operation {
    Skill,
    /// Hidden: called by the Role hook command, never listed.
    SessionHook,
    TaskReferences,
    KnowledgeReferences,
    HubList,
    HubShow,
    HubContent,
    HubProjects,
    HubSearch,
    MemoryGet,
    MemoryList,
    MemoryHistory,
    MemorySearch,
    MemoryInsert,
    MemoryUpdate,
    MemoryDelete,
    KnowledgeList,
    KnowledgeSource,
    KnowledgeSearch,
    KnowledgeLog,
    Source,
    AstSchema,
    AstQuery,
    AstSearch,
    AstNeighborhood,
    AstReach,
    GitStatus,
    GitDiff,
    /// A service mesh read of the run's project.
    Mesh,
    /// An Answer read: `{operation, input}` of the shared Answer executor.
    Answer,
    /// An Answer save or delete.
    AnswerWrite,
}
impl Operation {
    pub fn hub(self) -> bool {
        matches!(
            self,
            Self::HubList | Self::HubShow | Self::HubContent | Self::HubProjects | Self::HubSearch
        )
    }
    pub fn references(self) -> bool {
        matches!(self, Self::TaskReferences | Self::KnowledgeReferences)
    }
    pub fn ast(self) -> bool {
        matches!(
            self,
            Self::AstSchema
                | Self::AstQuery
                | Self::AstSearch
                | Self::AstNeighborhood
                | Self::AstReach
        )
    }
    pub fn git(self) -> bool {
        matches!(self, Self::GitStatus | Self::GitDiff)
    }
    pub fn memory(self) -> bool {
        matches!(
            self,
            Self::MemoryGet
                | Self::MemoryList
                | Self::MemoryHistory
                | Self::MemorySearch
                | Self::MemoryInsert
                | Self::MemoryUpdate
                | Self::MemoryDelete
        )
    }
    pub fn knowledge(self) -> bool {
        matches!(
            self,
            Self::KnowledgeList
                | Self::KnowledgeSource
                | Self::KnowledgeSearch
                | Self::KnowledgeLog
        )
    }
    pub fn answer(self) -> bool {
        matches!(self, Self::Answer | Self::AnswerWrite)
    }
    pub fn write(self) -> bool {
        matches!(
            self,
            Self::MemoryInsert | Self::MemoryUpdate | Self::MemoryDelete | Self::AnswerWrite
        )
    }
}

/// The hidden Role hook operation name.
pub(super) fn is_session_hook(brand: &graphit_core::brand::Brand, name: &str) -> bool {
    brand
        .mcp_tool_name(&["session", "hook"])
        .is_ok_and(|hook| hook == name)
}

type Args = Map<String, Value>;

fn take(args: &mut Args, key: &str) -> Option<Value> {
    args.remove(key).filter(|value| !value.is_null())
}
fn rename(from: &mut Args, to: &mut Args, key: &str, renamed: &str) {
    if let Some(value) = take(from, key) {
        to.insert(renamed.into(), value);
    }
}
fn selectors(args: &mut Args) -> Value {
    let mut selectors = Args::new();
    if let Some(lines) = take(args, "lines") {
        if let Some(start) = lines.get("start") {
            selectors.insert("start_line".into(), start.clone());
        }
        if let Some(end) = lines.get("end") {
            selectors.insert("end_line".into(), end.clone());
        }
    }
    if let Some(pattern) = take(args, "pattern") {
        selectors.insert("pattern".into(), pattern);
    }
    Value::Object(selectors)
}
fn decode_cursor(args: &mut Args) -> Result<Option<Value>, &'static str> {
    catalog::decode_cursor(args.remove("cursor"))
}

/// Map a non-Task catalogue call onto its Role operation and handler input.
pub(super) fn translate(
    entry: &Entry,
    mut args: Args,
    content: graphit_hub::native::ContentLimits,
    active_broker: impl FnOnce() -> Option<String>,
) -> Result<(Operation, Value), &'static str> {
    let mut out = Args::new();
    if take(&mut args, "scope").is_some_and(|scope| scope != "project") {
        return Err("user_scope_unavailable");
    }
    let operation = match entry.name {
        catalog::AST_SEARCH => {
            rename(&mut args, &mut out, "query", "query");
            rename(&mut args, &mut out, "mode", "mode");
            rename(&mut args, &mut out, "limit", "k");
            Operation::AstSearch
        }
        catalog::AST_QUERY => {
            rename(&mut args, &mut out, "cypher", "query");
            rename(&mut args, &mut out, "params", "parameters");
            Operation::AstQuery
        }
        catalog::AST_SCHEMA => {
            if take(&mut args, "sample") == Some(Value::Bool(true)) {
                return Err("sample_unavailable");
            }
            Operation::AstSchema
        }
        catalog::AST_SOURCE => {
            if take(&mut args, "entity").is_some() {
                return Err("entity_unavailable");
            }
            rename(&mut args, &mut out, "path", "path");
            out.insert("selectors".into(), selectors(&mut args));
            Operation::Source
        }
        catalog::AST_NEIGHBORHOOD => {
            rename(&mut args, &mut out, "label", "anchor_label");
            if let Some(key) = take(&mut args, "key") {
                out.insert("anchor_key".into(), json!({"type":"string","value":key}));
            }
            rename(&mut args, &mut out, "relationship", "relationship");
            rename(&mut args, &mut out, "direction", "direction");
            out.insert(
                "limit".into(),
                take(&mut args, "limit").unwrap_or_else(|| json!(20)),
            );
            if let Some(cursor) = decode_cursor(&mut args)? {
                out.insert("cursor".into(), cursor);
            }
            Operation::AstNeighborhood
        }
        catalog::AST_REACH => {
            out.extend(catalog::reach_input(&mut args));
            Operation::AstReach
        }
        catalog::MESH => {
            out = std::mem::take(&mut args);
            Operation::Mesh
        }
        catalog::KNOWLEDGE_SEARCH => {
            take(&mut args, "mode");
            rename(&mut args, &mut out, "query", "query");
            rename(&mut args, &mut out, "limit", "page_size");
            if let Some(cursor) = decode_cursor(&mut args)? {
                out.insert("cursor".into(), cursor);
            }
            Operation::KnowledgeSearch
        }
        catalog::KNOWLEDGE_GET => {
            let slug = match (take(&mut args, "slug"), take(&mut args, "path")) {
                (Some(slug), None) => slug,
                (None, Some(path)) => {
                    crate::knowledge_id::calculate(Some(json!({"path":path})), content)
                        .map_err(|_| "invalid_path")?["id"]
                        .clone()
                }
                _ => return Err("slug_or_path_required"),
            };
            out.insert("slug".into(), slug);
            out.insert("selectors".into(), selectors(&mut args));
            Operation::KnowledgeSource
        }
        catalog::KNOWLEDGE_LIST => {
            let limit = take(&mut args, "limit");
            match take(&mut args, "view").as_ref().and_then(Value::as_str) {
                None | Some("heads") => Operation::KnowledgeList,
                Some("log") => {
                    out.insert("limit".into(), limit.unwrap_or_else(|| json!(20)));
                    rename(&mut args, &mut out, "cursor", "cursor");
                    Operation::KnowledgeLog
                }
                Some(_) => return Err("view_unavailable"),
            }
        }
        catalog::MEMORY_SEARCH => {
            let mut filter = Args::new();
            for key in ["classification", "tag", "mandatory", "important"] {
                rename(&mut args, &mut filter, key, key);
            }
            match take(&mut args, "text") {
                None => {
                    out = filter;
                    Operation::MemoryList
                }
                Some(text) => {
                    out.insert("text".into(), text);
                    out.insert(
                        "top_k".into(),
                        take(&mut args, "limit").unwrap_or_else(|| json!(20)),
                    );
                    rename(&mut args, &mut out, "deleted", "include_deleted_history");
                    out.insert("filter".into(), Value::Object(filter));
                    Operation::MemorySearch
                }
            }
        }
        catalog::MEMORY_GET => {
            rename(&mut args, &mut out, "id", "id");
            if take(&mut args, "history") == Some(Value::Bool(true)) {
                Operation::MemoryHistory
            } else {
                Operation::MemoryGet
            }
        }
        catalog::MEMORY_SAVE => {
            out = args;
            if out.contains_key("id") {
                Operation::MemoryUpdate
            } else {
                for (key, default) in [
                    ("classification", json!("fact")),
                    ("mandatory", json!(false)),
                    ("important", json!(false)),
                ] {
                    out.entry(key).or_insert(default);
                }
                Operation::MemoryInsert
            }
        }
        catalog::MEMORY_DELETE => {
            rename(&mut args, &mut out, "id", "id");
            Operation::MemoryDelete
        }
        catalog::HUB_SEARCH => {
            let limit = take(&mut args, "limit").unwrap_or_else(|| json!(20));
            out.insert("limit".into(), limit);
            if take(&mut args, "remote") == Some(Value::Bool(true)) {
                out.insert("transport".into(), json!("broker"));
                if let Some(provider) =
                    take(&mut args, "provider").or_else(|| active_broker().map(Value::from))
                {
                    out.insert("provider".into(), provider);
                }
                rename(&mut args, &mut out, "cursor", "cursor");
                if args.contains_key("producer") {
                    rename(&mut args, &mut out, "producer", "producer");
                    rename(&mut args, &mut out, "type", "artifact_type");
                    rename(&mut args, &mut out, "id", "id");
                    Operation::HubSearch
                } else {
                    rename(&mut args, &mut out, "query", "name_prefix");
                    Operation::HubProjects
                }
            } else {
                out.insert("scope".into(), json!("project"));
                rename(&mut args, &mut out, "type", "artifact_type");
                rename(&mut args, &mut out, "id", "id");
                rename(&mut args, &mut out, "query", "query");
                if let Some(Value::String(cursor)) = take(&mut args, "cursor") {
                    let offset: u64 = cursor.parse().map_err(|_| "invalid_cursor")?;
                    out.insert("offset".into(), offset.into());
                }
                Operation::HubList
            }
        }
        catalog::HUB_READ => {
            out.insert("scope".into(), json!("project"));
            rename(&mut args, &mut out, "type", "artifact_type");
            rename(&mut args, &mut out, "id", "id");
            rename(&mut args, &mut out, "version", "version");
            if args.contains_key("path") {
                rename(&mut args, &mut out, "path", "path");
                Operation::HubContent
            } else {
                Operation::HubShow
            }
        }
        catalog::REFERENCES => {
            let id = take(&mut args, "id").unwrap_or(Value::Null);
            let incoming = take(&mut args, "direction") == Some(json!("incoming"));
            let cursor_key = if incoming {
                "incoming_cursor"
            } else {
                "outgoing_cursor"
            };
            out.insert("page_size".into(), json!(20));
            match take(&mut args, "kind").as_ref().and_then(Value::as_str) {
                Some(kind @ ("task" | "session")) => {
                    out.insert("focus".into(), json!({ kind: id }));
                    rename(&mut args, &mut out, "cursor", cursor_key);
                    Operation::TaskReferences
                }
                Some("knowledge") => {
                    if incoming {
                        out.insert(
                            "incoming".into(),
                            json!({"target_kind":"knowledge","id":id}),
                        );
                    } else {
                        out.insert("outgoing".into(), id);
                    }
                    if let Some(cursor) = decode_cursor(&mut args)? {
                        out.insert(cursor_key.into(), cursor);
                    }
                    Operation::KnowledgeReferences
                }
                _ => return Err("invalid_kind"),
            }
        }
        catalog::ANSWER_SEARCH
        | catalog::ANSWER_GET
        | catalog::ANSWER_SAVE
        | catalog::ANSWER_DELETE => {
            // `scope` was taken above: a role reads and writes its project's Answers only.
            let (operation, _, input) = catalog::answer_input(entry.name, args, "project")?;
            out.insert("operation".into(), operation.into());
            out.insert("input".into(), input);
            if matches!(entry.name, catalog::ANSWER_SAVE | catalog::ANSWER_DELETE) {
                Operation::AnswerWrite
            } else {
                Operation::Answer
            }
        }
        catalog::MODULE_SKILL => {
            out = args;
            Operation::Skill
        }
        catalog::GIT => match take(&mut args, "diff") {
            None => Operation::GitStatus,
            Some(diff) => {
                out.insert("comparison".into(), diff);
                Operation::GitDiff
            }
        },
        _ => return Err("unknown_tool"),
    };
    Ok((operation, Value::Object(out)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_hub_search_defaults_to_the_active_broker() {
        let brand = graphit_core::brand::Brand::default();
        let entry =
            catalog::find(&brand, catalog::Surface::Role, "graphit_hub_search").expect("entry");
        let content = graphit_hub::native::ContentLimits {
            max_input_bytes: 8192,
            max_output_bytes: 8192,
            max_depth: 8,
            max_nodes: 64,
            max_scalar_bytes: 1024,
            max_collection_entries: 64,
        };
        let search = |args: Value, active: Option<&str>| {
            let Value::Object(args) = args else {
                unreachable!()
            };
            let (operation, input) =
                translate(entry, args, content, || active.map(str::to_owned)).unwrap();
            assert!(operation == Operation::HubProjects);
            input["provider"].clone()
        };
        let remote = json!({"remote": true, "query": "graph"});
        assert_eq!(search(remote.clone(), Some("broker")), json!("broker"));
        assert_eq!(search(remote, None), Value::Null);
        let named = json!({"remote": true, "provider": "other"});
        assert_eq!(search(named, Some("broker")), json!("other"));
    }
}
