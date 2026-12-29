//! Web MCP callers (Claude web, ChatGPT) signed in through the Broker use catalogue tools
//! through the web UI's Broker-mode path: a project the Broker grants answers, one it
//! denies does not.
use super::*;
use crate::task_server::{
    browser::user_memory_fixture as native, tests::fixture_with_user_permissions,
};
use graphit_auth::{Permission, broker::BrokerPolicy};
use graphit_core::module_settings::Module;
use graphit_hub::policy::RequestContext;

fn token(f: &Fixture) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let token = f.issuer.jwt(
        json!({"iss":f.issuer.origin,"sub":"web-mcp-user","aud":native::RESOURCE,
        "client_id":"claude-web","jti":"web-mcp","token_use":"access","iat":now,"exp":now+600}),
    );
    // The Broker answers project decisions only for tokens it issued.
    f.issuer.issued.lock().unwrap().push(token.clone());
    token
}

fn verifier(f: &Fixture, revision: u64) -> BrokerVerifier {
    BrokerVerifier::new(
        BrokerPolicy {
            endpoint: &f.issuer.origin,
            mcp_resource: Some(native::RESOURCE),
            provider_revision: revision,
            network: ClientPolicy {
                origin: &f.issuer.origin,
                allow_loopback_http: true,
                proxy: None,
                additional_roots: &[],
            },
        },
        NetworkLimits {
            url_bytes: 8192,
            request_body_bytes: 8192,
            response_body_bytes: 32768,
            max_in_flight: 8,
            header_bytes: 16384,
            header_count: 32,
            max_idle_per_host: 2,
            idle_timeout: Duration::from_secs(30),
            max_certificates: 2,
            max_certificate_bytes: 8192,
        },
        VerifierLimits {
            token_bytes: 4096,
            json: JsonLimits {
                bytes: 32768,
                nodes: 256,
                depth: 16,
                scalar_bytes: 8192,
                collection_entries: 64,
            },
            max_keys: 8,
            metadata_ttl: Duration::from_secs(60),
            key_ttl: Duration::from_secs(60),
            unknown_key_cooldown: Duration::from_secs(1),
        },
    )
    .unwrap()
}

async fn call(
    server: &crate::task_server::TaskServer,
    principal: &graphit_auth::Principal,
    backend: &graphit_auth::broker::project_access::BrokerProjectAccess,
    tool: &str,
    args: Value,
) -> Result<Value, StatusCode> {
    let cancel = Cancellation::default();
    let original = RequestContext::new(
        server.browser_policy().0,
        &cancel,
        Instant::now() + Duration::from_secs(30),
    )
    .unwrap();
    let Value::Object(args) = args else {
        panic!("object arguments")
    };
    let response = match server
        .broker_tool(tool, args, principal, backend, &original)
        .await
    {
        Ok(output) => output.into_response(),
        Err(error) => error.into_response(),
    };
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    if status.is_success() {
        Ok(serde_json::from_slice(&bytes).unwrap())
    } else {
        Err(status)
    }
}

#[tokio::test]
async fn a_broker_mcp_caller_reads_and_writes_granted_projects_only() {
    let (_temp, server, raw) = fixture_with_user_permissions(
        &[
            Permission::ManageAuthProfiles,
            Permission::Read(Module::Memory),
            Permission::WriteMemory,
        ],
        &[],
        Some(&[Permission::Read(Module::Memory), Permission::WriteMemory]),
    );
    let f = Fixture::with_tasks(policy(), Some((server, raw))).await;
    let (server, raw) = f.tasks.as_ref().unwrap();
    let revision = native::provider(server, raw, &f.issuer.origin);
    let verifier = verifier(&f, revision);
    let cancel = Cancellation::default();
    let original = RequestContext::new(
        server.browser_policy().0,
        &cancel,
        Instant::now() + Duration::from_secs(30),
    )
    .unwrap();
    let identity = verifier
        .verify(&token(&f), BrokerRequestContext::new(original.snapshot()))
        .await
        .unwrap();
    let principal = server
        .issuer()
        .incoming_principal(identity, &verifier, "broker")
        .unwrap();
    let backend = task::backend(&format!("{}/v1/project/access/authorize", f.issuer.origin));
    f.issuer.project_grant.store(true, Ordering::Release);
    f.issuer.project_write_grant.store(true, Ordering::Release);

    // Granted project: a write, then reads that see it.
    let saved = call(
        server,
        &principal,
        &backend,
        "memory_save",
        json!({"title":"Web MCP fact","body":"Written by a web agent","classification":"fact"}),
    )
    .await
    .expect("granted write");
    let id = saved["id"].clone();
    assert!(id.is_string(), "{saved}");
    let listed = call(server, &principal, &backend, "memory_search", json!({}))
        .await
        .expect("granted read");
    assert!(listed.to_string().contains("Web MCP fact"), "{listed}");
    let got = call(server, &principal, &backend, "memory_get", json!({"id":id}))
        .await
        .expect("granted get");
    assert!(got.to_string().contains("Written by a web agent"));
    let projects = call(server, &principal, &backend, "projects", json!({}))
        .await
        .expect("projects");
    let project_id = projects["current"]["project_id"].clone();
    assert!(project_id.is_string(), "{projects}");

    // Task writes and reads, decided by the Broker's Task decision.
    let session = call(
        server,
        &principal,
        &backend,
        "task_save",
        json!({"kind":"session","title":"Web MCP session","description":"From a web agent","strategy":"native"}),
    )
    .await
    .expect("granted task write");
    let session_id = session["id"].clone();
    assert!(session_id.is_string(), "{session}");
    let task = call(
        server,
        &principal,
        &backend,
        "task_save",
        json!({"kind":"task","session_id":session_id,"title":"Web MCP task","description":"A step"}),
    )
    .await
    .expect("granted task write");
    call(
        server,
        &principal,
        &backend,
        "task_note",
        json!({"id":task["id"],"body":"Progress from a web agent"}),
    )
    .await
    .expect("granted task note");
    let found = call(server, &principal, &backend, "task_find", json!({}))
        .await
        .expect("granted task read");
    assert!(found.to_string().contains("Web MCP task"), "{found}");

    // The Broker denies the project: it is left out of the list, and reads and writes of it are
    // refused.
    f.issuer.denied_projects.lock().unwrap().push(project_id);
    for (tool, args) in [
        ("memory_search", json!({})),
        ("memory_get", json!({"id":saved["id"]})),
        (
            "memory_save",
            json!({"title":"Denied","body":"x","classification":"fact"}),
        ),
    ] {
        let refused = call(server, &principal, &backend, tool, args).await;
        assert!(refused.is_err(), "{tool}: {refused:?}");
    }
    let listed = call(server, &principal, &backend, "projects", json!({}))
        .await
        .expect("an empty project list");
    assert_eq!(listed, json!({"contexts":[],"current":null,"projects":[]}));
    // An unknown project and a tool outside the Broker set are refused too.
    assert!(
        call(
            server,
            &principal,
            &backend,
            "memory_search",
            json!({"project":"other"})
        )
        .await
        .is_err()
    );
    assert!(
        call(server, &principal, &backend, "hub_install", json!({}))
            .await
            .is_err()
    );
}
