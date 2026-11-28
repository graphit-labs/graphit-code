//! Root read tools delegate to the same authenticated Native record producers as CLI/UI.
use super::*;
use axum::extract::{Path, State as AxumState};
pub(super) const INDEX_STATUS: &str = "graphit_index_status";
pub(super) const INDEX_RUN: &str = "graphit_index_run";
pub(super) const LIST: &str = "graphit_knowledge_list";
pub(super) const TASK_REFERENCES: &str = "graphit_task_references";
pub(super) const KNOWLEDGE_REFERENCES: &str = "graphit_knowledge_references";
pub(super) const LINT: &str = "graphit_knowledge_lint";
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
        _ => return failure("unknown record tool"),
    };
    server
        .forward(
            operation,
            Value::Object(call.arguments.unwrap_or_default()),
            context,
        )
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
            response=crate::task_server::native_records::http(AxumState(tasks),Path(operation.to_owned()),parts.headers.clone(),bytes.into())=>response,
            ()=context.ct.cancelled()=>return failure("request cancelled"),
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
    #[tokio::test]
    async fn documented_public_schemas_match_registered_definitions() {
        let fixture =
            super::super::test_fixture::fixture(&[], Brand::default(), NativeBinding::Codex);
        let mut definitions = definitions();
        definitions.extend(super::super::projects::definitions());
        definitions.extend(
            crate::task_server::catalog::tools()
                .iter()
                .filter(|tool| tool.name == "graphit_task_session_cancel")
                .cloned(),
        );
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/reference/mcp-input-schemas.json");
        let snapshot: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        for tool in definitions
            .into_iter()
            .map(crate::mcp_output::decorate_tool)
        {
            let documented = snapshot["tools"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["name"] == tool.name.as_ref())
                .unwrap_or_else(|| panic!("missing documented tool {}", tool.name));
            assert_eq!(
                *documented,
                serde_json::to_value(&tool).unwrap(),
                "{}",
                tool.name
            );
            // Root get_tool applies the same formatting contract. Task tools are
            // attached separately in the execution test below.
            if tool.name != "graphit_task_session_cancel"
                && ![
                    LIST,
                    LINT,
                    TASK_REFERENCES,
                    KNOWLEDGE_REFERENCES,
                    INDEX_STATUS,
                    INDEX_RUN,
                ]
                .contains(&tool.name.as_ref())
            {
                assert_eq!(
                    fixture.server.get_tool(&tool.name).unwrap().input_schema,
                    tool.input_schema
                );
            }
        }
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn root_and_stdio_announce_and_execute_actual_record_operations() {
        let mut source = super::super::test_fixture::fixture(
            &[
                Permission::Read(Module::Task),
                Permission::Read(Module::Knowledge),
                Permission::Read(Module::Ast),
                Permission::WriteTask,
                Permission::WriteOwnTask,
                Permission::CoordinateTask,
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
            let snapshot = json!({"description":"Rust Root MCP input catalogue captured from the actual authenticated SourceProxy tools/list using the Codex binding. Availability varies by transport, modules, permissions, platform and running version. Role/Live catalogues are separate.","tools":tools});
            std::fs::write(
                path,
                serde_json::to_string_pretty(&snapshot).unwrap() + "\n",
            )
            .unwrap();
        }

        for tool in [
            LIST,
            LINT,
            TASK_REFERENCES,
            KNOWLEDGE_REFERENCES,
            INDEX_STATUS,
            INDEX_RUN,
        ] {
            assert!(tools.iter().any(|v| v.name == tool));
            assert!(source.server.get_tool(tool).is_some());
        }
        async fn call(
            client: &rmcp::service::RunningService<rmcp::RoleClient, ()>,
            name: &str,
            input: Value,
        ) -> CallToolResult {
            client
                .peer()
                .call_tool(
                    CallToolRequestParams::new(name.to_owned()).with_arguments(
                        json!({"input":input,"ai_optimized":false})
                            .as_object()
                            .unwrap()
                            .clone(),
                    ),
                )
                .await
                .unwrap()
        }
        let session=call(&client,"graphit_task_session_create",json!({"idempotency_key":"root-records","title":"Root fixture","description":"Real dispatch","strategy":"Use actual admission"})).await;
        assert_ne!(session.is_error, Some(true), "{session:?}");
        let id = session.structured_content.as_ref().unwrap()["result"]["id"].clone();
        for (name, input) in [
            (LIST, json!({})),
            (LINT, json!({})),
            (
                TASK_REFERENCES,
                json!({"focus":{"session":id},"page_size":1}),
            ),
            (
                KNOWLEDGE_REFERENCES,
                json!({"outgoing":"absent-document","page_size":1}),
            ),
            (INDEX_STATUS, json!({})),
        ] {
            let result = call(&client, name, input).await;
            assert_ne!(result.is_error, Some(true), "{name}: {result:?}");
            assert!(result.structured_content.is_some());
        }
        let request = call(&client, INDEX_RUN, json!({})).await;
        assert_eq!(request.is_error, Some(true));
        assert!(
            request
                .structured_content
                .as_ref()
                .unwrap()
                .to_string()
                .contains("supervisor_unavailable")
        );
        client.cancel().await.unwrap();
        served_proxy.await.unwrap().unwrap();
        proxy.shutdown().await.unwrap();
        source.server.shutdown().await.unwrap();
        serving.await.unwrap().unwrap();
    }
}
