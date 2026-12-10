//! Root agent catalogue calls. Each lean input is mapped onto the existing Root handler.
use super::*;
use crate::agent_catalog::{self as catalog, Entry, Target};
use serde_json::Map;

type Args = Map<String, Value>;

fn invalid(code: &str) -> CallToolResult {
    crate::mcp_output::error(code, code.replace('_', " "))
}

/// The resolved `project` selector of one call.
#[derive(Clone)]
pub(super) enum Selected {
    Default,
    Local { dir: Value, version: String },
    Context(String),
}
impl Selected {
    /// Flat legacy selectors (`project_dir`/`project_version` or `context`).
    pub(super) fn flat(&self, args: &mut Args, contexts: bool) -> Result<(), &'static str> {
        match self {
            Self::Default => {}
            Self::Local { dir, version } => {
                args.insert("project_dir".into(), dir.clone());
                args.insert("project_version".into(), version.clone().into());
            }
            Self::Context(context) if contexts => {
                args.insert("context".into(), context.clone().into());
            }
            Self::Context(_) => return Err("project_context_unsupported"),
        }
        Ok(())
    }
    /// Envelope selection for native record handlers.
    pub(super) fn selection(&self) -> Result<Value, &'static str> {
        match self {
            Self::Default => Ok(json!({})),
            Self::Local { dir, version } => {
                Ok(json!({"project_dir":dir,"project_version":version}))
            }
            Self::Context(_) => Err("project_context_unsupported"),
        }
    }
}

fn take_str(args: &mut Args, key: &str) -> Option<String> {
    match args.remove(key) {
        Some(Value::String(value)) => Some(value),
        _ => None,
    }
}

fn lines_selectors(args: &mut Args) -> Value {
    let mut selectors = Args::new();
    if let Some(lines) = args.remove("lines") {
        if let Some(start) = lines.get("start") {
            selectors.insert("start_line".into(), start.clone());
        }
        if let Some(end) = lines.get("end") {
            selectors.insert("end_line".into(), end.clone());
        }
    }
    Value::Object(selectors)
}

fn decode_cursor(args: &mut Args) -> Result<Option<Value>, &'static str> {
    catalog::decode_cursor(args.remove("cursor"))
}

fn opaque(mut result: CallToolResult) -> CallToolResult {
    if let Some(value) = result.structured_content.as_mut() {
        catalog::encode_cursors(value);
    }
    result
}

impl SourceServer {
    /// The native record `selection` for a `project` selector (name, id, directory or
    /// `id@version`), resolved like every catalogue call.
    pub(super) fn project_selection(&self, project: &str) -> Result<Value, &'static str> {
        self.select(Some(project))?.selection()
    }
    /// The remote Hub `provider`, defaulting to the active Broker.
    fn provider(&self, args: &mut Args, out: &mut Args) {
        if let Some(provider) = args
            .remove("provider")
            .or_else(|| self.0.auth.issuer().active_broker().map(Value::from))
        {
            out.insert("provider".into(), provider);
        }
    }
    pub(super) fn select(&self, project: Option<&str>) -> Result<Selected, &'static str> {
        let Some(project) = project else {
            return Ok(Selected::Default);
        };
        let snapshot = self
            .0
            .live_projects
            .snapshot()
            .map_err(|_| "project_unavailable")?;
        match catalog::resolve_project(project, &snapshot.projects, snapshot.current)? {
            Target::Local(index) => {
                let (paths, _, version) = &snapshot.projects[index];
                let dir = graphit_core::native_path::NativePath::new(paths.root().to_owned())
                    .ok()
                    .and_then(|dir| serde_json::to_value(dir).ok())
                    .ok_or("project_unavailable")?;
                Ok(Selected::Local {
                    dir,
                    version: version.version().to_owned(),
                })
            }
            Target::Context { id, version } => Ok(Selected::Context(format!("{id}@{version}"))),
        }
    }

    async fn legacy(
        &self,
        name: &str,
        args: Args,
        context: McpRequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        self.call_legacy(
            CallToolRequestParams::new(name.to_owned()).with_arguments(args),
            context,
        )
        .await
    }

    pub(super) async fn call_entry(
        &self,
        entry: &Entry,
        mut args: Args,
        context: McpRequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        if let Err(code) = entry.check(&args) {
            return Ok(invalid(code).into());
        }
        let project = take_str(&mut args, "project");
        if let Some(published) = args.remove("published") {
            // A published release names itself (`id@version`); it is never resolved locally.
            let Some((id, version)) = project.as_deref().and_then(|p| p.rsplit_once('@')) else {
                return Ok(invalid("published_needs_id_at_version").into());
            };
            return Ok(self
                .call_published(entry, args, id, version, published, context)
                .await
                .unwrap_or_else(|code| invalid(code).into()));
        }
        let selected = match self.select(project.as_deref()) {
            Ok(selected) => selected,
            Err(code) => return Ok(invalid(code).into()),
        };
        match self.call_mapped(entry, args, &selected, context).await {
            Ok(response) => Ok(response),
            Err(Ok(code)) => Ok(invalid(code).into()),
            Err(Err(error)) => Err(error),
        }
    }

    /// An AST or Knowledge read of a release published on a Broker provider and not installed:
    /// the same imported reads the web UI makes with `published`, resolved from the provider's
    /// catalogue with the caller's HubRead service. Live and connected agents read remote
    /// projects this way without installing them.
    async fn call_published(
        &self,
        entry: &Entry,
        mut args: Args,
        id: &str,
        version: &str,
        published: Value,
        context: McpRequestContext<RoleServer>,
    ) -> Result<CallToolResponse, &'static str> {
        use crate::graph_server::BrowserOperation as Ast;
        let headers = context
            .extensions
            .get::<Parts>()
            .map(|parts| parts.headers.clone())
            .ok_or("native_credentials_required")?;
        let ast_source = json!({"id": id, "version": version, "published": published});
        let knowledge_source =
            json!({"kind": "imported_knowledge", "artifact": {"id": id, "version": version}});
        let mut out = Args::new();
        let ast = |operation: Ast, body: Value| (Some(operation), body);
        let (operation, body) = match entry.name {
            catalog::AST_SEARCH => {
                move_key(&mut args, &mut out, "query", "query");
                move_key(&mut args, &mut out, "mode", "mode");
                move_key(&mut args, &mut out, "limit", "k");
                ast(
                    Ast::ImportedSearch,
                    json!({"source": ast_source, "search": out}),
                )
            }
            catalog::AST_QUERY => {
                move_key(&mut args, &mut out, "cypher", "query");
                move_key(&mut args, &mut out, "params", "parameters");
                ast(
                    Ast::Imported(crate::graph_server::Operation::Query),
                    json!({"source": ast_source, "query": out}),
                )
            }
            catalog::AST_SCHEMA => {
                let operation = if args.remove("sample") == Some(Value::Bool(true)) {
                    crate::graph_server::Operation::Sample
                } else {
                    crate::graph_server::Operation::Schema
                };
                ast(Ast::Imported(operation), json!({"source": ast_source}))
            }
            catalog::AST_SOURCE => {
                move_key(&mut args, &mut out, "path", "path");
                move_key(&mut args, &mut out, "entity", "entity");
                move_key(&mut args, &mut out, "pattern", "pattern");
                if let Value::Object(lines) = lines_selectors(&mut args) {
                    out.extend(lines);
                }
                ast(
                    Ast::ImportedSource,
                    json!({"source": ast_source, "input": out}),
                )
            }
            catalog::AST_NEIGHBORHOOD => {
                move_key(&mut args, &mut out, "label", "anchor_label");
                if let Some(key) = args.remove("key") {
                    out.insert("anchor_key".into(), json!({"type":"string","value":key}));
                }
                move_key(&mut args, &mut out, "relationship", "relationship");
                move_key(&mut args, &mut out, "direction", "direction");
                out.insert(
                    "limit".into(),
                    args.remove("limit").unwrap_or_else(|| json!(20)),
                );
                ast(
                    Ast::Imported(crate::graph_server::Operation::Neighborhood),
                    json!({"source": ast_source, "neighborhood": out}),
                )
            }
            catalog::AST_REACH => ast(
                Ast::Imported(crate::graph_server::Operation::Reach),
                json!({"source": ast_source, "reach": catalog::reach_input(&mut args)}),
            ),
            catalog::KNOWLEDGE_SEARCH => {
                move_key(&mut args, &mut out, "query", "query");
                out.insert(
                    "mode".into(),
                    args.remove("mode").unwrap_or_else(|| json!("fts")),
                );
                move_key(&mut args, &mut out, "limit", "page_size");
                (
                    None,
                    json!({"operation": "imported_knowledge_search", "input": {
                    "source": knowledge_source, "search": out, "published": published}}),
                )
            }
            catalog::KNOWLEDGE_GET => {
                let slug = take_str(&mut args, "slug").ok_or("slug_required")?;
                (
                    None,
                    json!({"operation": "imported_knowledge_page", "input": {
                    "source": knowledge_source, "slug": slug, "published": published}}),
                )
            }
            catalog::KNOWLEDGE_LIST => (
                None,
                json!({"operation": "imported_knowledge_heads", "input": {
                    "source": knowledge_source, "published": published}}),
            ),
            _ => return Err("published_unsupported_for_tool"),
        };
        let cancel = Cancellation::default();
        let _guard = CancelOnDrop(cancel.clone());
        let bytes = match operation {
            Some(operation) => self
                .graph_server()
                .read_published(&headers, operation, body, self, &cancel)
                .await
                .map_err(|_| "published_read_failed")?,
            None => self
                .read_published_knowledge(&headers, body, &cancel)
                .await
                .map_err(|_| "published_read_failed")?,
        };
        let value: Value = serde_json::from_slice(&bytes).map_err(|_| "published_read_failed")?;
        Ok(crate::mcp_output::typed(value).into())
    }
    /// The web UI's imported Knowledge read (`/api/knowledge/imported/*`) for an MCP caller.
    async fn read_published_knowledge(
        &self,
        headers: &axum::http::HeaderMap,
        body: Value,
        cancel: &Cancellation,
    ) -> io::Result<Vec<u8>> {
        let operation = body["operation"].as_str().unwrap_or_default().to_owned();
        let input = serde_json::to_vec(&json!({"input": body["input"]}))?;
        let caller = self
            .graph_server()
            .mcp_caller(headers)
            .map_err(|_| io::Error::from(io::ErrorKind::PermissionDenied))?;
        let tasks = self.task_server().map_err(io::Error::other)?;
        let deadline = Instant::now() + self.0.policy.timeout;
        let original = RequestContext::new(self.0.policy.content, cancel, deadline)
            .map_err(io::Error::other)?;
        let arguments = crate::reference_explorer::parse(&input, self.0.policy.content, &operation)
            .map_err(|code| io::Error::new(io::ErrorKind::InvalidInput, code))?;
        let snapshot = tasks
            .record_snapshot()
            .map_err(|_| io::Error::other("record snapshot unavailable"))?;
        crate::reference_explorer::read(
            tasks.record_resources(&snapshot),
            arguments,
            &caller,
            &original,
            || tasks.memory_model(),
        )
        .await
        .map_err(|_| io::Error::other("published Knowledge read failed"))
    }

    async fn call_mapped(
        &self,
        entry: &Entry,
        mut args: Args,
        selected: &Selected,
        context: McpRequestContext<RoleServer>,
    ) -> Result<CallToolResponse, Result<&'static str, ErrorData>> {
        let legacy = |result: Result<CallToolResponse, ErrorData>| result.map_err(Err);
        let mut out = Args::new();
        match entry.name {
            catalog::SEARCH => {
                let Some(parts) = context.extensions.get::<Parts>() else {
                    return Err(Ok("credential_required"));
                };
                Ok(self
                    .unified_search(args, selected.clone(), &parts.headers, context.ct.clone())
                    .await
                    .into())
            }
            catalog::AST_SEARCH => {
                move_key(&mut args, &mut out, "query", "query");
                move_key(&mut args, &mut out, "mode", "mode");
                move_key(&mut args, &mut out, "limit", "k");
                selected.flat(&mut out, true).map_err(Ok)?;
                legacy(self.legacy(semantic::TOOL, out, context).await)
            }
            catalog::AST_QUERY => {
                move_key(&mut args, &mut out, "cypher", "query");
                move_key(&mut args, &mut out, "params", "parameters");
                selected.flat(&mut out, true).map_err(Ok)?;
                legacy(self.legacy("graphit_ast_query", out, context).await)
            }
            catalog::AST_SCHEMA => {
                let sample = args.remove("sample") == Some(Value::Bool(true));
                selected.flat(&mut out, true).map_err(Ok)?;
                let name = if sample {
                    "graphit_ast_sample"
                } else {
                    "graphit_ast_schema"
                };
                legacy(self.legacy(name, out, context).await)
            }
            catalog::AST_SOURCE => {
                // A read names its file, its entity, or both.
                if ["path", "entity"]
                    .iter()
                    .all(|key| args.get(*key).is_none_or(Value::is_null))
                {
                    return Err(Ok("invalid_arguments"));
                }
                move_key(&mut args, &mut out, "path", "path");
                move_key(&mut args, &mut out, "entity", "entity");
                move_key(&mut args, &mut out, "pattern", "pattern");
                if let Value::Object(lines) = lines_selectors(&mut args) {
                    out.extend(lines);
                }
                selected.flat(&mut out, true).map_err(Ok)?;
                legacy(self.legacy(TOOL, out, context).await)
            }
            catalog::AST_NEIGHBORHOOD => {
                move_key(&mut args, &mut out, "label", "anchor_label");
                if let Some(key) = args.remove("key") {
                    out.insert("anchor_key".into(), json!({"type":"string","value":key}));
                }
                move_key(&mut args, &mut out, "relationship", "relationship");
                move_key(&mut args, &mut out, "direction", "direction");
                out.insert(
                    "limit".into(),
                    args.remove("limit").unwrap_or_else(|| json!(20)),
                );
                if let Some(cursor) = decode_cursor(&mut args).map_err(Ok)? {
                    out.insert("cursor".into(), cursor);
                }
                selected.flat(&mut out, true).map_err(Ok)?;
                legacy(self.legacy("graphit_ast_neighborhood", out, context).await)
                    .map(map_complete(opaque))
            }
            catalog::AST_REACH => {
                out.extend(catalog::reach_input(&mut args));
                selected.flat(&mut out, true).map_err(Ok)?;
                legacy(self.legacy("graphit_ast_reach", out, context).await)
            }
            catalog::KNOWLEDGE_SEARCH => {
                let mut search = Args::new();
                move_key(&mut args, &mut search, "query", "query");
                search.insert(
                    "mode".into(),
                    args.remove("mode").unwrap_or_else(|| json!("fts")),
                );
                move_key(&mut args, &mut search, "limit", "page_size");
                if let Some(cursor) = decode_cursor(&mut args).map_err(Ok)? {
                    search.insert("cursor".into(), cursor);
                }
                out.insert("search".into(), Value::Object(search));
                knowledge_source(selected, &mut out).map_err(Ok)?;
                legacy(self.legacy(knowledge_search::TOOL, out, context).await)
                    .map(map_complete(opaque))
            }
            catalog::KNOWLEDGE_GET => {
                let slug = match (take_str(&mut args, "slug"), args.remove("path")) {
                    (Some(slug), None) => slug,
                    (None, Some(path)) => crate::knowledge_id::calculate(
                        Some(json!({"path":path})),
                        self.0.policy.content,
                    )
                    .ok()
                    .and_then(|value| value["id"].as_str().map(str::to_owned))
                    .ok_or(Ok("invalid_path"))?,
                    _ => return Err(Ok("slug_or_path_required")),
                };
                out.insert("slug".into(), slug.into());
                out.insert("selectors".into(), lines_selectors(&mut args));
                knowledge_source(selected, &mut out).map_err(Ok)?;
                legacy(self.legacy(knowledge_source::TOOL, out, context).await)
            }
            catalog::KNOWLEDGE_LIST => {
                let limit = args.remove("limit");
                match take_str(&mut args, "view").as_deref() {
                    None | Some("heads") => {
                        let mut input = Args::new();
                        if let Some(limit) = limit {
                            input.insert("page_size".into(), limit);
                        }
                        if let Some(cursor) = decode_cursor(&mut args).map_err(Ok)? {
                            input.insert("cursor".into(), cursor);
                        }
                        let body =
                            json!({"selection":selected.selection().map_err(Ok)?,"input":input});
                        Ok(self.forward("knowledge_list", body, context).await)
                            .map(|result| opaque(result).into())
                    }
                    Some("lint") => {
                        let body =
                            json!({"selection":selected.selection().map_err(Ok)?,"input":{}});
                        Ok(self.forward("knowledge_lint", body, context).await.into())
                    }
                    Some("log") => {
                        let mut history = json!({"limit":limit.unwrap_or_else(|| json!(20))});
                        if let Some(cursor) = args.remove("cursor") {
                            history["cursor"] = cursor;
                        }
                        out.insert("history".into(), history);
                        selected.flat(&mut out, false).map_err(Ok)?;
                        legacy(self.legacy(knowledge_log::TOOL, out, context).await)
                    }
                    Some(_) => Err(Ok("invalid_view")),
                }
            }
            catalog::MEMORY_SEARCH
            | catalog::MEMORY_GET
            | catalog::MEMORY_SAVE
            | catalog::MEMORY_DELETE => {
                let user = take_str(&mut args, "scope").as_deref() == Some("user");
                let (operation, input) = catalog::memory_input(entry.name, args);
                let mut body = json!({"input":input});
                if user {
                    if !matches!(selected, Selected::Default) {
                        return Err(Ok("user_scope_has_no_project"));
                    }
                    body["scope"] = json!("user");
                } else {
                    body["selection"] = selected.selection().map_err(Ok)?;
                }
                Ok(self.forward(operation, body, context).await.into())
            }
            catalog::ANSWER_SEARCH
            | catalog::ANSWER_GET
            | catalog::ANSWER_SAVE
            | catalog::ANSWER_DELETE
            | catalog::ANSWER_SHARE => {
                let (operation, scope, input) =
                    catalog::answer_input(entry.name, args, "user").map_err(Ok)?;
                let body = json!({
                    "scope": scope,
                    "selection": selected.selection().map_err(Ok)?,
                    "input": input,
                });
                Ok(self.forward(operation, body, context).await.into())
            }
            catalog::DREAM_APPLY => {
                let body = json!({
                    "selection": selected.selection().map_err(Ok)?,
                    "input": {"actions": args.remove("actions").unwrap_or_else(|| json!([]))},
                });
                Ok(self
                    .forward("memory_dream_apply", body, context)
                    .await
                    .into())
            }
            catalog::TASK_FIND | catalog::TASK_GET | catalog::TASK_SAVE | catalog::TASK_NOTE => {
                let operation = entry.name.strip_prefix("task_").expect("task entry");
                let selection = selected.selection().map_err(Ok)?;
                Ok(self
                    .call_task(operation, selection, args, context)
                    .await
                    .into())
            }
            catalog::HUB_SEARCH => {
                let limit = args.remove("limit").unwrap_or_else(|| json!(20));
                if args.remove("remote") == Some(Value::Bool(true)) {
                    out.insert("transport".into(), json!("broker"));
                    self.provider(&mut args, &mut out);
                    out.insert("limit".into(), limit);
                    move_key(&mut args, &mut out, "cursor", "cursor");
                    let name = if args.contains_key("producer") {
                        move_key(&mut args, &mut out, "producer", "producer");
                        move_key(&mut args, &mut out, "type", "artifact_type");
                        move_key(&mut args, &mut out, "id", "id");
                        remote_hub_catalog::SEARCH_TOOL
                    } else {
                        move_key(&mut args, &mut out, "query", "name_prefix");
                        remote_hub_catalog::TOOL
                    };
                    legacy(self.legacy(name, out, context).await)
                } else {
                    out.insert("global".into(), Value::Bool(false));
                    move_key(&mut args, &mut out, "type", "artifact_type");
                    move_key(&mut args, &mut out, "id", "id");
                    out.insert("limit".into(), limit);
                    if let Some(Value::String(cursor)) = args.remove("cursor") {
                        let offset: u64 = cursor.parse().map_err(|_| Ok("invalid_cursor"))?;
                        out.insert("offset".into(), offset.into());
                    }
                    selected.flat(&mut out, false).map_err(Ok)?;
                    legacy(self.legacy("graphit_hub_list", out, context).await)
                }
            }
            catalog::HUB_READ => {
                move_key(&mut args, &mut out, "type", "artifact_type");
                move_key(&mut args, &mut out, "id", "id");
                move_key(&mut args, &mut out, "version", "version");
                out.insert("global".into(), Value::Bool(false));
                selected.flat(&mut out, false).map_err(Ok)?;
                if args.contains_key("path") {
                    move_key(&mut args, &mut out, "path", "path");
                    let body = json!({"installed":out});
                    let Value::Object(body) = body else {
                        unreachable!("object literal")
                    };
                    legacy(self.legacy("graphit_hub_content", body, context).await)
                } else {
                    out.insert("limit".into(), json!(1));
                    legacy(self.legacy("graphit_hub_list", out, context).await)
                }
            }
            catalog::HUB_INSTALL => {
                let action = take_str(&mut args, "action");
                if action.as_deref() == Some("remove") {
                    move_key(&mut args, &mut out, "type", "artifact_type");
                    move_key(&mut args, &mut out, "id", "id");
                    move_key(&mut args, &mut out, "version", "version");
                    out.insert("scope".into(), json!("project"));
                    selected.flat(&mut out, false).map_err(Ok)?;
                    return legacy(self.legacy("graphit_hub_remove", out, context).await);
                }
                let name = match action.as_deref() {
                    Some("install") => "graphit_hub_install",
                    Some("update") => "graphit_hub_update",
                    _ => return Err(Ok("invalid_action")),
                };
                let mut remote = Args::new();
                remote.insert("transport".into(), json!("broker"));
                self.provider(&mut args, &mut remote);
                move_key(&mut args, &mut remote, "producer", "producer");
                move_key(&mut args, &mut remote, "type", "artifact_type");
                move_key(&mut args, &mut remote, "id", "id");
                remote.insert(
                    "version".into(),
                    args.remove("version").unwrap_or_else(|| json!("latest")),
                );
                remote.insert("exact".into(), Value::Bool(false));
                out.insert("selection".into(), Value::Object(remote));
                out.insert("global".into(), Value::Bool(false));
                selected.flat(&mut out, false).map_err(Ok)?;
                legacy(self.legacy(name, out, context).await)
            }
            catalog::PROJECTS => {
                // The session's project (an MCP client's launch checkout) is the current one;
                // without it, the daemon's own selection is.
                if let Selected::Local { dir, .. } = selected {
                    args.insert("current_dir".into(), dir.clone());
                }
                legacy(self.legacy(projects::ITEMS, args, context).await)
            }
            catalog::MESH | catalog::MESH_SAVE | catalog::MESH_DELETE => {
                let body = json!({"selection":selected.selection().map_err(Ok)?,"input":args});
                Ok(opaque(
                    self.forward(catalog::mesh_operation(entry.name), body, context)
                        .await,
                )
                .into())
            }
            catalog::REFERENCES => {
                let (operation, input) = catalog::references_input(args).map_err(Ok)?;
                let body = json!({"selection":selected.selection().map_err(Ok)?,"input":input});
                Ok(opaque(self.forward(operation, body, context).await).into())
            }
            catalog::MODULE_SKILL => legacy(self.legacy(&self.0.module_skill, args, context).await),
            _ => Err(Err(ErrorData::new(
                ErrorCode::METHOD_NOT_FOUND,
                "unknown tool",
                None,
            ))),
        }
    }

    pub(super) async fn call_task(
        &self,
        operation: &str,
        selection: Value,
        input: Args,
        context: McpRequestContext<RoleServer>,
    ) -> CallToolResult {
        let Some(parts) = context.extensions.get::<Parts>() else {
            return invalid("credential_required");
        };
        self.call_task_with(operation, selection, input, &parts.headers, context.ct)
            .await
    }
    /// [`Self::call_task`] with the request's headers and cancellation.
    pub(super) async fn call_task_with(
        &self,
        operation: &str,
        selection: Value,
        input: Args,
        headers: &axum::http::HeaderMap,
        cancelled: CancellationToken,
    ) -> CallToolResult {
        let Some(tasks) = &self.0.tasks else {
            return invalid("task_unavailable");
        };
        let origin = headers
            .get("x-graphit-auth-origin")
            .and_then(|origin| origin.to_str().ok());
        if !matches!(origin, Some("runtime" | "local")) {
            return invalid("native_credential_required");
        }
        let arguments = match serde_json::from_value(json!({"selection":selection,"input":input})) {
            Ok(arguments) => arguments,
            Err(_) => return invalid("invalid_arguments"),
        };
        tasks
            .call_operation(operation, arguments, headers, cancelled)
            .await
    }
}

pub(super) fn knowledge_source(selected: &Selected, out: &mut Args) -> Result<(), &'static str> {
    if let Selected::Context(context) = selected {
        let (id, version) = context.rsplit_once('@').expect("resolved context");
        out.insert(
            "source".into(),
            json!({"kind":"imported_knowledge","artifact":{"id":id,"version":version}}),
        );
        return Ok(());
    }
    selected.flat(out, false)
}

fn move_key(from: &mut Args, to: &mut Args, key: &str, renamed: &str) {
    if let Some(value) = from.remove(key) {
        to.insert(renamed.into(), value);
    }
}

fn map_complete(
    map: fn(CallToolResult) -> CallToolResult,
) -> impl FnOnce(CallToolResponse) -> CallToolResponse {
    move |response| match response {
        CallToolResponse::Complete(result) => map(result).into(),
        other => other,
    }
}
