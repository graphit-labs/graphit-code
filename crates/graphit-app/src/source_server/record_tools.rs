//! Root read tools delegate to the same authenticated Native record producers as CLI/UI.
use super::*;
use axum::extract::{Path, State as AxumState};
pub(super) const INDEX_STATUS: &str = "graphit_index_status";
pub(super) const INDEX_RUN: &str = "graphit_index_run";
pub(super) const LIST: &str = "graphit_knowledge_list";
pub(super) const TASK_REFERENCES: &str = "graphit_task_references";
pub(super) const KNOWLEDGE_REFERENCES: &str = "graphit_knowledge_references";
pub(super) const LINT: &str = "graphit_knowledge_lint";
pub(super) const ANSWER_REFINE: &str = "graphit_answer_refine";
pub(super) async fn call(
    server: &SourceServer,
    call: CallToolRequestParams,
    context: McpRequestContext<RoleServer>,
) -> CallToolResult {
    let operation = match call.name.as_ref() {
        INDEX_STATUS => "index_status",
        INDEX_RUN => "index_run",
        LIST => "knowledge_list",
        LINT => "knowledge_lint",
        TASK_REFERENCES => "task_references",
        KNOWLEDGE_REFERENCES => "knowledge_references",
        ANSWER_REFINE => "answer_refine",
        _ => return failure("unknown record tool"),
    };
    let mut arguments = call.arguments.unwrap_or_default();
    if let Some(project) = arguments.remove("project") {
        let selection = match project
            .as_str()
            .map(|project| server.project_selection(project))
        {
            Some(Ok(selection)) => selection,
            Some(Err(code)) => return failure(code),
            None => return failure("invalid_project"),
        };
        arguments.insert("selection".into(), selection);
    }
    server
        .forward(operation, Value::Object(arguments), context)
        .await
}

impl SourceServer {
    /// Run one native record operation (the `/api/records/native/{operation}` producer).
    pub(super) async fn forward(
        &self,
        operation: &str,
        body: Value,
        context: McpRequestContext<RoleServer>,
    ) -> CallToolResult {
        let Some(parts) = context.extensions.get::<Parts>() else {
            return failure("native credentials required");
        };
        self.forward_with(operation, body, &parts.headers, &context.ct)
            .await
    }
    /// [`Self::forward`] with the request's headers and cancellation.
    pub(super) async fn forward_with(
        &self,
        operation: &str,
        body: Value,
        headers: &axum::http::HeaderMap,
        cancelled: &CancellationToken,
    ) -> CallToolResult {
        let tasks = match self.task_server() {
            Ok(value) => value,
            Err(_) => return failure("record service unavailable"),
        };
        let bytes = match serde_json::to_vec(&body) {
            Ok(value) => value,
            Err(_) => return failure("invalid arguments"),
        };
        if bytes.len() > self.0.policy.content.max_input_bytes {
            return failure("input limit");
        }
        let response = tokio::select! {
            response=crate::task_server::native_records::http(AxumState(tasks),Path(operation.to_owned()),headers.clone(),bytes.into())=>response,
            ()=cancelled.cancelled()=>return failure("request cancelled"),
            ()=self.0.stop.cancelled()=>return failure("service stopped"),
        };
        let status = response.status();
        let bytes = match axum::body::to_bytes(
            response.into_body(),
            self.0.policy.content.max_output_bytes,
        )
        .await
        {
            Ok(value) => value,
            Err(_) => return failure("result limit"),
        };
        let value = match serde_json::from_slice(&bytes) {
            Ok(value) => value,
            Err(_) => return failure("invalid record response"),
        };
        if status.is_success() {
            crate::mcp_output::typed(value)
        } else {
            crate::mcp_output::typed_error(value)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use graphit_auth::Permission;
    use graphit_core::{brand::Brand, module_settings::Module};
    use graphit_hub::NativeBinding;
    use rmcp::ServiceExt;

    /// Root serves exactly the catalogue over the stdio proxy; `/admin/mcp` keeps CLI-only
    /// operations. `GRAPHIT_UPDATE_MCP_SCHEMAS=1` regenerates the documented schemas.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn root_serves_the_catalogue_and_admin_the_cli_operations() {
        let mut source = super::super::test_fixture::fixture(
            &[
                Permission::Read(Module::Task),
                Permission::Read(Module::Knowledge),
                Permission::Read(Module::Ast),
                Permission::Read(Module::Memory),
                Permission::Read(Module::Hub),
                Permission::WriteTask,
                Permission::WriteOwnTask,
                Permission::CoordinateTask,
                Permission::WriteMemory,
                Permission::ReadUser,
                Permission::MutateUser,
                Permission::Read(Module::Answer),
                Permission::MutateModule(Module::Answer),
                Permission::Configure,
            ],
            Brand::default(),
            NativeBinding::Codex,
        );
        let policy = crate::foreground_tasks::task_policy(
            &source.server.0.policy.native_install.hub,
            NativeBinding::Codex,
        )
        .unwrap();
        source.server.attach_tasks(policy).unwrap();
        let cancel = Cancellation::default();
        let original = RequestContext::new(
            source.server.0.policy.content,
            &cancel,
            Instant::now() + Duration::from_secs(90),
        )
        .unwrap();
        let socket = graphit_core::tcp_listener::reserve(
            graphit_core::tcp_listener::Options {
                address: std::net::Ipv4Addr::LOCALHOST.into(),
                ports: graphit_core::tcp_listener::PortSelection::Ephemeral,
                timeout: Duration::from_secs(5),
            },
            &cancel,
        )
        .unwrap();
        graphit_daemon::source_discovery::publish_discovery(
            &source.server.0.auth,
            &socket,
            source.server.0.policy.content.max_input_bytes,
            original.snapshot(),
        )
        .unwrap();
        let address = socket.address();
        let server = source.server.clone();
        let serving = tokio::spawn(async move { SourceServer::serve(&server, socket).await });
        let root = &source.projects[0].0;
        let proxy = crate::mcp_source::SourceProxy::new(
            source.paths.clone(),
            address,
            crate::source_server::test_http_client(),
            (
                source.server.0.policy.content,
                source.server.0.policy.timeout,
            ),
            Some((root.root(), Some("main"))),
            &original,
        )
        .await
        .unwrap();
        let (local, remote) = tokio::io::duplex(65536);
        let (read, write) = tokio::io::split(remote);
        let owner = proxy.clone();
        let served_proxy = tokio::spawn(async move { owner.serve_stream(read, write).await });
        let client = ().serve(local).await.unwrap();
        let tools = client.peer().list_all_tools().await.unwrap();
        if std::env::var_os("GRAPHIT_UPDATE_MCP_SCHEMAS").is_some() {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../docs/reference/mcp-input-schemas.json");
            let catalogue: Vec<_> =
                crate::agent_catalog::surface(crate::agent_catalog::Surface::Root)
                    .map(|entry| entry.tool(&Brand::default()))
                    .collect();
            let snapshot = json!({"description":"Root agent MCP catalogue (input schemas) from agent_catalog. Root serves entries whose module is enabled; Role and Live serve subsets. CLI-only operations live on the hidden /admin/mcp mount.","tools":catalogue});
            std::fs::write(
                path,
                serde_json::to_string_pretty(&snapshot).unwrap() + "\n",
            )
            .unwrap();
        }
        // Every module is enabled.
        let expected: Vec<String> =
            crate::agent_catalog::surface(crate::agent_catalog::Surface::Root)
                .map(|entry| format!("graphit_{}", entry.name))
                .collect();
        let announced: Vec<String> = tools.iter().map(|tool| tool.name.to_string()).collect();
        assert_eq!(announced, expected);
        async fn call(
            client: &rmcp::service::RunningService<rmcp::RoleClient, ()>,
            name: &str,
            input: Value,
        ) -> CallToolResult {
            client
                .peer()
                .call_tool(
                    CallToolRequestParams::new(name.to_owned())
                        .with_arguments(input.as_object().unwrap().clone()),
                )
                .await
                .unwrap()
        }
        let text = |result: &CallToolResult| result.content[0].as_text().unwrap().text.clone();
        let session = call(
            &client,
            "graphit_task_save",
            json!({"kind":"session","title":"Root fixture","description":"Real dispatch","strategy":"Use actual admission"}),
        )
        .await;
        assert_ne!(session.is_error, Some(true), "{session:?}");
        assert!(session.structured_content.is_none(), "TOON text only");
        let id = text(&session)
            .lines()
            .find_map(|line| line.trim().strip_prefix("id: "))
            .unwrap()
            .to_owned();
        for (name, input) in [
            ("graphit_knowledge_list", json!({})),
            ("graphit_knowledge_list", json!({"view":"lint"})),
            ("graphit_references", json!({"id":id,"kind":"session"})),
            (
                "graphit_references",
                json!({"id":"absent-document","kind":"knowledge"}),
            ),
            ("graphit_task_get", json!({"id":id})),
        ] {
            let result = call(&client, name, input).await;
            assert_ne!(result.is_error, Some(true), "{name}: {result:?}");
        }
        // Answers: the caller's own by default, shared into the project and back.
        let field = |result: &CallToolResult, key: &str| {
            text(result)
                .lines()
                .find_map(|line| {
                    line.trim()
                        .strip_prefix(&format!("{key}: "))
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| panic!("{key} in {}", text(result)))
        };
        let saved = call(
            &client,
            "graphit_answer_save",
            json!({"question":"Why does the fixture exist?","document":"It checks real dispatch."}),
        )
        .await;
        assert_ne!(saved.is_error, Some(true), "{saved:?}");
        let answer = field(&saved, "id");
        assert_eq!(field(&saved, "scope"), "user");
        let edited = call(
            &client,
            "graphit_answer_save",
            json!({"id":answer,"replacement":{"quote":{"text":"real"},"text":"actual"},"note":"wording"}),
        )
        .await;
        assert_eq!(field(&edited, "revision"), "2", "{edited:?}");
        let ambiguous = call(
            &client,
            "graphit_answer_save",
            json!({"id":answer,"replacement":{"quote":{"text":"t"},"text":"x"}}),
        )
        .await;
        assert!(
            text(&ambiguous).contains("quote_ambiguous"),
            "{}",
            text(&ambiguous)
        );
        let read = call(
            &client,
            "graphit_answer_get",
            json!({"id":answer,"thread":true}),
        )
        .await;
        assert!(
            text(&read).contains("It checks actual dispatch."),
            "{}",
            text(&read)
        );
        let found = call(&client, "graphit_answer_search", json!({"text":"dispatch"})).await;
        assert!(text(&found).contains(&answer), "{}", text(&found));
        let shared = call(
            &client,
            "graphit_answer_share",
            json!({"operation":"share","id":answer}),
        )
        .await;
        assert_eq!(field(&shared, "scope"), "project", "{shared:?}");
        let copy = field(&shared, "id");
        let shares = call(&client, "graphit_answer_share", json!({"operation":"list"})).await;
        assert!(text(&shares).contains(&copy), "{}", text(&shares));
        let project = call(&client, "graphit_answer_search", json!({"scope":"project"})).await;
        assert!(text(&project).contains(&copy), "{}", text(&project));
        let unshared = call(
            &client,
            "graphit_answer_share",
            json!({"operation":"unshare","id":copy}),
        )
        .await;
        assert_eq!(field(&unshared, "scope"), "user", "{unshared:?}");
        let deleted = call(&client, "graphit_answer_delete", json!({"id":answer})).await;
        assert_ne!(deleted.is_error, Some(true), "{deleted:?}");
        let gone = call(&client, "graphit_answer_get", json!({"id":answer})).await;
        assert!(text(&gone).contains("answer_not_found"), "{}", text(&gone));
        let denied = call(&client, "graphit_task_get", json!({"id":"not-an-id"})).await;
        assert_eq!(denied.is_error, Some(true));
        assert!(text(&denied).contains("error:"), "{}", text(&denied));
        assert!(text(&denied).contains("code:"), "{}", text(&denied));
        // A published release is named `id@version` and read from its provider, never installed.
        let producer = source.projects[0].1.to_string();
        let published = json!({"provider":"absent","producer":producer});
        let unnamed = call(
            &client,
            "graphit_knowledge_list",
            json!({"project":"payments/docs","published":published}),
        )
        .await;
        assert_eq!(unnamed.is_error, Some(true));
        assert!(
            text(&unnamed).contains("published_needs_id_at_version"),
            "{}",
            text(&unnamed)
        );
        for name in ["graphit_ast_search", "graphit_knowledge_search"] {
            let unreachable = call(
                &client,
                name,
                json!({"query":"refund","project":"payments/docs@1.0.0","published":published}),
            )
            .await;
            assert_eq!(unreachable.is_error, Some(true), "{name}");
            assert!(
                text(&unreachable).contains("published_read_failed"),
                "{name}: {}",
                text(&unreachable)
            );
        }

        let admin = crate::ast_source::connect_admin(
            &source.paths,
            address,
            &crate::source_server::test_http_client(),
            &original,
            (),
        )
        .await
        .unwrap();
        let admin_tools = admin.peer().list_all_tools().await.unwrap();
        assert!(admin_tools.iter().any(|tool| tool.name == INDEX_STATUS));
        let status = call(&admin, INDEX_STATUS, json!({"input":{}})).await;
        assert_ne!(status.is_error, Some(true), "{status:?}");
        assert!(status.structured_content.is_some(), "admin delivers JSON");
        // `--project <id@version>` resolves like any catalogue `project` selector.
        let (_, id, version) = &source.projects[0];
        let project = format!("{id}@{}", version.version());
        let selected = call(&admin, INDEX_STATUS, json!({"input":{},"project":project})).await;
        assert_ne!(selected.is_error, Some(true), "{selected:?}");
        let unknown = call(&admin, INDEX_STATUS, json!({"input":{},"project":"absent"})).await;
        assert_eq!(unknown.is_error, Some(true), "{unknown:?}");
        let request = call(&admin, INDEX_RUN, json!({"input":{}})).await;
        assert_eq!(request.is_error, Some(true));
        assert!(
            request
                .structured_content
                .as_ref()
                .unwrap()
                .to_string()
                .contains("supervisor_unavailable")
        );
        admin.cancel().await.unwrap();
        client.cancel().await.unwrap();
        served_proxy.await.unwrap().unwrap();
        proxy.shutdown().await.unwrap();
        source.server.shutdown().await.unwrap();
        serving.await.unwrap().unwrap();
    }
}
