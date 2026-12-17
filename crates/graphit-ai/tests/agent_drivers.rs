//! Driver tests against a fake agent CLI: argv, trust flags, stream decoding, permissions and
//! model listing for each protocol. No network and no real model.
use graphit_ai::agent::{self, Access, Error, Event, Launch, McpServer, Model};
use graphit_core::{file_io::SnapshotContext, file_lock::Cancellation};
use graphit_hub::{NativeBinding, agents::Protocol};
use graphit_process::Limits;
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const FIXTURE: &str = env!("CARGO_BIN_EXE_ai-agent-fixture");

struct Fake {
    dir: tempfile::TempDir,
}
impl Fake {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().expect("tempdir"),
        }
    }
    fn log(&self) -> PathBuf {
        self.dir.path().join("log.jsonl")
    }
    fn entries(&self) -> Vec<Value> {
        std::fs::read_to_string(self.log())
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).expect("log line"))
            .collect()
    }
    fn args(&self) -> Vec<String> {
        serde_json::from_value(self.entries()[0]["args"].clone()).expect("args")
    }
    fn launch(&self, binding: NativeBinding, mode: &str) -> Launch {
        Launch {
            binding,
            program: PathBuf::from(FIXTURE),
            cwd: self.dir.path().to_owned(),
            environment: vec![
                ("FAKE_AGENT".into(), mode.into()),
                ("FAKE_AGENT_LOG".into(), self.log().into_os_string()),
            ],
            access: Access::ReadOnly,
            model: None,
            resume: None,
            instructions: None,
            mcp: None,
            tools: None,
            agent: None,
            isolated: false,
            limits: limits(),
        }
    }
}

fn limits() -> Limits {
    Limits {
        stdin_bytes: 1 << 20,
        stdout_bytes: 1 << 24,
        stderr_bytes: 1 << 20,
        termination_grace: Duration::from_millis(100),
        cleanup: Duration::from_secs(5),
    }
}
fn original() -> SnapshotContext {
    SnapshotContext::new(
        Instant::now() + Duration::from_secs(30),
        Cancellation::default(),
    )
}
fn mcp() -> McpServer {
    McpServer {
        command: PathBuf::from("/opt/graphit"),
        args: vec!["mcp".into()],
        env: vec![("GRAPHIT_GLOBAL_DIR".into(), "/srv/g".into())],
    }
}

async fn run(launch: &Launch, prompt: &str) -> (Result<agent::Outcome, Error>, Vec<Event>) {
    let mut events = Vec::new();
    let result = agent::run(launch, prompt, &original(), &mut |event| {
        events.push(event);
        Ok(())
    })
    .await;
    (result, events)
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

#[test]
fn every_driver_has_a_command_line_and_trust_flags() {
    let fake = Fake::new();
    for binding in agent::drivable() {
        let launch = fake.launch(binding, "acp");
        let (args, _) = agent::command(&launch, "q").expect("command");
        let driver = &binding.spec().driver;
        let args: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(
            args.starts_with(&strings(driver.trust)),
            "{binding:?} passes its trust options first"
        );
        if driver.protocol == Some(Protocol::Acp) {
            assert_eq!(
                args[driver.trust.len()..],
                strings(driver.argv),
                "{binding:?}"
            );
        }
    }
    // The trust facts from the vendors' docs.
    let args = |binding| {
        agent::command(&fake.launch(binding, "acp"), "q")
            .expect("command")
            .0
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        args(NativeBinding::Devin),
        strings(&["--respect-workspace-trust", "false", "acp"])
    );
    assert_eq!(
        args(NativeBinding::KiroV3),
        strings(&["acp", "--agent-engine=v3"])
    );
    assert_eq!(args(NativeBinding::Junie), strings(&["--acp", "true"]));
    assert_eq!(
        args(NativeBinding::Droid),
        strings(&["exec", "--output-format", "acp"])
    );
    assert_eq!(args(NativeBinding::Vibe), Vec::<String>::new());
    assert_eq!(NativeBinding::Vibe.spec().driver.program, Some("vibe-acp"));
    for binding in [
        NativeBinding::Zed,
        NativeBinding::Warp,
        NativeBinding::Crush,
    ] {
        assert!(!binding.has_driver());
        assert!(matches!(
            agent::command(&fake.launch(binding, "acp"), "q"),
            Err(Error::Unsupported(_))
        ));
    }
}

#[tokio::test]
async fn acp_streams_text_and_tools_and_refuses_edits_when_read_only() {
    let fake = Fake::new();
    let mut launch = fake.launch(NativeBinding::Copilot, "acp");
    launch.model = Some("deep".into());
    launch.mcp = Some(mcp());
    launch.tools = Some(vec!["ast_search".into()]);
    launch.instructions = Some("Job text".into());
    let (result, events) = run(&launch, "the question").await;
    let outcome = result.expect("turn");
    assert_eq!(outcome.answer, "Hello world");
    assert_eq!(outcome.session.as_deref(), Some("s-1"));
    assert_eq!(events[0], Event::Session { id: "s-1".into() });
    assert!(events.contains(&Event::Thinking {
        text: "thinking".into()
    }));
    assert!(events.contains(&Event::ToolResult {
        id: "e1".into(),
        output: json!({"ok": false}),
        is_error: true
    }));
    assert!(events.iter().any(|e| matches!(e, Event::ToolCall { id, title, .. } if id == "g1" && title == "mcp__graphit__ast_search")));
    let log = fake.entries();
    assert_eq!(fake.args(), strings(&["--acp"]));
    let new = log
        .iter()
        .find(|e| e["method"] == "session/new")
        .expect("session/new");
    assert_eq!(new["params"]["cwd"], json!(fake.dir.path()));
    assert_eq!(
        new["params"]["mcpServers"],
        json!([{"name": "graphit", "command": "/opt/graphit", "args": ["mcp"],
            "env": [{"name": "GRAPHIT_GLOBAL_DIR", "value": "/srv/g"}]}])
    );
    let config = log
        .iter()
        .find(|e| e["method"] == "session/set_config_option")
        .expect("model");
    assert_eq!(config["params"]["configId"], "model");
    assert_eq!(config["params"]["value"], "deep");
    let mode = log
        .iter()
        .find(|e| e["method"] == "session/set_mode")
        .expect("mode");
    assert_eq!(mode["params"]["modeId"], "ask");
    let prompt = log
        .iter()
        .find(|e| e["method"] == "session/prompt")
        .expect("prompt");
    assert_eq!(
        prompt["params"]["prompt"][0]["text"],
        "Job text\n\n---\n\nthe question"
    );
    let answer = |call: &str| {
        log.iter()
            .find(|e| e["permission"] == call)
            .map(|e| e["answer"]["outcome"]["optionId"].clone())
    };
    assert_eq!(answer("e1"), Some(json!("no")), "edits are refused");
    assert_eq!(
        answer("g1"),
        Some(json!("yes")),
        "the run's Graphit tools are allowed"
    );
}

#[tokio::test]
async fn acp_write_runs_allow_tools_and_keep_the_agent_mode() {
    let fake = Fake::new();
    let mut launch = fake.launch(NativeBinding::OpenCode, "acp");
    launch.access = Access::Write;
    let (result, _) = run(&launch, "q").await;
    result.expect("turn");
    let log = fake.entries();
    assert!(!log.iter().any(|e| e["method"] == "session/set_mode"));
    assert!(
        log.iter()
            .any(|e| e["permission"] == "e1" && e["answer"]["outcome"]["optionId"] == "yes")
    );
}

#[tokio::test]
async fn acp_resume_loads_the_session_and_skips_the_replay() {
    let fake = Fake::new();
    let mut launch = fake.launch(NativeBinding::KiroV3, "acp");
    launch.resume = Some("s-9".into());
    launch.instructions = Some("not repeated".into());
    let (result, events) = run(&launch, "follow-up").await;
    assert_eq!(result.expect("turn").answer, "Hello world");
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::Text { text } if text.contains("replayed")))
    );
    let log = fake.entries();
    let load = log
        .iter()
        .find(|e| e["method"] == "session/load")
        .expect("load");
    assert_eq!(load["params"]["sessionId"], "s-9");
    let prompt = log
        .iter()
        .find(|e| e["method"] == "session/prompt")
        .expect("prompt");
    assert_eq!(prompt["params"]["prompt"][0]["text"], "follow-up");
}

#[tokio::test]
async fn acp_failures_carry_the_agents_words() {
    let fake = Fake::new();
    let mut launch = fake.launch(NativeBinding::Goose, "acp");
    launch.model = Some("gpt-x".into());
    match run(&launch, "q").await.0 {
        Err(Error::Agent(message)) => assert!(
            message.contains("does not offer the model gpt-x"),
            "{message}"
        ),
        other => panic!("unexpected {other:?}"),
    }
    let launch = fake.launch(NativeBinding::Goose, "acp");
    match run(&launch, "please refuse").await.0 {
        Err(Error::Agent(message)) => {
            assert!(message.contains("authentication required"), "{message}")
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn kimi_runs_with_workspace_trust() {
    let fake = Fake::new();
    run(&fake.launch(NativeBinding::Kimi, "acp"), "q")
        .await
        .0
        .expect("turn");
    assert_eq!(fake.entries()[0]["trust"], "1");
}

#[tokio::test]
async fn acp_models_come_from_the_model_option() {
    let fake = Fake::new();
    let launch = fake.launch(NativeBinding::Copilot, "acp");
    let models = agent::models(
        NativeBinding::Copilot,
        &launch.program,
        &launch.cwd,
        &launch.environment,
        false,
        limits(),
        &original(),
    )
    .await
    .expect("models");
    assert_eq!(
        models,
        vec![
            Model {
                id: "fast".into(),
                name: "Fast".into()
            },
            Model {
                id: "deep".into(),
                name: "Deep".into()
            }
        ]
    );
}

#[tokio::test]
async fn listing_commands_and_defaults_give_models() {
    let fake = Fake::new();
    let list = |binding, mode: &'static str| {
        let launch = fake.launch(binding, mode);
        async move {
            agent::models(
                binding,
                &launch.program,
                &launch.cwd,
                &launch.environment,
                false,
                limits(),
                &original(),
            )
            .await
            .expect("models")
        }
    };
    let codex = list(NativeBinding::Codex, "models").await;
    assert_eq!(
        codex,
        vec![Model {
            id: "gpt-a".into(),
            name: "GPT A".into()
        }]
    );
    assert_eq!(fake.args(), strings(&["debug", "models"]));
    let opencode = list(NativeBinding::OpenCode, "lines").await;
    assert_eq!(
        opencode.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        ["openai/gpt-a", "anthropic/sonnet"]
    );
    let claude = list(NativeBinding::Claude, "none").await;
    assert_eq!(
        claude.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        ["sonnet", "opus", "haiku"]
    );
    assert!(
        list(NativeBinding::Amp, "none").await.is_empty(),
        "Amp offers its own default only"
    );
    let pi = agent::parse_models(
        graphit_hub::agents::ModelFormat::PiTable,
        "provider   model        context\nanthropic  claude-x     200k\nopenai     gpt-a        128k\n",
    );
    assert_eq!(
        pi.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        ["anthropic/claude-x", "openai/gpt-a"]
    );
}

#[tokio::test]
async fn claude_read_only_runs_pass_permissions_mcp_and_decode_the_stream() {
    let fake = Fake::new();
    let mut launch = fake.launch(NativeBinding::Claude, "claude");
    launch.model = Some("opus".into());
    launch.instructions = Some("Job".into());
    launch.mcp = Some(mcp());
    launch.tools = Some(vec!["ast_search".into(), "memory_get".into()]);
    let (result, events) = run(&launch, "why").await;
    let outcome = result.expect("turn");
    assert_eq!(outcome.answer, "answer to why");
    assert_eq!(outcome.session.as_deref(), Some("c-1"));
    assert_eq!(fake.entries()[1]["stdin"], "why");
    let config = json!({"mcpServers": {"graphit": {"command": "/opt/graphit", "args": ["mcp"],
        "env": {"GRAPHIT_GLOBAL_DIR": "/srv/g"}}}})
    .to_string();
    assert_eq!(
        fake.args(),
        strings(&[
            "-p",
            "--output-format",
            "stream-json",
            "--verbose",
            "--model",
            "opus",
            "--append-system-prompt",
            "Job",
            "--mcp-config",
            &config,
            "--strict-mcp-config",
            "--permission-mode",
            "dontAsk",
            "--tools",
            "Read,Grep,Glob",
            "--allowedTools",
            "Read,Grep,Glob,mcp__graphit__ast_search,mcp__graphit__memory_get",
        ])
    );
    assert_eq!(
        events,
        vec![
            Event::Session { id: "c-1".into() },
            Event::Thinking {
                text: "look it up".into()
            },
            Event::ToolCall {
                id: "t1".into(),
                title: "ast_search".into(),
                input: json!({"query": "x"})
            },
            Event::ToolResult {
                id: "t1".into(),
                output: json!("found"),
                is_error: false
            },
            Event::Text {
                text: "answer to why".into()
            },
        ],
        "subagent messages and banner lines are left out"
    );
}

#[tokio::test]
async fn claude_role_runs_resume_with_their_agent_and_accept_edits() {
    let fake = Fake::new();
    let mut launch = fake.launch(NativeBinding::Claude, "claude");
    launch.access = Access::Write;
    launch.resume = Some("c-0".into());
    launch.agent = Some("graphit-scribe".into());
    run(&launch, "go").await.0.expect("turn");
    assert_eq!(
        fake.args(),
        strings(&[
            "-p",
            "--output-format",
            "stream-json",
            "--verbose",
            "--resume",
            "c-0",
            "--agent",
            "graphit-scribe",
            "--permission-mode",
            "acceptEdits",
            "--allowedTools",
            "mcp__graphit",
        ])
    );
}

#[tokio::test]
async fn amp_speaks_the_claude_stream_and_continues_threads() {
    let fake = Fake::new();
    let mut launch = fake.launch(NativeBinding::Amp, "claude");
    launch.resume = Some("T-1".into());
    launch.mcp = Some(mcp());
    launch.instructions = Some("Job".into());
    let (result, _) = run(&launch, "q").await;
    assert_eq!(result.expect("turn").answer, "answer to q");
    let config = json!({"graphit": {"command": "/opt/graphit", "args": ["mcp"],
        "env": {"GRAPHIT_GLOBAL_DIR": "/srv/g"}}})
    .to_string();
    assert_eq!(
        fake.args(),
        strings(&[
            "threads",
            "continue",
            "T-1",
            "-x",
            "--stream-json",
            "--mcp-config",
            &config
        ])
    );
}

#[tokio::test]
async fn codex_runs_read_only_with_explicit_mcp_and_keeps_the_last_message() {
    let fake = Fake::new();
    let mut launch = fake.launch(NativeBinding::Codex, "codex");
    launch.model = Some("gpt-a".into());
    launch.mcp = Some(mcp());
    launch.instructions = Some("say \"hi\"".into());
    launch.resume = Some("x-0".into());
    let (result, events) = run(&launch, "q").await;
    let outcome = result.expect("turn");
    assert_eq!(outcome.answer, "final");
    assert_eq!(outcome.session.as_deref(), Some("x-1"));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::ToolCall { title, .. } if title == "memory_search"))
    );
    assert_eq!(
        fake.args(),
        strings(&[
            "exec",
            "--json",
            "--skip-git-repo-check",
            "--sandbox",
            "read-only",
            "--model",
            "gpt-a",
            "-c",
            r#"developer_instructions="say \"hi\"""#,
            "-c",
            r#"mcp_servers.graphit.command="/opt/graphit""#,
            "-c",
            r#"mcp_servers.graphit.args=["mcp"]"#,
            "-c",
            r#"mcp_servers.graphit.env={"GRAPHIT_GLOBAL_DIR"="/srv/g"}"#,
            "resume",
            "x-0",
            "-",
        ])
    );
    let mut launch = fake.launch(NativeBinding::Codex, "codex");
    launch.access = Access::Write;
    match run(&launch, "please fail").await.0 {
        Err(Error::Agent(message)) => assert_eq!(message, "model unavailable"),
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn pi_streams_json_deltas() {
    let fake = Fake::new();
    let mut launch = fake.launch(NativeBinding::Pi, "pi");
    launch.resume = Some("p-0".into());
    let (result, events) = run(&launch, "q").await;
    assert_eq!(result.expect("turn").answer, "hello");
    assert!(events.contains(&Event::ToolResult {
        id: "k".into(),
        output: json!("text"),
        is_error: false
    }));
    assert_eq!(
        fake.args(),
        strings(&[
            "--approve",
            "-p",
            "--mode",
            "json",
            "--session",
            "p-0",
            "--exclude-tools",
            "bash,edit,write",
            "q"
        ])
    );
}

#[tokio::test]
async fn failures_and_cancellation_are_reported() {
    let fake = Fake::new();
    match run(&fake.launch(NativeBinding::Claude, "fail"), "q")
        .await
        .0
    {
        Err(Error::Agent(message)) => assert!(message.contains("not signed in"), "{message}"),
        other => panic!("unexpected {other:?}"),
    }
    let cancellation = Cancellation::default();
    let original = SnapshotContext::new(
        Instant::now() + Duration::from_secs(30),
        cancellation.clone(),
    );
    let launch = fake.launch(NativeBinding::Codex, "hang");
    let started = Instant::now();
    let canceller = async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        cancellation.cancel();
    };
    let mut ignore = |_: Event| -> std::io::Result<()> { Ok(()) };
    let (result, ()) = tokio::join!(agent::run(&launch, "q", &original, &mut ignore), canceller);
    assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
    assert!(started.elapsed() < Duration::from_secs(10));
    let launch = fake.launch(NativeBinding::Copilot, "hang");
    let original = SnapshotContext::new(
        Instant::now() + Duration::from_millis(300),
        Cancellation::default(),
    );
    let result = agent::run(&launch, "q", &original, &mut ignore).await;
    assert!(matches!(result, Err(Error::TimedOut)), "{result:?}");
}

#[test]
fn resolve_finds_the_first_installed_executable() {
    let dir = tempfile::tempdir().expect("dir");
    // `which` finds `name.exe` on Windows.
    let executable = |name: &str| {
        dir.path()
            .join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
    };
    let link = |name: &str| {
        #[cfg(unix)]
        std::os::unix::fs::symlink(FIXTURE, executable(name)).expect("link");
        #[cfg(not(unix))]
        std::fs::copy(FIXTURE, executable(name)).expect("copy");
    };
    link("agent");
    let path: Vec<(OsString, OsString)> = vec![("PATH".into(), dir.path().into())];
    let found = agent::resolve(NativeBinding::Cursor, &path, Path::new("/"));
    assert_eq!(
        found,
        Some(executable("agent")),
        "the `agent` alias of cursor-agent"
    );
    assert_eq!(
        agent::resolve(NativeBinding::Vibe, &path, Path::new("/")),
        None
    );
    link("vibe-acp");
    assert_eq!(
        agent::resolve(NativeBinding::Vibe, &path, Path::new("/")),
        Some(executable("vibe-acp"))
    );
    assert_eq!(
        agent::resolve(NativeBinding::Zed, &path, Path::new("/")),
        None
    );
}

/// Startup and model listing against the agent CLIs installed on this machine, with a scratch
/// HOME (no model calls). Run with `GRAPHIT_AGENT_PROBE_HOME=<dir> … -- --ignored real_clis`.
#[tokio::test]
#[ignore = "needs installed agent CLIs"]
async fn real_clis_start_and_list_models() {
    let home = std::env::var_os("GRAPHIT_AGENT_PROBE_HOME").expect("scratch HOME");
    let path = std::env::var_os("PATH").unwrap_or_default();
    let environment: Vec<(OsString, OsString)> =
        vec![("HOME".into(), home.clone()), ("PATH".into(), path)];
    let cwd = PathBuf::from(&home);
    for binding in [
        NativeBinding::Claude,
        NativeBinding::Codex,
        NativeBinding::Cursor,
        NativeBinding::Antigravity,
        NativeBinding::KiroV3,
        NativeBinding::OpenCode,
    ] {
        let Some(program) = agent::resolve(binding, &environment, &cwd) else {
            println!("{binding:?}: not installed");
            continue;
        };
        let original = SnapshotContext::new(
            Instant::now() + Duration::from_secs(40),
            Cancellation::default(),
        );
        match agent::models(
            binding,
            &program,
            &cwd,
            &environment,
            false,
            limits(),
            &original,
        )
        .await
        {
            Ok(models) => println!(
                "{binding:?} ({}): {} models, first {:?}",
                program.display(),
                models.len(),
                models
                    .iter()
                    .take(3)
                    .map(|m| m.id.as_str())
                    .collect::<Vec<_>>()
            ),
            Err(error) => println!("{binding:?} ({}): {error}", program.display()),
        }
    }
}
