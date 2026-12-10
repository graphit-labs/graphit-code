//! Catalogue calls from Broker users over web MCP. Each module runs through its Broker-mode
//! path, the same one the web UI uses under Broker sign-in: the Broker decides the project and
//! module on every call. Nothing here grants access by itself.
use super::*;
use crate::agent_catalog as catalog;
use axum::response::IntoResponse;
use serde_json::Map;

/// Why a tool is not offered to Broker callers, in words. `None` means it is offered.
pub(super) fn unavailable(tool: &str) -> Option<&'static str> {
    Some(match tool {
        catalog::GIT => {
            "git reads the server's local checkout and history; it is offered to agents running on that machine only"
        }
        catalog::MESH_SAVE | catalog::MESH_DELETE => {
            "mesh declarations live in a checkout; agents working in that checkout record them, and the Broker receives them when its project is indexed"
        }
        catalog::HUB_INSTALL => {
            "hub_install changes the server's project files; a Hub administrator installs artifacts in the web UI"
        }
        _ => return None,
    })
}

type Args = Map<String, Value>;

impl SourceServer {
    pub(super) async fn call_broker(
        &self,
        tool: &str,
        args: Args,
        caller: &mcp_oauth::BrokerCaller,
        cancelled: tokio_util::sync::CancellationToken,
    ) -> CallToolResult {
        let failure = |code: &str| crate::mcp_output::error(code, code.replace('_', " "));
        if let Some(reason) = unavailable(tool) {
            return crate::mcp_output::error("unavailable_for_web_agents", reason);
        }
        // The Broker resource that verified this caller, even if the provider changed since.
        let oauth = &caller.oauth;
        let principal = match oauth.principal(self.0.auth.issuer(), caller) {
            Ok(principal) => principal,
            Err(_) => return failure("broker_identity_denied"),
        };
        let cancel = Cancellation::default();
        let deadline = Instant::now() + self.0.policy.timeout;
        let Ok(original) = RequestContext::new(self.0.policy.content, &cancel, deadline) else {
            return failure("request_cancelled_or_expired");
        };
        if tool == catalog::SEARCH {
            let work = Box::pin(self.broker_search(args, &principal, oauth.backend(), &original));
            return tokio::select! {
                result = work => match result {
                    Ok(value) => crate::mcp_output::typed(value),
                    Err(value) => crate::mcp_output::typed_error(value),
                },
                () = cancelled.cancelled() => failure("request_cancelled"),
                () = self.0.stop.cancelled() => failure("service_stopped"),
            };
        }
        let work =
            Box::pin(self.broker_response(tool, args, &principal, oauth.backend(), &original));
        let response = tokio::select! {
            result = work => match result {
                Ok(response) => response,
                Err(code) => return failure(code),
            },
            () = cancelled.cancelled() => return failure("request_cancelled"),
            () = self.0.stop.cancelled() => return failure("service_stopped"),
        };
        let status = response.status();
        let Ok(bytes) =
            axum::body::to_bytes(response.into_body(), self.0.policy.content.max_output_bytes)
                .await
        else {
            return failure("result_limit");
        };
        let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
            // AST errors are plain text: keep their wording under the status as the code.
            return match std::str::from_utf8(&bytes) {
                Ok(text) if !status.is_success() => crate::mcp_output::error(
                    &status
                        .canonical_reason()
                        .unwrap_or("request_failed")
                        .to_ascii_lowercase()
                        .replace(' ', "_"),
                    text,
                ),
                _ => failure("invalid_response"),
            };
        };
        if status.is_success() {
            crate::mcp_output::typed(value)
        } else {
            crate::mcp_output::typed_error(value)
        }
    }

    /// The local project a `project` selector names, or the current one.
    fn broker_project(
        &self,
        args: &mut Args,
    ) -> Result<
        (
            graphit_core::project_paths::ProjectPaths,
            graphit_core::project_identity::ProjectId,
            graphit_core::version_context::VersionContext,
        ),
        &'static str,
    > {
        let snapshot = self
            .0
            .live_projects
            .snapshot()
            .map_err(|_| "project_unavailable")?;
        catalog::local_project(&snapshot, args.remove("project")).cloned()
    }

    pub(super) async fn broker_response(
        &self,
        tool: &str,
        mut args: Args,
        principal: &graphit_auth::Principal,
        backend: &graphit_auth::broker::project_access::BrokerProjectAccess,
        original: &RequestContext<'_>,
    ) -> Result<axum::response::Response, &'static str> {
        let json = |value: Value| axum::Json(value).into_response();
        if tool == catalog::MODULE_SKILL {
            return Box::pin(module_skill::call_broker(
                self, args, principal, backend, original,
            ))
            .await
            .map(json);
        }
        if let Some(operation) = ast_operation(tool, &mut args) {
            let (paths, _, version) = self.broker_project(&mut args)?;
            let selection =
                json!({"project_dir": paths.root(), "project_version": version.version()});
            let body = ast_body(tool, args, selection)?;
            let bytes = serde_json::to_vec(&body).map_err(|_| "invalid_arguments")?;
            return Ok(Box::pin(self.graph_server().read_broker(
                bytes.into(),
                operation,
                principal,
                backend,
                self,
                original,
            ))
            .await);
        }
        if matches!(tool, catalog::HUB_SEARCH | catalog::HUB_READ) {
            if args.get("remote") == Some(&Value::Bool(true)) {
                return Err("remote_hub_search_uses_the_web_ui_catalogue");
            }
            let (_, id, version) = self.broker_project(&mut args)?;
            let scope =
                json!({"kind":"project","project_id":id,"project_version":version.version()});
            let (body, list) = hub_body(tool, args, scope)?;
            let bytes = serde_json::to_vec(&body).map_err(|_| "invalid_arguments")?;
            let query = web_file_reads::inputs::Query::decode(&bytes, list)
                .map_err(|_| "invalid_arguments")?;
            return Box::pin(self.web_file_read(principal, backend, original, query))
                .await
                .map_err(|error| match error.kind() {
                    io::ErrorKind::PermissionDenied => "authentication_or_permission_denied",
                    io::ErrorKind::NotFound => "not_found",
                    _ => "hub_read_failed",
                })
                .and_then(|bytes| serde_json::from_slice(&bytes).map_err(|_| "invalid_response"))
                .map(json);
        }
        let tasks = self
            .task_server()
            .map_err(|_| "record_service_unavailable")?;
        Ok(
            match Box::pin(tasks.broker_tool(tool, args, principal, backend, original)).await {
                Ok(output) => output.into_response(),
                Err(error) => error.into_response(),
            },
        )
    }
}

fn take(args: &mut Args, from: &str, out: &mut Args, to: &str) {
    if let Some(value) = args.remove(from) {
        out.insert(to.into(), value);
    }
}

fn ast_operation(tool: &str, args: &mut Args) -> Option<crate::graph_server::BrowserOperation> {
    use crate::graph_server::BrowserOperation as Op;
    Some(match tool {
        catalog::AST_SEARCH => Op::Search,
        catalog::AST_SOURCE => Op::Source,
        catalog::AST_QUERY => Op::Query,
        catalog::AST_NEIGHBORHOOD => Op::Neighborhood,
        catalog::AST_REACH => Op::Reach,
        catalog::AST_SCHEMA if args.get("sample") == Some(&Value::Bool(true)) => Op::Sample,
        catalog::AST_SCHEMA => Op::Schema,
        _ => return None,
    })
}

/// The web UI's AST request body for one catalogue call.
fn ast_body(tool: &str, mut args: Args, selection: Value) -> Result<Value, &'static str> {
    let mut out = Args::new();
    Ok(match tool {
        catalog::AST_SEARCH => {
            take(&mut args, "query", &mut out, "query");
            take(&mut args, "mode", &mut out, "mode");
            take(&mut args, "limit", &mut out, "k");
            json!({"selection": selection, "search": out})
        }
        catalog::AST_SOURCE => {
            take(&mut args, "path", &mut out, "path");
            take(&mut args, "entity", &mut out, "entity");
            take(&mut args, "pattern", &mut out, "pattern");
            if let Some(lines) = args.remove("lines") {
                if let Some(start) = lines.get("start") {
                    out.insert("start_line".into(), start.clone());
                }
                if let Some(end) = lines.get("end") {
                    out.insert("end_line".into(), end.clone());
                }
            }
            json!({"selection": selection, "source": out})
        }
        catalog::AST_QUERY => {
            take(&mut args, "cypher", &mut out, "query");
            take(&mut args, "params", &mut out, "parameters");
            json!({"selection": selection, "query": out})
        }
        catalog::AST_NEIGHBORHOOD => {
            take(&mut args, "label", &mut out, "anchor_label");
            if let Some(key) = args.remove("key") {
                out.insert("anchor_key".into(), json!({"type":"string","value":key}));
            }
            take(&mut args, "relationship", &mut out, "relationship");
            take(&mut args, "direction", &mut out, "direction");
            out.insert(
                "limit".into(),
                args.remove("limit").unwrap_or_else(|| json!(20)),
            );
            if let Some(cursor) = catalog::decode_cursor(args.remove("cursor"))? {
                out.insert("cursor".into(), cursor);
            }
            json!({"selection": selection, "neighborhood": out})
        }
        catalog::AST_REACH => {
            json!({"selection": selection, "reach": catalog::reach_input(&mut args)})
        }
        _ => json!({"selection": selection}),
    })
}

/// The web UI's Hub file request for `hub_search` (installed list) and `hub_read`.
fn hub_body(tool: &str, mut args: Args, scope: Value) -> Result<(Value, bool), &'static str> {
    let mut out = Args::new();
    out.insert("scope".into(), scope);
    take(&mut args, "type", &mut out, "artifact_type");
    take(&mut args, "id", &mut out, "id");
    if tool == catalog::HUB_SEARCH {
        out.insert(
            "limit".into(),
            args.remove("limit").unwrap_or_else(|| json!(20)),
        );
        if let Some(Value::String(cursor)) = args.remove("cursor") {
            let offset: u64 = cursor.parse().map_err(|_| "invalid_cursor")?;
            out.insert("offset".into(), offset.into());
        }
        return Ok((Value::Object(out), true));
    }
    take(&mut args, "version", &mut out, "version");
    match args.remove("path") {
        Some(path) => {
            out.insert("path".into(), path);
            Ok((json!({ "installed": out }), false))
        }
        None => {
            out.insert("limit".into(), json!(1));
            Ok((Value::Object(out), true))
        }
    }
}
