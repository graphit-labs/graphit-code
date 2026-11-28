#![cfg(target_os = "linux")]
//! Cursor one-shot through the real CLI/SDK, authorized corpus and native Process.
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
                binding: NativeBinding::Cursor,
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

fn scenario(f: &fixture_support::Fixture, body: &str) {
    let mut data: serde_json::Value = serde_json::from_str(body).unwrap();
    data["kind"] = json!("wire");
    data["protocol"] = json!("cursor");
    agent_fixture::install(&f.temp.path().join("cursor-agent"), data);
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
        NativeBinding::Cursor,
    )
}

const SIMPLE: &str = r#"{
  "frames": [
    "{\"type\":\"system\",\"uuid\":\"fixture-10\",\"subtype\":\"init\",\"session_id\":\"fixture-session\",\"model\":\"observed-model\"}",
    "{\"type\":\"result\",\"uuid\":\"fixture-11\",\"subtype\":\"success\",\"is_error\":false,\"duration_ms\":1,\"duration_api_ms\":1,\"num_turns\":1,\"session_id\":\"fixture-session\",\"result\":\"actual β [[Paris]]\",\"usage\":{\"input_tokens\":0,\"output_tokens\":0},\"permission_denials\":[]}"
  ],
  "checks": {
    "model": "literal model;$(cursor)",
    "captured": "startup only;$(literal)",
    "cwd_basename": "project",
    "question": "  literal β\n  ",
    "slug": "Paris"
  }
}"#;
#[test]
fn compiled_cli_cursor_keeps_captured_launcher_and_literal_model_context() {
    run(async {
        let f = fixture();
        let cancel = Cancellation::default();
        let ctx = original(&cancel);
        publish(&f, &ctx).await;
        scenario(&f, SIMPLE);
        let mut cmd = tokio::process::Command::from(command(&f));
        let mut daemon = cli_daemon::CliDaemon::start(
            f,
            NativeBinding::Cursor,
            vec![("CAPTURED".into(), "startup only;$(literal)".into())],
            &ctx,
        )
        .await
        .unwrap();
        cmd.env("PATH", "/unavailable-client-path")
            .env("CAPTURED", "different caller")
            .args([
                "knowledge",
                "ask",
                "  literal β\n  ",
                "--slug",
                "Paris",
                "--model",
                "literal model;$(cursor)",
            ]);
        let output = cmd.output().await.unwrap();
        assert!(
            output.status.success(),
            "CLI failure: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.stdout, "actual β [[Paris]]\n".as_bytes());
        assert!(output.stderr.is_empty());
        daemon.stop().await.unwrap();
    });
}

#[test]
fn compiled_global_stdio_cursor_answers_after_real_exit() {
    run(async {
        use tokio::io::AsyncWriteExt;
        let f = fixture();
        let cancel = Cancellation::default();
        let ctx = original(&cancel);
        publish(&f, &ctx).await;
        let gate = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        scenario(
            &f,
            r#"{
  "frames": [
    "{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"fixture-session\",\"model\":\"observed-model\"}",
    "{\"type\":\"tool_call\",\"subtype\":\"started\",\"call_id\":\"native-tool\",\"session_id\":\"fixture-session\",\"tool_call\":{\"function\":{\"name\":\"read_file\",\"arguments\":{\"big\":9007199254740993,\"big\":9007199254740995,\"ratio\":1e-4}}}}",
    "{\"type\":\"user\",\"session_id\":\"fixture-session\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"native prompt echo\"}]}}",
    "{\"type\":\"tool_call\",\"subtype\":\"completed\",\"call_id\":\"native-tool\",\"session_id\":\"fixture-session\",\"tool_call\":{\"function\":{\"name\":\"read_file\",\"result\":{\"success\":{\"content\":\"native output\"}}}}}",
    "{\"type\":\"future\",\"extra\":null}",
    "{\"type\":\"assistant\",\"session_id\":\"fixture-session\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"partial answer β\"}]}}",
    "{\"type\":\"result\",\"uuid\":\"fixture-18\",\"subtype\":\"success\",\"duration_ms\":9,\"duration_api_ms\":8,\"num_turns\":1,\"session_id\":\"fixture-session\",\"is_error\":false,\"result\":\"native answer β\",\"usage\":{\"input_tokens\":5,\"output_tokens\":3},\"permission_denials\":[]}"
  ],
  "gate": {
    "before": 6,
    "send": "",
    "expect": "1"
  },
  "checks": {
    "model": "model fixture",
    "body": "Paris é a capital.\n"
  }
}"#,
        );
        let mut cmd = tokio::process::Command::from(command(&f));
        cmd.current_dir(f.paths.root());
        let mut daemon = cli_daemon::CliDaemon::start(
            f,
            NativeBinding::Cursor,
            vec![(
                "GATE_PORT".into(),
                gate.local_addr().unwrap().port().to_string().into(),
            )],
            &ctx,
        )
        .await
        .unwrap();
        // Global transport uses the selection supplied by Source discovery.
        // PROJECT startup/MaintainCheckout is covered by its own journey.
        cmd.args(["mcp", "--stdio"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().unwrap();
        let transport =
            AsyncRwTransport::new_client(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let client = match ().serve(transport).await {
            Ok(client) => client,
            Err(error) => {
                let output =
                    tokio::time::timeout(Duration::from_secs(10), child.wait_with_output())
                        .await
                        .expect("failed CLI exits after initialize closure")
                        .unwrap();
                panic!(
                    "Root MCP initialize: {error}; status: {}; stderr: {}",
                    output.status,
                    String::from_utf8_lossy(&output.stderr)
                );
            }
        };
        let handle = client
            .peer()
            .send_request_with_option(
                ClientRequest::CallToolRequest(rmcp::model::CallToolRequest::new(ask(
                    json!({"question":"question","slugs":["Paris"],"model":"model fixture"}),
                ))),
                PeerRequestOptions::with_timeout(Duration::from_secs(30)),
            )
            .await
            .unwrap();
        let final_wait = tokio::spawn(handle.await_response());
        let (mut socket, _) = tokio::time::timeout(Duration::from_secs(10), gate.accept())
            .await
            .unwrap()
            .unwrap();
        assert!(
            !final_wait.is_finished(),
            "terminal delivered before gated child exit"
        );
        socket.write_all(b"1").await.unwrap();
        let ServerResult::CallToolResult(result) = final_wait.await.unwrap().unwrap() else {
            panic!("wrong native response")
        };
        assert_eq!(result.is_error, Some(false));
        assert_eq!(
            toon(&result),
            json!({"answer": "native answer β", "sources": ["Paris"]})
        );
        client.cancel().await.unwrap();
        let output = child.wait_with_output().await.unwrap();
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        daemon.stop().await.unwrap();
    });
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

#[test]
fn cursor_http_answers_and_native_failures() {
    run(async {
        for mode in [
            "answer",
            "empty",
            "missing_text",
            "native_error",
            "late_error",
            "nonzero",
            "malformed",
            "missing",
        ] {
            let mut f = fixture();
            let cancel = Cancellation::default();
            let ctx = original(&cancel);
            publish(&f, &ctx).await;
            let mut frames = vec![String::from(
                "{\"type\":\"system\",\"subtype\":\"init\",\"uuid\":\"init-fixture\",\"session_id\":\"fixture\",\"model\":\"observed\"}",
            )];
            if mode == "malformed" {
                frames.push(String::from("{bad-json}"));
            } else if mode != "missing" {
                let mut result = serde_json::json!({"type":"result","subtype":"success","uuid":"terminal","is_error":mode=="native_error","duration_ms":1,"duration_api_ms":1,"num_turns":1,"session_id":"fixture","usage":{"input_tokens":2,"output_tokens":1},"permission_denials":[]});
                if mode == "native_error" {
                    result["subtype"] = json!("error_during_execution");
                    result["error"] = json!({"message":"native error without origin"});
                }
                if mode != "missing_text" {
                    result["result"] =
                        serde_json::json!(if mode == "empty" { "" } else { "native answer" });
                }
                frames.push(result.to_string());
            }
            if mode == "late_error" {
                let native_error = json!({"type":"result","subtype":"error_during_execution","uuid":"late-error","session_id":"fixture","is_error":true,"duration_ms":0,"duration_api_ms":0,"num_turns":1,"usage":{"input_tokens":0,"output_tokens":0},"permission_denials":[],"error":{"message":"subagent error without origin after success"}});
                frames.push(native_error.to_string());
            }
            scenario(
                &f,
                &json!({
                    "frames":frames,
                    "exit":if mode == "nonzero" {9} else {0}
                })
                .to_string(),
            );
            attach(&mut f, &ctx, vec![]).await;
            let (served, record) = serve(&f, &ctx).await;
            let h = SdkHarness::connect(&f, &ctx, record.address(), Duration::from_secs(10)).await;
            let result = h
                .client
                .peer()
                .call_tool(ask(
                    serde_json::json!({"question":"q","slugs":["Paris"],"model":"literal"}),
                ))
                .await
                .unwrap();
            let payload = toon(&result);
            match mode {
                "answer" | "empty" => {
                    assert_ne!(result.is_error, Some(true), "{mode}: {payload}");
                    let answer = if mode == "empty" { "" } else { "native answer" };
                    assert_eq!(payload, json!({"answer": answer, "sources": ["Paris"]}));
                }
                _ => {
                    // Agent delivery reduces every tool error to one `{error:{code,message}}`.
                    assert_eq!(result.is_error, Some(true), "{mode}: {payload}");
                    if matches!(mode, "native_error" | "nonzero" | "malformed" | "missing") {
                        assert_eq!(payload["error"]["code"], "ask_failed", "{mode}: {payload}");
                    } else {
                        assert!(payload["error"].is_object(), "{mode}: {payload}");
                    }
                }
            }
            h.stop().await;
            stop(&f, served, &record, ctx.snapshot()).await;
        }
    });
}
#[test]
fn cursor_prechild_validation_denial_empty_and_unavailable_never_execute() {
    run(async {
        for mode in [
            "validations",
            "denied",
            "no_corpus",
            "published_empty",
            "empty_selection",
            "unavailable",
        ] {
            let mut f = if mode == "denied" {
                fixture_support::fixture(
                    &[Permission::Read(Module::Ast)],
                    Brand::new(env!("GRAPHIT_COMPILED_BUILD_BRAND")).unwrap(),
                    NativeBinding::Cursor,
                )
            } else {
                fixture()
            };
            let cancel = Cancellation::default();
            let ctx = original(&cancel);
            if !matches!(mode, "no_corpus" | "denied") {
                publish_corpus(&f, &ctx, mode == "published_empty").await;
            }
            let marker = f.temp.path().join("unexpected-child");
            if mode != "unavailable" {
                scenario(&f, &json!({"frames":[],"marker":marker}).to_string());
            }
            attach(&mut f, &ctx, vec![]).await;
            let (served, record) = serve(&f, &ctx).await;
            let h = SdkHarness::connect(&f, &ctx, record.address(), Duration::from_secs(10)).await;
            let listed = h
                .client
                .peer()
                .list_all_tools()
                .await
                .unwrap()
                .iter()
                .any(|t| t.name == "graphit_knowledge_ask");
            // A configured Ask is offered even when its CLI is missing; the call explains why.
            assert!(listed);
            let mut cases = vec![json!({"question":"q","slugs":["Paris"],"model":"m"})];
            if mode == "empty_selection" {
                cases = vec![json!({"question":"q","slugs":[],"model":"m"})];
            }
            if mode == "validations" {
                cases = vec![
                    json!({"question":"q","slugs":["missing"],"model":"m"}),
                    json!({"question":"q","slugs":["Paris","Paris"],"model":"m"}),
                    json!({"question":" ","slugs":["Paris"],"model":"m"}),
                    json!({"question":"q","slugs":["Paris"],"model":""}),
                    json!({"question":"q","slugs":["Paris"],"model":"m","project":"/foreign"}),
                ];
            }
            for arguments in cases {
                let result = match h.client.peer().call_tool(ask(arguments)).await {
                    Ok(result) => result,
                    Err(error) => {
                        assert!(
                            matches!(mode, "validations" | "denied" | "unavailable"),
                            "{mode}: {error}"
                        );
                        assert!(
                            error.to_string().contains("unknown tool"),
                            "{mode}: {error}"
                        );
                        continue;
                    }
                };
                let payload = toon(&result);
                assert_eq!(result.is_error, Some(true), "{mode}: {payload}");
                match mode {
                    "no_corpus" | "published_empty" => {
                        assert_eq!(payload["error"]["code"], "no_corpus")
                    }
                    "empty_selection" => assert_eq!(payload["error"]["code"], "no_sources"),
                    _ => assert!(payload["error"].is_object(), "{mode}: {payload}"),
                }
            }
            assert!(!marker.exists());
            h.stop().await;
            stop(&f, served, &record, ctx.snapshot()).await;
        }
    });
}
#[test]
fn cursor_http_cancel_drop_deadline_and_dropped_shutdown_waiter_join_child() {
    run(async {
        use tokio::io::AsyncReadExt;
        for mode in ["cancel", "eof", "deadline", "shutdown"] {
            let mut f = fixture();
            let cancel = Cancellation::default();
            let ctx = original(&cancel);
            publish(&f, &ctx).await;
            let gate = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            scenario(
                &f,
                r#"{
  "frames": [
    "{\"type\":\"system\",\"uuid\":\"fixture-19\",\"subtype\":\"init\",\"session_id\":\"fixture\",\"model\":\"observed\"}",
    "{\"type\":\"assistant\",\"session_id\":\"fixture\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"must-not-be-answer\"}]}}",
    "{\"type\":\"result\",\"uuid\":\"fixture-21\",\"subtype\":\"success\",\"is_error\":false,\"duration_ms\":1,\"duration_api_ms\":1,\"num_turns\":1,\"session_id\":\"fixture\",\"result\":\"must-not-be-answer\",\"usage\":{\"input_tokens\":0,\"output_tokens\":0},\"permission_denials\":[]}"
  ],
  "gate": {
    "before": 2,
    "send": "w",
    "expect": null
  }
}"#,
            );
            attach(
                &mut f,
                &ctx,
                vec![(
                    "GATE_PORT".into(),
                    gate.local_addr().unwrap().port().to_string().into(),
                )],
            )
            .await;
            let (served, record) = serve(&f, &ctx).await;
            let h = SdkHarness::connect(
                &f,
                &ctx,
                record.address(),
                if mode == "deadline" {
                    Duration::from_secs(2)
                } else {
                    Duration::from_secs(10)
                },
            )
            .await;
            let handle = h
                .client
                .peer()
                .send_request_with_option(
                    ClientRequest::CallToolRequest(rmcp::model::CallToolRequest::new(ask(
                        json!({"question":"q","slugs":["Paris"],"model":"m"}),
                    ))),
                    PeerRequestOptions::with_timeout(Duration::from_secs(15)),
                )
                .await
                .unwrap();
            let (mut socket, _) = tokio::time::timeout(Duration::from_secs(10), gate.accept())
                .await
                .unwrap()
                .unwrap();
            let SdkHarness {
                proxy,
                joined,
                client,
            } = h;
            let mut client = Some(client);
            match mode {
                "cancel" => {
                    handle
                        .cancel(Some("fixture cancellation".into()))
                        .await
                        .unwrap();
                }
                "eof" => {
                    client.take().unwrap().cancel().await.unwrap();
                    drop(handle);
                }
                "deadline" => {
                    let ServerResult::CallToolResult(result) =
                        handle.await_response().await.unwrap()
                    else {
                        panic!("tool response")
                    };
                    assert_eq!(result.is_error, Some(true));
                    assert!(toon(&result).get("answer").is_none());
                }
                "shutdown" => {
                    {
                        let waiter = proxy.shutdown();
                        tokio::pin!(waiter);
                        let first = std::future::poll_fn(|cx| {
                            std::task::Poll::Ready(waiter.as_mut().poll(cx))
                        })
                        .await;
                        assert!(
                            first.is_pending(),
                            "drop only an actual pending shutdown waiter"
                        );
                    }
                    proxy.shutdown().await.unwrap();
                    drop(handle);
                }
                _ => unreachable!(),
            }
            if let Some(client) = client {
                client.cancel().await.unwrap();
            }
            tokio::time::timeout(Duration::from_secs(10), joined)
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            proxy.shutdown().await.unwrap();
            stop(&f, served, &record, ctx.snapshot()).await;
            let mut bytes = Vec::new();
            tokio::time::timeout(Duration::from_secs(5), socket.read_to_end(&mut bytes))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                bytes, b"w",
                "child exited without receiving fixture release"
            );
        }
    });
}

#[test]
fn cursor_checkout_rename_after_native_effect_preserves_source_answer() {
    run(async {
        use tokio::io::AsyncWriteExt;
        let mut f = fixture();
        let cancel = Cancellation::default();
        let ctx = original(&cancel);
        publish(&f, &ctx).await;
        let gate = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        scenario(
            &f,
            r#"{
  "frames": [
    "{\"type\":\"system\",\"uuid\":\"fixture-22\",\"subtype\":\"init\",\"session_id\":\"fixture\",\"model\":\"observed\"}",
    "{\"type\":\"assistant\",\"session_id\":\"fixture\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"native answer β \"}]}}",
    "{\"type\":\"assistant\",\"session_id\":\"fixture\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"[[Paris]]\"}]}}",
    "{\"type\":\"result\",\"uuid\":\"fixture-24\",\"subtype\":\"success\",\"is_error\":false,\"duration_ms\":9,\"duration_api_ms\":8,\"num_turns\":1,\"session_id\":\"fixture\",\"result\":\"native answer β [[Paris]]\",\"usage\":{\"input_tokens\":5,\"output_tokens\":3},\"permission_denials\":[]}"
  ],
  "checks": {
    "model": "m",
    "cwd_basename": "project",
    "question": "q",
    "slug": "Paris",
    "body": "Paris é a capital.\n"
  },
  "gate": {
    "before": 3,
    "send": "",
    "expect": "1"
  }
}"#,
        );
        attach(
            &mut f,
            &ctx,
            vec![(
                "GATE_PORT".into(),
                gate.local_addr().unwrap().port().to_string().into(),
            )],
        )
        .await;
        let (paths, id, version) = &f.projects[0];
        let scope = PublicationScope::project(paths, *id).unwrap();
        let caller = f.auth.issuer().authenticate_runtime(&f.raw, &ctx).unwrap();
        let authority = ProjectRecordAuthority::new(f.auth.issuer());
        let admission = authority
            .admit_authenticated_read(
                &caller,
                &ctx,
                ScopeInput {
                    installation: f.auth.installation(),
                    project: Some(ProjectSelection {
                        scope: &scope,
                        version,
                    }),
                    providers: &[],
                    binding: NativeBinding::Cursor,
                    global_version: "",
                },
                graphit_auth::ProjectReadModule::Knowledge,
            )
            .unwrap();
        let (served, record) = serve(&f, &ctx).await;
        let h = SdkHarness::connect(&f, &ctx, record.address(), Duration::from_secs(10)).await;
        let handle = h
            .client
            .peer()
            .send_request_with_option(
                ClientRequest::CallToolRequest(rmcp::model::CallToolRequest::new(ask(
                    json!({"question":"q","slugs":["Paris"],"model":"m"}),
                ))),
                PeerRequestOptions::with_timeout(Duration::from_secs(15)),
            )
            .await
            .unwrap();
        let final_wait = tokio::spawn(handle.await_response());
        let (mut socket, _) = tokio::time::timeout(Duration::from_secs(10), gate.accept())
            .await
            .unwrap()
            .unwrap();
        // The child has consumed the authorized Source and remains gated before
        // its terminal event while the checkout is renamed.
        assert!(!final_wait.is_finished());
        let displaced = f.temp.path().join("displaced-project");
        std::fs::rename(paths.root(), &displaced).unwrap();
        assert!(!paths.root().exists());
        assert_eq!(
            std::fs::read_to_string(displaced.join("raw")).unwrap(),
            "actual native payload"
        );
        admission.recheck().unwrap();
        assert!(!final_wait.is_finished());
        socket.write_all(b"1").await.unwrap();
        let ServerResult::CallToolResult(result) = final_wait.await.unwrap().unwrap() else {
            panic!("tool response")
        };
        assert_eq!(result.is_error, Some(false));
        assert_eq!(
            toon(&result),
            json!({"answer": "native answer β [[Paris]]", "sources": ["Paris"]})
        );
        admission.recheck().unwrap();
        ctx.snapshot().check().unwrap();
        assert!(!paths.root().exists());
        std::fs::rename(&displaced, f.projects[0].0.root()).unwrap();
        h.stop().await;
        stop(&f, served, &record, ctx.snapshot()).await;
    });
}

#[test]
fn compiled_global_stdio_knowledge_lexical_search_uses_real_source_without_model() {
    run(async {
        let f = fixture();
        let cancel = Cancellation::default();
        let ctx = original(&cancel);
        publish(&f, &ctx).await;
        let mut cmd = tokio::process::Command::from(command(&f));
        cmd.current_dir(f.paths.root());
        let mut daemon = cli_daemon::CliDaemon::start(f, NativeBinding::Cursor, vec![], &ctx)
            .await
            .unwrap();
        cmd.args(["mcp", "--stdio"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().unwrap();
        let transport =
            AsyncRwTransport::new_client(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let client = ().serve(transport).await.unwrap();
        let response = client
            .peer()
            .call_tool(
                CallToolRequestParams::new("graphit_knowledge_search").with_arguments(
                    json!({"query":"Paris","mode":"fts"})
                        .as_object()
                        .unwrap()
                        .clone(),
                ),
            )
            .await
            .unwrap();
        assert_eq!(response.is_error, Some(false));
        let payload = toon(&response);
        assert_eq!(payload["source"], json!({"kind":"project_knowledge"}));
        assert_eq!(payload["native"]["state"], "hits");
        assert_eq!(payload["native"]["total"], 1);
        assert_eq!(payload["native"]["hits"][0]["slug"], "Paris");
        assert!(payload["native"]["hits"][0].get("document").is_none());
        client.cancel().await.unwrap();
        let output = tokio::time::timeout(Duration::from_secs(10), child.wait_with_output())
            .await
            .unwrap()
            .unwrap();
        assert!(
            output.status.success(),
            "CLI stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stderr.is_empty());
        daemon.stop().await.unwrap();
    });
}
