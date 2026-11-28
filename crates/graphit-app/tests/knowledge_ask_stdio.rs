#![cfg(target_os = "linux")]
//! Real SDK STDIO over the compiled App, authenticated HTTP, FULL16 and native Process.
use crate::agent_fixture as native_agent_fixture;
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
                binding: NativeBinding::Codex,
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
        &pages,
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
    ServiceExt,
    model::{CallToolRequestParams, ClientRequest, ServerResult},
    service::PeerRequestOptions,
    transport::async_rw::AsyncRwTransport,
};
use serde_json::{Value, json};

fn ask(arguments: Value) -> CallToolRequestParams {
    CallToolRequestParams::new("graphit_knowledge_ask")
        .with_arguments(arguments.as_object().unwrap().clone())
}
/// Agent surfaces deliver TOON text only.
fn toon(result: &rmcp::model::CallToolResult) -> Value {
    graphit_core::structured_output::decode_toon(&result.content[0].as_text().unwrap().text)
        .unwrap()
}
fn peer(f: &fixture_support::Fixture, scenario: Value) -> std::path::PathBuf {
    let program = f.temp.path().join("codex");
    native_agent_fixture::install(&program, scenario);
    program
}
fn terminal() -> String {
    r#"{"type":"turn.completed","usage":{"input_tokens":8,"cached_input_tokens":0,"output_tokens":3,"reasoning_output_tokens":0,"cache_write_input_tokens":0}}"#.to_owned()
}
async fn attach(
    f: &mut fixture_support::Fixture,
    ctx: &RequestContext<'_>,
    extra: Vec<(OsString, OsString)>,
) {
    let mut env = vec![("PATH".into(), f.temp.path().as_os_str().to_owned())];
    env.extend(extra);
    f.server
        .attach_ask(
            &graphit_core::config::ConfigSnapshot::new(f.paths.brand(), []).unwrap(),
            env,
            ctx,
        )
        .await
        .unwrap();
}
#[test]
fn compiled_stdio_forwards_ask_answer_after_native_terminal() {
    run(async {
        let brand = Brand::new(env!("GRAPHIT_COMPILED_BUILD_BRAND")).unwrap();
        let f = fixture_support::fixture(
            &[
                Permission::Read(Module::Ast),
                Permission::Read(Module::Knowledge),
                Permission::MutateModule(Module::Knowledge),
            ],
            brand,
            NativeBinding::Codex,
        );
        let cancel = Cancellation::default();
        let ctx = original(&cancel);
        publish(&f, &ctx).await;
        let gate = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = gate.local_addr().unwrap().port();
        peer(
            &f,
            json!({
                "kind":"wire","protocol":"codex", "checks":{
                    "args":["exec","--json","--model","synthetic-secret-model;$(literal)","-"],
                    "cwd_basename":"project", "question":"  synthetic-secret-query β\n  ", "slug":"Paris"
                },
                "frames":[
                    r#"{"type":"turn.started"}"#,
                    r#"{"type":"item.completed","item":{"id":"a","type":"agent_message","text":"synthetic-secret-answer β [[Paris]]"}}"#,
                    terminal()
                ], "gate":{"before":2,"send":"waiting","expect":"x"}, "marker":null,"exit":0
            }),
        );
        let mut cmd = tokio::process::Command::from(command(&f));
        let mut daemon = cli_daemon::CliDaemon::start(
            f,
            NativeBinding::Codex,
            vec![("GATE_PORT".into(), port.to_string().into())],
            &ctx,
        )
        .await
        .unwrap();
        cmd.args(["mcp", "--stdio"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd.spawn().unwrap();
        let client = ()
            .serve(AsyncRwTransport::new_client(
                child.stdout.take().unwrap(),
                child.stdin.take().unwrap(),
            ))
            .await
            .unwrap();
        let tools = client.peer().list_all_tools().await.unwrap();
        assert!(tools.iter().any(|t| t.name == "graphit_ast_source"));
        assert!(tools.iter().any(|t| t.name == "graphit_knowledge_ask"));
        let source = client
            .peer()
            .call_tool(
                CallToolRequestParams::new("graphit_ast_source")
                    .with_arguments(json!({"path":"raw"}).as_object().unwrap().clone()),
            )
            .await
            .unwrap();
        assert_eq!(
            source.content[0].as_text().unwrap().text,
            "actual native payload"
        );
        let handle = client
            .peer()
            .send_request_with_option(
                ClientRequest::CallToolRequest(rmcp::model::CallToolRequest::new(ask(json!({
                    "question":"  synthetic-secret-query β\n  ","slugs":["Paris"],
                    "model":"synthetic-secret-model;$(literal)"
                })))),
                PeerRequestOptions::with_timeout(Duration::from_secs(20)),
            )
            .await
            .unwrap();
        let final_wait = tokio::spawn(handle.await_response());
        let (mut socket, _) = tokio::time::timeout(Duration::from_secs(10), gate.accept())
            .await
            .unwrap()
            .unwrap();
        // The native child holds its terminal; the forwarded call must still be pending.
        assert!(!final_wait.is_finished());
        use tokio::io::AsyncWriteExt;
        socket.write_all(b"x").await.unwrap();
        let ServerResult::CallToolResult(result) = final_wait.await.unwrap().unwrap() else {
            panic!("native tool result required")
        };
        assert_ne!(result.is_error, Some(true));
        assert_eq!(
            toon(&result),
            json!({"answer":"synthetic-secret-answer β [[Paris]]","sources":["Paris"]})
        );
        client.cancel().await.unwrap();
        let output = cli_daemon::child_output(child, Duration::from_secs(10)).await;
        assert!(output.status.success());
        for marker in [
            "synthetic-secret-query",
            "synthetic-secret-model",
            "synthetic-secret-answer",
        ] {
            assert!(!String::from_utf8_lossy(&output.stderr).contains(marker));
        }
        daemon.stop().await.unwrap();
    });
}
fn kiro_stdio(binding: NativeBinding) {
    run(async move {
        let brand = Brand::new(env!("GRAPHIT_COMPILED_BUILD_BRAND")).unwrap();
        let f = fixture_support::fixture(
            &[
                Permission::Read(Module::Ast),
                Permission::Read(Module::Knowledge),
                Permission::MutateModule(Module::Knowledge),
            ],
            brand,
            binding,
        );
        let cancel = Cancellation::default();
        let ctx = original(&cancel);
        publish(&f, &ctx).await;
        std::os::unix::fs::symlink(
            env!("CARGO_BIN_EXE_kiro-knowledge-fixture"),
            f.temp.path().join("kiro-cli"),
        )
        .unwrap();
        let journal = f.temp.path().join("kiro-journal");
        let mut cmd = tokio::process::Command::from(command(&f));
        let mut daemon = cli_daemon::CliDaemon::start(
            f,
            binding,
            vec![
                ("KIRO_CAPTURED".into(), "literal-captured".into()),
                (
                    "KIRO_FIXTURE_MODEL".into(),
                    "literal model;$(native)".into(),
                ),
                ("KIRO_FIXTURE_MODE".into(), "stream_gate".into()),
                (
                    "KIRO_FIXTURE_JOURNAL".into(),
                    journal.clone().into_os_string(),
                ),
            ],
            &ctx,
        )
        .await
        .unwrap();
        cmd.args(["mcp", "--stdio"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd.spawn().unwrap();
        let client = ()
            .serve(AsyncRwTransport::new_client(
                child.stdout.take().unwrap(),
                child.stdin.take().unwrap(),
            ))
            .await
            .unwrap();
        let tools = client.peer().list_all_tools().await.unwrap();
        assert!(tools.iter().any(|t| t.name == "graphit_ast_source"));
        assert!(tools.iter().any(|t| t.name == "graphit_knowledge_ask"));
        let handle = client
            .peer()
            .send_request_with_option(
                ClientRequest::CallToolRequest(rmcp::model::CallToolRequest::new(ask(json!({
                    "question":"  literal β\n  ", "slugs":["Paris"],
                    "model":"literal model;$(native)"
                })))),
                PeerRequestOptions::with_timeout(Duration::from_secs(20)),
            )
            .await
            .unwrap();
        let final_wait = tokio::spawn(handle.await_response());
        // The peer journals its streamed update, then holds the terminal until released.
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if std::fs::read_to_string(&journal)
                    .unwrap_or_default()
                    .lines()
                    .any(|line| line == "progress_sent")
                {
                    break;
                }
                assert!(
                    !final_wait.is_finished(),
                    "terminal before gated native progress"
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(!final_wait.is_finished());
        assert!(
            !std::fs::read_to_string(&journal)
                .unwrap()
                .lines()
                .any(|line| line == "terminal")
        );
        std::fs::write(journal.with_extension("finish"), b"finish").unwrap();
        let ServerResult::CallToolResult(result) = final_wait.await.unwrap().unwrap() else {
            panic!("native Kiro tool result required")
        };
        assert_ne!(result.is_error, Some(true));
        let payload = toon(&result);
        assert_eq!(
            payload,
            json!({"answer":"fresh fixture answer","sources":["Paris"]})
        );
        client.cancel().await.unwrap();
        let output = cli_daemon::child_output(child, Duration::from_secs(10)).await;
        assert!(output.status.success());
        for marker in [
            "private-kiro-fixture-session",
            "fresh fixture answer",
            "literal model;$(native)",
        ] {
            assert!(!String::from_utf8_lossy(&output.stderr).contains(marker));
        }
        daemon.stop().await.unwrap();
    });
}

#[test]
fn compiled_stdio_kiro_v3_waits_for_native_terminal() {
    kiro_stdio(NativeBinding::KiroV3);
}
#[test]
fn unoffered_ask_preserves_source_and_never_launches_child() {
    run(async {
        let brand = Brand::new(env!("GRAPHIT_COMPILED_BUILD_BRAND")).unwrap();
        let f = fixture_support::fixture(
            &[
                Permission::Read(Module::Ast),
                Permission::Read(Module::Knowledge),
            ],
            brand,
            NativeBinding::Codex,
        );
        let cancel = Cancellation::default();
        let ctx = original(&cancel);
        let marker = f.temp.path().join("child-ran");
        peer(
            &f,
            json!({"kind":"wire","protocol":"codex","frames":[],
                "checks":{},"gate":null,"marker":marker,"exit":0}),
        );
        // No attach means the actual service offers no Ask capability.
        let (served, record) = serve(&f, &ctx).await;
        let proxy = SourceProxy::new(
            f.paths.clone(),
            record.address(),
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
                Duration::from_secs(10),
            ),
            Some((f.projects[0].0.root(), Some("main"))),
            &ctx,
        )
        .await
        .unwrap();
        let (local, remote) = tokio::io::duplex(65536);
        let (read, write) = tokio::io::split(remote);
        let owner = proxy.clone();
        let joined = tokio::spawn(async move { owner.serve_stream(read, write).await });
        let client = ().serve(local).await.unwrap();
        assert!(
            !client
                .peer()
                .list_all_tools()
                .await
                .unwrap()
                .iter()
                .any(|t| t.name == "graphit_knowledge_ask")
        );
        // Offered Ask selection denials are exercised separately. An unoffered
        // tool fails at the actual MCP catalogue boundary before input validation.
        let error = client
            .peer()
            .call_tool(ask(json!({"question":"q","slugs":["Paris"],"model":"m"})))
            .await
            .unwrap_err();
        let rmcp::ServiceError::McpError(error) = error else {
            panic!("unoffered Ask must return a typed MCP error");
        };
        assert_eq!(error.code, rmcp::model::ErrorCode::METHOD_NOT_FOUND);
        let source = client
            .peer()
            .call_tool(
                CallToolRequestParams::new("graphit_ast_source")
                    .with_arguments(json!({"path":"raw"}).as_object().unwrap().clone()),
            )
            .await
            .unwrap();
        assert_eq!(
            source.content[0].as_text().unwrap().text,
            "actual native payload"
        );
        assert!(!marker.exists());
        client.cancel().await.unwrap();
        joined.await.unwrap().unwrap();
        proxy.shutdown().await.unwrap();
        stop(&f, served, &record, ctx.snapshot()).await;
    });
}

#[test]
fn offered_ask_auth_and_selection_denials_are_real_and_do_not_launch_child() {
    run(async {
        for denied in [false, true] {
            let brand = Brand::new(env!("GRAPHIT_COMPILED_BUILD_BRAND")).unwrap();
            let mut permissions = vec![
                Permission::Read(Module::Ast),
                Permission::MutateModule(Module::Knowledge),
            ];
            if !denied {
                permissions.push(Permission::Read(Module::Knowledge));
            }
            let mut f = fixture_support::fixture(&permissions, brand, NativeBinding::Codex);
            let cancel = Cancellation::default();
            let ctx = original(&cancel);
            publish(&f, &ctx).await;
            let marker = f.temp.path().join("child-ran");
            peer(
                &f,
                json!({"kind":"wire","protocol":"codex","frames":[],
                "checks":{},"gate":null,"marker":marker,"exit":0}),
            );
            attach(&mut f, &ctx, vec![]).await;
            let (served, record) = serve(&f, &ctx).await;
            let proxy = SourceProxy::new(
                f.paths.clone(),
                record.address(),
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
                    Duration::from_secs(10),
                ),
                Some((f.projects[0].0.root(), None)),
                &ctx,
            )
            .await
            .unwrap();
            let (local, remote) = tokio::io::duplex(65536);
            let (read, write) = tokio::io::split(remote);
            let owner = proxy.clone();
            let joined = tokio::spawn(async move { owner.serve_stream(read, write).await });
            let client = ().serve(local).await.unwrap();
            assert!(
                client
                    .peer()
                    .list_all_tools()
                    .await
                    .unwrap()
                    .iter()
                    .any(|t| t.name == "graphit_knowledge_ask")
            );
            let cases = if denied {
                vec![json!({"question":"q","slugs":["Paris"],"model":"m"})]
            } else {
                vec![
                    json!({"question":"q","slugs":["missing"],"model":"m"}),
                    json!({"question":"q","slugs":["Paris"],"model":"m","project":"/foreign"}),
                ]
            };
            for args in cases {
                let result = client.peer().call_tool(ask(args)).await.unwrap();
                assert_eq!(result.is_error, Some(true));
                assert!(toon(&result)["error"]["code"].is_string());
            }
            assert!(!marker.exists());
            client.cancel().await.unwrap();
            joined.await.unwrap().unwrap();
            proxy.shutdown().await.unwrap();
            stop(&f, served, &record, ctx.snapshot()).await;
        }
    });
}
#[test]
fn cancellation_eof_deadline_and_shutdown_keep_owned_cleanup() {
    run(async {
        for mode in ["cancel", "eof", "deadline", "shutdown"] {
            let brand = Brand::new(env!("GRAPHIT_COMPILED_BUILD_BRAND")).unwrap();
            let mut f = fixture_support::fixture(
                &[
                    Permission::Read(Module::Ast),
                    Permission::Read(Module::Knowledge),
                    Permission::MutateModule(Module::Knowledge),
                ],
                brand,
                NativeBinding::Codex,
            );
            let cancel = Cancellation::default();
            let ctx = original(&cancel);
            publish(&f, &ctx).await;
            let gate = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = gate.local_addr().unwrap().port();
            peer(
                &f,
                json!({"kind":"wire","protocol":"codex",
                "frames":[r#"{"type":"turn.started"}"#,terminal()],
                "checks":{},"gate":{"before":1,"send":"w","expect":null},"marker":null,"exit":0}),
            );
            attach(
                &mut f,
                &ctx,
                vec![("GATE_PORT".into(), port.to_string().into())],
            )
            .await;
            let (served, record) = serve(&f, &ctx).await;
            let proxy = SourceProxy::new(
                f.paths.clone(),
                record.address(),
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
                    if mode == "deadline" {
                        Duration::from_secs(2)
                    } else {
                        Duration::from_secs(10)
                    },
                ),
                Some((f.projects[0].0.root(), None)),
                &ctx,
            )
            .await
            .unwrap();
            let (local, remote) = tokio::io::duplex(65536);
            let (read, write) = tokio::io::split(remote);
            let owner = proxy.clone();
            let joined = tokio::spawn(async move { owner.serve_stream(read, write).await });
            let mut client = Some(().serve(local).await.unwrap());
            let handle = client
                .as_ref()
                .unwrap()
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
                        panic!("native tool response")
                    };
                    assert_eq!(result.is_error, Some(true));
                    assert!(
                        !serde_json::to_string(&result)
                            .unwrap()
                            .contains("must-not-be-an-answer")
                    );
                }
                "shutdown" => {
                    {
                        let waiter = proxy.shutdown();
                        tokio::pin!(waiter);
                        let first = std::future::poll_fn(|cx| {
                            std::task::Poll::Ready(waiter.as_mut().poll(cx))
                        })
                        .await;
                        // The proxy owns forwarding workers; the Source owns its
                        // native child. Proxy cleanup may already have completed.
                        // If pending, dropping this waiter must still leave joinable custody.
                        if let std::task::Poll::Ready(result) = first {
                            result.unwrap();
                        }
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
            use tokio::io::AsyncReadExt;
            let mut bytes = Vec::new();
            tokio::time::timeout(Duration::from_secs(5), socket.read_to_end(&mut bytes))
                .await
                .unwrap()
                .unwrap();
            // accept proves the native child connected. Cancellation may kill it
            // before its subsequent write; both tails are legal after the Source
            // has joined its child and this read has observed actual socket EOF.
            assert!(
                bytes.is_empty() || bytes == b"w",
                "{mode}: unexpected native gate tail {bytes:?}"
            );
        }
    });
}
