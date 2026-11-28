#![cfg(target_os = "linux")]
use super::*;
use graphit_auth::Permission;
use graphit_core::{
    brand::Brand,
    module_settings::Module,
    tcp_listener::{self, Options, PortSelection},
};
use rmcp::ServiceExt;

#[tokio::test]
async fn root_task_dispatch_preserves_real_permissions_and_rejects_role_origin() {
    let mut fixture = super::test_fixture::fixture(
        &[Permission::Read(Module::Task)],
        Brand::default(),
        NativeBinding::Codex,
    );
    let hub = graphit_hub::policy::HubResourcePolicy::resolve(
        &graphit_core::config::ConfigSnapshot::new(fixture.paths.brand(), []).unwrap(),
    )
    .unwrap();
    let policy = crate::foreground_tasks::task_policy(&hub, NativeBinding::Codex).unwrap();
    fixture.server.attach_tasks(policy).unwrap();
    let cancel = Cancellation::default();
    let original = hub.request_context(Instant::now(), &cancel).unwrap();
    let listener = tcp_listener::reserve(
        Options {
            address: std::net::Ipv4Addr::LOCALHOST.into(),
            ports: PortSelection::Ephemeral,
            timeout: Duration::from_secs(5),
        },
        &cancel,
    )
    .unwrap();
    let address = listener.address();
    let serving = fixture.server.clone();
    let served = tokio::spawn(async move { SourceServer::serve(&serving, listener).await });
    let http = crate::source_server::test_http_client();

    let headers = crate::ast_source::runtime_headers(&fixture.paths, &original)
        .await
        .unwrap();
    let connect = |headers| {
        rmcp::transport::StreamableHttpClientTransport::with_client(
            http.clone(),
            rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig::with_uri(
                format!("http://{address}/mcp"),
            )
            .custom_headers(headers),
        )
    };
    let client = ().serve(connect(headers.clone())).await.unwrap();
    // The agent catalogue delivers TOON; errors are `{error:{code,message}}`.
    let toon = |result: &rmcp::model::CallToolResult| -> Value {
        graphit_core::structured_output::decode_toon(&result.content[0].as_text().unwrap().text)
            .unwrap()
    };
    let tools = client.peer().list_all_tools().await.unwrap();
    for name in ["graphit_task_find", "graphit_task_save"] {
        assert!(tools.iter().any(|tool| tool.name == name), "{name}");
    }
    let query = json!({"limit":1});
    let read = client
        .peer()
        .call_tool(
            CallToolRequestParams::new("graphit_task_find")
                .with_arguments(query.as_object().unwrap().clone()),
        )
        .await
        .unwrap();
    assert_ne!(read.is_error, Some(true));
    assert!(toon(&read)["items"].as_array().is_some_and(Vec::is_empty));
    let body = json!({"kind":"session","title":"Denied","description":"ReadTask does not grant write","strategy":"Actual issuer policy"});
    let denied = client
        .peer()
        .call_tool(
            CallToolRequestParams::new("graphit_task_save")
                .with_arguments(body.as_object().unwrap().clone()),
        )
        .await
        .unwrap();
    assert_eq!(denied.is_error, Some(true));
    assert_eq!(
        toon(&denied)["error"]["code"],
        "authentication_or_permission_denied"
    );
    let header_map: reqwest::header::HeaderMap = headers.clone().into_iter().collect();
    let response = http
        .post(format!("http://{address}/api/tasks/native/save"))
        .headers(header_map)
        .json(&json!({"input":body}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::FORBIDDEN);
    let mut role_headers = headers;
    role_headers.insert(
        reqwest::header::HeaderName::from_static("x-graphit-auth-origin"),
        reqwest::header::HeaderValue::from_static("role"),
    );
    let role = ().serve(connect(role_headers)).await.unwrap();
    let denied = role
        .peer()
        .call_tool(
            CallToolRequestParams::new("graphit_task_find")
                .with_arguments(query.as_object().unwrap().clone()),
        )
        .await
        .unwrap();
    assert_eq!(denied.is_error, Some(true));
    assert_eq!(toon(&denied)["error"]["code"], "native_credential_required");
    role.cancel().await.unwrap();
    client.cancel().await.unwrap();
    fixture.server.shutdown().await.unwrap();
    served.await.unwrap().unwrap();
}
