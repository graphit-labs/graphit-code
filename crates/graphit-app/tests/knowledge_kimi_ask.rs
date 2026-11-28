#![cfg(target_os = "linux")]
//! Kimi native REST/WS Ask through the real Graphit CLI, HTTP and STDIO ingress.
use crate::agent_fixture;
use crate::knowledge_ask_server as fixture_support;
use crate::knowledge_cli_daemon as cli_daemon;
use graphit_app::source_server::SourceServer;
use graphit_auth::{
    Permission, ProjectRecordAuthority, ProjectSelection, ProjectWriteOperation, ScopeInput,
};
use graphit_core::{
    artifact_store::PublicationScope, brand::Brand, file_io::SnapshotContext,
    file_lock::Cancellation, module_settings::Module,
};
use graphit_data::{knowledge_document_projection as h, knowledge_index::*};
use graphit_hub::{NativeBinding, native::ContentLimits, policy::RequestContext};
use std::{
    ffi::OsString,
    io,
    num::NonZeroUsize,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn n(value: usize) -> NonZeroUsize {
    NonZeroUsize::new(value).unwrap()
}
fn original(cancel: &Cancellation) -> RequestContext<'_> {
    RequestContext::new(
        ContentLimits {
            max_input_bytes: 1024 * 1024,
            max_output_bytes: 8 * 1024 * 1024,
            max_depth: 64,
            max_nodes: 65536,
            max_scalar_bytes: 1024 * 1024,
            max_collection_entries: 65536,
        },
        cancel,
        Instant::now() + Duration::from_secs(90),
    )
    .unwrap()
}
async fn publish(f: &fixture_support::Fixture, ctx: &RequestContext<'_>) {
    publish_corpus(f, ctx, false).await;
}
async fn publish_corpus(f: &fixture_support::Fixture, ctx: &RequestContext<'_>, empty: bool) {
    let (paths, id, version) = &f.projects[0];
    let live = PublicationScope::project(paths, *id).unwrap();

    let caller = f.auth.issuer().authenticate_runtime(&f.raw, ctx).unwrap();
    let authority = ProjectRecordAuthority::new(f.auth.issuer());
    let admission = authority
        .admit_authenticated_write(
            &caller,
            ctx,
            ScopeInput {
                installation: f.auth.installation(),
                project: Some(ProjectSelection {
                    scope: &live,
                    version,
                }),
                providers: &[],
                binding: NativeBinding::Kimi,
                global_version: "",
            },
            ProjectWriteOperation::Knowledge,
        )
        .unwrap();
    let pages = [h::AuthoredPageFields {
        slug: Some("Paris"),
        title: Some("Capital β"),
        body: Some("Paris é a capital.\n"),
        kind: Some("page"),
        summary: Some("literal"),
        description: None,
        summary_truncated: false,
        source_path: "docs/fixture.md",
        physical_digest: None,
        compilation_digest: h::CompilationDigest32::from_bytes([2; 32]),
        recipe: h::RecipeFields {
            id: h::AUTHORED_RECIPE_ID,
            parameters: Some(h::AuthoredParameters {
                fallback_title: "fallback",
                kind_on_absent: "page",
                max_summary_bytes: n(16),
            }),
        },
        updated_at: None,
        stale_since: None,
        stale_after: None,
        resolved_wiki_targets: &[],
    }];
    let rows = h::prepare(
        ctx.snapshot(),
        if empty { &[] } else { &pages },
        &[],
        h::KnowledgeDocumentProjectionLimits {
            max_documents: n(8),
            max_observations: n(8),
            max_rows: n(64),
            max_field_bytes: n(65536),
            max_text_bytes: n(131072),
        },
    )
    .unwrap();
    publish_native_authored(
        ctx.snapshot(),
        &admission,
        &rows,
        KnowledgeIndexWriteLimits {
            content: KnowledgeIndexContentLimits {
                max_identifier_bytes: n(256),
            },
        },
    )
    .await
    .unwrap();
}
fn command(f: &fixture_support::Fixture) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_graphit"));
    command
        .current_dir(f.projects[0].0.root())
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", f.temp.path());
    command.env(
        f.paths.brand().environment_variable("GLOBAL_DIR").unwrap(),
        f.paths.root(),
    );
    command
}
fn run(test: impl std::future::Future<Output = ()> + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap()
                .block_on(test)
        })
        .unwrap()
        .join()
        .unwrap();
}
async fn serve(
    f: &fixture_support::Fixture,
    ctx: &RequestContext<'_>,
) -> (
    tokio::task::JoinHandle<io::Result<()>>,
    graphit_daemon::source_discovery::DiscoveryRecord,
) {
    let listener = graphit_core::tcp_listener::reserve(
        graphit_core::tcp_listener::Options {
            address: std::net::Ipv4Addr::LOCALHOST.into(),
            ports: graphit_core::tcp_listener::PortSelection::Ephemeral,
            timeout: Duration::from_secs(5),
        },
        ctx.cancellation(),
    )
    .unwrap();
    let discovery = graphit_daemon::source_discovery::publish_discovery(
        &f.auth,
        &listener,
        65536,
        ctx.snapshot(),
    )
    .unwrap();
    let server = f.server.clone();
    (
        tokio::spawn(async move { SourceServer::serve(&server, listener).await }),
        discovery,
    )
}
async fn stop(
    f: &fixture_support::Fixture,
    served: tokio::task::JoinHandle<io::Result<()>>,
    record: &graphit_daemon::source_discovery::DiscoveryRecord,
    ctx: &SnapshotContext,
) {
    f.server.shutdown().await.unwrap();
    served.await.unwrap().unwrap();
    graphit_daemon::source_discovery::remove_discovery(&f.auth, record, 65536, ctx).unwrap();
}

use graphit_app::mcp_source::SourceProxy;
use rmcp::{
    RoleClient, ServiceExt,
    model::{CallToolRequestParams, ClientRequest, ServerResult},
    service::PeerRequestOptions,
    transport::async_rw::AsyncRwTransport,
};
use serde_json::{Value, json};

fn ask(arguments: Value) -> CallToolRequestParams {
    let Value::Object(arguments) = arguments else {
        panic!("MCP arguments must be an object");
    };
    CallToolRequestParams::new("graphit_knowledge_ask").with_arguments(arguments)
}
/// Agent surfaces deliver TOON text only.
fn toon(result: &rmcp::model::CallToolResult) -> Value {
    graphit_core::structured_output::decode_toon(&result.content[0].as_text().unwrap().text)
        .unwrap()
}
/// The peer journals `chunk` after sending the main answer delta and before its gate.
async fn journal_stage(path: &std::path::Path, stage: &str) {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if std::fs::read_to_string(path)
                .unwrap_or_default()
                .lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .any(|row| row["stage"] == stage)
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

async fn attach(
    f: &mut fixture_support::Fixture,
    ctx: &RequestContext<'_>,
    extra: Vec<(OsString, OsString)>,
) {
    let mut environment = vec![("PATH".into(), f.temp.path().as_os_str().to_owned())];
    environment.extend(extra);
    f.server
        .attach_ask(
            &graphit_core::config::ConfigSnapshot::new(f.paths.brand(), []).unwrap(),
            environment,
            ctx,
        )
        .await
        .unwrap();
}
fn fixture() -> fixture_support::Fixture {
    fixture_support::fixture(
        &[
            Permission::Read(Module::Ast),
            Permission::Read(Module::Knowledge),
            Permission::MutateModule(Module::Knowledge),
        ],
        Brand::new(env!("GRAPHIT_COMPILED_BUILD_BRAND")).unwrap(),
        NativeBinding::Kimi,
    )
}
struct SdkHarness {
    proxy: SourceProxy,
    joined: tokio::task::JoinHandle<io::Result<()>>,
    client: rmcp::service::RunningService<RoleClient, ()>,
}
impl SdkHarness {
    async fn connect(
        f: &fixture_support::Fixture,
        ctx: &RequestContext<'_>,
        address: std::net::SocketAddr,
        deadline: Duration,
    ) -> Self {
        let proxy = SourceProxy::new(
            f.paths.clone(),
            address,
            reqwest::Client::new(),
            (
                ContentLimits {
                    max_input_bytes: 1048576,
                    max_output_bytes: 8388608,
                    max_depth: 64,
                    max_nodes: 65536,
                    max_scalar_bytes: 1048576,
                    max_collection_entries: 65536,
                },
                deadline,
            ),
            Some((f.projects[0].0.root(), None)),
            ctx,
        )
        .await
        .unwrap();
        let (local, remote) = tokio::io::duplex(65536);
        let (read, write) = tokio::io::split(remote);
        let owner = proxy.clone();
        let joined = tokio::spawn(async move { owner.serve_stream(read, write).await });
        let (read, write) = tokio::io::split(local);
        let client = ().serve(AsyncRwTransport::new_client(read, write)).await.unwrap();
        Self {
            proxy,
            joined,
            client,
        }
    }
    async fn stop(self) {
        self.client.cancel().await.unwrap();
        tokio::time::timeout(Duration::from_secs(10), self.joined)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        self.proxy.shutdown().await.unwrap();
    }
}

use crate::kimi_peer as peer;
#[test]
#[ignore = "subprocess entry point launched by the default Kimi Ask tests"]
fn native_kimi_peer() {
    peer::run();
}
fn native_peer(f: &fixture_support::Fixture) {
    let program = f.temp.path().join("kimi");
    agent_fixture::install(
        &program,
        json!({
            "kind":"kimi","program":std::env::current_exe().unwrap(),"test":"knowledge_kimi_ask::native_kimi_peer"
        }),
    );
}
fn captured(f: &fixture_support::Fixture, mode: &str) -> Vec<(OsString, OsString)> {
    let mut environment = vec![
        ("KIMI_PEER".into(), "1".into()),
        ("KIMI_CAPTURED".into(), "startup literal;$(value)".into()),
        ("KIMI_MODE".into(), mode.into()),
        (
            "KIMI_JOURNAL".into(),
            f.temp.path().join("native.journal").into_os_string(),
        ),
        (
            "KIMI_PEER_PORT".into(),
            f.temp.path().join("port").into_os_string(),
        ),
        (
            "KIMI_NATIVE_ARGS".into(),
            f.temp.path().join("argv").into_os_string(),
        ),
    ];
    environment.extend(
        std::env::vars_os().filter(|(key, _)| key == "LD_LIBRARY_PATH" || key == "SYSTEMROOT"),
    );
    environment
}
fn arguments() -> Value {
    json!({"question":"  literal β\n  ","slugs":["Paris"],"model":"provider/literal;$(kimi)"})
}
fn answered() -> Value {
    json!({"answer": peer::ANSWER, "sources": ["Paris"]})
}
async fn release(f: &fixture_support::Fixture) -> Result<(), reqwest::Error> {
    // The journaled chunk proves startup completed; this is one private read.
    let port = std::fs::read_to_string(f.temp.path().join("port")).unwrap();
    reqwest::Client::new()
        .post(format!("http://127.0.0.1:{port}/fixture/release"))
        .bearer_auth(peer::TOKEN)
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}

#[test]
fn compiled_cli_uses_captured_kimi_environment_literal_model_and_documentary_prompt() {
    run(async {
        let f = fixture();
        let cancel = Cancellation::default();
        let ctx = original(&cancel);
        publish(&f, &ctx).await;
        native_peer(&f);
        let environment = captured(&f, "answer");
        let journal = f.temp.path().join("native.journal");
        let argv = f.temp.path().join("argv");
        let mut cmd = tokio::process::Command::from(command(&f));
        let mut daemon = cli_daemon::CliDaemon::start(f, NativeBinding::Kimi, environment, &ctx)
            .await
            .unwrap();
        cmd.env("PATH", "/unavailable-client-path")
            .env("KIMI_CAPTURED", "different caller")
            .args([
                "--json",
                "knowledge",
                "ask",
                "  literal β\n  ",
                "--slug",
                "Paris",
                "--model",
                "provider/literal;$(kimi)",
            ])
            .kill_on_drop(true);
        let output = tokio::time::timeout(Duration::from_secs(30), cmd.output())
            .await
            .unwrap()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let payload: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(payload, answered());
        assert!(output.stderr.is_empty());
        let rows: Vec<Value> = std::fs::read_to_string(journal)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(rows[0]["captured"], "startup literal;$(value)");
        let prompt = rows.iter().find(|row| row["stage"] == "prompt").unwrap();
        assert_eq!(prompt["body"]["model"], "provider/literal;$(kimi)");
        let documentary: Value =
            serde_json::from_str(prompt["body"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(documentary["question"], "  literal β\n  ");
        assert!(documentary.to_string().contains("Paris é a capital."));
        assert_eq!(
            std::fs::read_to_string(argv).unwrap(),
            "web\n--no-open\n--host\n127.0.0.1\n--port\n0\n--log-level\nerror\n"
        );
        daemon.stop().await.unwrap();
    });
}
#[test]
fn mcp_answers_only_from_native_main_terminal_and_clean_process() {
    run(async {
        for mode in [
            "answer",
            "nonzero",
            "foreign",
            "native_error",
            "completed_error",
            "error",
            "cancelled",
            "blocked",
            "no_terminal",
            "gap",
            "permission",
            "business",
            "http",
            "ack_error",
            "resync",
            "response_limit",
            "frame_limit",
        ] {
            let mut f = fixture();
            let cancel = Cancellation::default();
            let ctx = original(&cancel);
            publish(&f, &ctx).await;
            native_peer(&f);
            let environment = captured(&f, mode);
            attach(&mut f, &ctx, environment).await;
            let (served, record) = serve(&f, &ctx).await;
            let h = SdkHarness::connect(&f, &ctx, record.address(), Duration::from_secs(15)).await;
            let result = h.client.peer().call_tool(ask(arguments())).await.unwrap();
            let payload = toon(&result);
            if mode == "answer" {
                assert_ne!(result.is_error, Some(true), "{payload}");
                assert_eq!(payload, answered());
            } else {
                assert_eq!(result.is_error, Some(true), "mode={mode}");
                assert!(
                    payload["error"]["code"].is_string(),
                    "mode={mode}: {payload}"
                );
                assert!(!payload.to_string().contains("private provider detail"));
            }
            h.stop().await;
            stop(&f, served, &record, ctx.snapshot()).await;
        }
    });
}
#[test]
fn compiled_global_stdio_waits_for_kimi_native_terminal_and_process_retirement() {
    run(async {
        let f = fixture();
        let cancel = Cancellation::default();
        let ctx = original(&cancel);
        publish(&f, &ctx).await;
        native_peer(&f);
        let environment = captured(&f, "gate");
        let project = f.projects[0].0.root().to_str().unwrap().to_owned();
        let port_path = f.temp.path().join("port");
        let journal = f.temp.path().join("native.journal");
        let mut cmd = tokio::process::Command::from(command(&f));
        cmd.current_dir(f.paths.root())
            .args(["mcp", "--stdio"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut daemon = cli_daemon::CliDaemon::start(f, NativeBinding::Kimi, environment, &ctx)
            .await
            .unwrap();
        let mut child = cmd.spawn().unwrap();
        let client = ()
            .serve(AsyncRwTransport::new_client(
                child.stdout.take().unwrap(),
                child.stdin.take().unwrap(),
            ))
            .await
            .unwrap();
        let mut input = arguments();
        input["project"] = json!(project);
        let handle = client
            .peer()
            .send_request_with_option(
                ClientRequest::CallToolRequest(rmcp::model::CallToolRequest::new(ask(input))),
                PeerRequestOptions::with_timeout(Duration::from_secs(30)),
            )
            .await
            .unwrap();
        let completion = tokio::spawn(handle.await_response());
        journal_stage(&journal, "chunk").await;
        assert!(!completion.is_finished());
        let port = std::fs::read_to_string(port_path).unwrap();
        reqwest::Client::new()
            .post(format!("http://127.0.0.1:{port}/fixture/release"))
            .bearer_auth(peer::TOKEN)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        let ServerResult::CallToolResult(result) =
            tokio::time::timeout(Duration::from_secs(15), completion)
                .await
                .unwrap()
                .unwrap()
                .unwrap()
        else {
            panic!("call tool result")
        };
        assert_eq!(toon(&result), answered());
        client.cancel().await.unwrap();
        let output = tokio::time::timeout(Duration::from_secs(15), child.wait_with_output())
            .await
            .unwrap()
            .unwrap();
        daemon.stop().await.unwrap();
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
    });
}
#[test]
fn actual_read_denial_prevents_kimi_spawn() {
    run(async {
        let mut f = fixture_support::fixture(
            &[Permission::Read(Module::Ast)],
            Brand::new(env!("GRAPHIT_COMPILED_BUILD_BRAND")).unwrap(),
            NativeBinding::Kimi,
        );
        let cancel = Cancellation::default();
        let ctx = original(&cancel);
        native_peer(&f);
        let journal = f.temp.path().join("native.journal");
        let environment = captured(&f, "answer");
        attach(&mut f, &ctx, environment).await;
        let (served, record) = serve(&f, &ctx).await;
        let h = SdkHarness::connect(&f, &ctx, record.address(), Duration::from_secs(15)).await;
        let result = h.client.peer().call_tool(ask(arguments())).await;
        match result {
            Ok(value) => assert_eq!(value.is_error, Some(true)),
            Err(error) => assert!(error.to_string().contains("unknown tool")),
        };
        assert!(!journal.exists());
        h.stop().await;
        stop(&f, served, &record, ctx.snapshot()).await;
    });
}
#[test]
fn renaming_project_after_kimi_delta_preserves_answer_and_source() {
    run(async {
        let mut f = fixture();
        let cancel = Cancellation::default();
        let ctx = original(&cancel);
        publish(&f, &ctx).await;
        native_peer(&f);
        let environment = captured(&f, "gate");
        attach(&mut f, &ctx, environment).await;
        let (served, record) = serve(&f, &ctx).await;
        let h = SdkHarness::connect(&f, &ctx, record.address(), Duration::from_secs(15)).await;
        let handle = h
            .client
            .peer()
            .send_request_with_option(
                ClientRequest::CallToolRequest(rmcp::model::CallToolRequest::new(ask(arguments()))),
                PeerRequestOptions::with_timeout(Duration::from_secs(30)),
            )
            .await
            .unwrap();
        let completion = tokio::spawn(handle.await_response());
        journal_stage(&f.temp.path().join("native.journal"), "chunk").await;
        assert!(!completion.is_finished());
        let displaced = f.temp.path().join("displaced-project");
        std::fs::rename(f.projects[0].0.root(), &displaced).unwrap();
        // Checkout location is content data; the captured PROJECT and real Auth remain valid.
        f.auth.issuer().authenticate_runtime(&f.raw, &ctx).unwrap();
        release(&f).await.unwrap();
        let result = tokio::time::timeout(Duration::from_secs(15), completion)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        std::fs::rename(&displaced, f.projects[0].0.root()).unwrap();
        let ServerResult::CallToolResult(result) = result else {
            panic!("call tool result")
        };
        let payload = toon(&result);
        assert_ne!(result.is_error, Some(true), "{payload}");
        assert_eq!(payload, answered());
        let journal: Vec<Value> = std::fs::read_to_string(f.temp.path().join("native.journal"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let prompt = journal.iter().find(|row| row["stage"] == "prompt").unwrap();
        assert_eq!(prompt["body"]["model"], arguments()["model"]);
        let documentary: Value =
            serde_json::from_str(prompt["body"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(documentary["question"], arguments()["question"]);
        assert_eq!(documentary["pages"][0]["slug"], "Paris");
        assert_eq!(documentary["pages"][0]["body"], "Paris é a capital.\n");
        h.stop().await;
        stop(&f, served, &record, ctx.snapshot()).await;
    });
}
#[test]
fn actual_source_shutdown_joins_active_kimi_after_abandoned_request_waiter() {
    run(async {
        let mut f = fixture();
        let cancel = Cancellation::default();
        let ctx = original(&cancel);
        publish(&f, &ctx).await;
        native_peer(&f);
        let environment = captured(&f, "hold");
        attach(&mut f, &ctx, environment).await;
        let (served, record) = serve(&f, &ctx).await;
        let h = SdkHarness::connect(&f, &ctx, record.address(), Duration::from_secs(30)).await;
        let request = h
            .client
            .peer()
            .send_request_with_option(
                ClientRequest::CallToolRequest(rmcp::model::CallToolRequest::new(ask(arguments()))),
                PeerRequestOptions::with_timeout(Duration::from_secs(30)),
            )
            .await
            .unwrap();
        let completion = tokio::spawn(request.await_response());
        journal_stage(&f.temp.path().join("native.journal"), "chunk").await;
        assert!(!completion.is_finished());
        completion.abort();
        let _ = completion.await;
        tokio::time::timeout(Duration::from_secs(15), f.server.shutdown())
            .await
            .unwrap()
            .unwrap();
        h.stop().await;
        tokio::time::timeout(Duration::from_secs(5), served)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        graphit_daemon::source_discovery::remove_discovery(&f.auth, &record, 65536, ctx.snapshot())
            .unwrap();
    });
}
