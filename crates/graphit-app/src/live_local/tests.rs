#![cfg(unix)]
use super::*;
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;

/// A stand-in for the agent CLI: records its arguments, then prints Claude Code stream-json.
fn fake_agent(dir: &std::path::Path, body: &str) -> PathBuf {
    let path = dir.join("fake-claude");
    std::fs::write(
        &path,
        format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$0.args\"\ncat > \"$0.prompt\"\n{body}\n"),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}
const ANSWER: &str = r#"cat <<'JSON'
{"type":"system","subtype":"init","session_id":"native-1","model":"claude-sonnet"}
{"type":"assistant","session_id":"native-1","message":{"role":"assistant","model":"claude-sonnet","content":[{"type":"thinking","thinking":"Find the code first.","signature":"sig"},{"type":"tool_use","id":"call-1","name":"mcp__graphit__graphit_ast_search","input":{"query":"retry","project":"P1"}}]}}
{"type":"user","session_id":"native-1","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"call-1","content":[{"type":"text","text":"retry in pay.go:12"}],"is_error":false}]}}
{"type":"assistant","session_id":"native-1","message":{"role":"assistant","model":"claude-sonnet","content":[{"type":"text","text":"Retries live in [pay.go:12](graphit:file/P1/pay.go#L12)."}]}}
{"type":"result","subtype":"success","is_error":false,"duration_ms":5,"duration_api_ms":4,"num_turns":2,"session_id":"native-1","result":"Retries live in pay.go."}
JSON"#;

fn live(program: PathBuf) -> LiveLocal {
    let agent = AgentAvailability::capture(
        NativeBinding::Claude,
        program.to_str(),
        std::env::vars_os().collect(),
        program.parent().unwrap(),
    )
    .unwrap();
    LiveLocal::new(Launcher {
        binding: NativeBinding::Claude,
        agent: Some(Arc::new(agent)),
        mcp: McpServer {
            command: PathBuf::from("/usr/bin/graphit"),
            args: vec!["mcp".into()],
            env: vec![("GRAPHIT_GLOBAL_DIR".into(), "/tmp/install".into())],
        },
        turn_timeout: Duration::from_secs(30),
        semantic: Arc::new(|| false),
    })
}
fn source(dir: &std::path::Path, id: &str) -> Source {
    Source {
        id: id.into(),
        version: "main".into(),
        name: format!("system-{id}"),
        dir: dir.to_owned(),
    }
}
fn create(id: &str, sources: &[&str], model: &str) -> CreateRequest {
    CreateRequest {
        request_id: id.into(),
        sources: sources
            .iter()
            .map(|id| ProjectSelection {
                project_id: (*id).into(),
                project_version: "main".into(),
            })
            .collect(),
        contexts: Vec::new(),
        binding: NativeBinding::Claude,
        model: model.into(),
        title: None,
        prompt: "Where are retries?".into(),
    }
}
/// Wait until the session has finished `turns` turns.
async fn settled(live: &LiveLocal, id: &str, turns: usize) -> Replay {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let (replay, mut changed) = live.observe(id, 0).unwrap();
        let done = replay
            .events
            .iter()
            .filter(|e| matches!(e.data, EventData::TurnDone { .. }))
            .count();
        if done >= turns && replay.session.state != SessionState::Running {
            return replay;
        }
        assert!(Instant::now() < deadline, "turn never finished: {replay:?}");
        let _ = tokio::time::timeout(Duration::from_millis(200), changed.changed()).await;
    }
}

#[tokio::test]
async fn a_turn_runs_the_agent_read_only_over_the_chosen_systems_and_records_its_transcript() {
    let dir = tempfile::tempdir().unwrap();
    let program = fake_agent(dir.path(), ANSWER);
    let live = live(program.clone());
    let agents = live.agents().await;
    assert_eq!(agents[0].info.binding, NativeBinding::Claude);
    assert!(agents[0].info.available);
    let models: Vec<_> = agents[0].models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(models, ["sonnet", "opus", "haiku"]);
    let resolve = |s: &ProjectSelection| Some(source(dir.path(), &s.project_id));
    let session = live
        .create(create("s1", &["P1", "P2"], "sonnet"), resolve)
        .unwrap();
    assert_eq!(session.artifacts.len(), 2);
    let replay = settled(&live, "s1", 1).await;
    let kinds: Vec<_> = replay
        .events
        .iter()
        .map(|e| serde_json::to_value(&e.data).unwrap()["type"].clone())
        .collect();
    assert_eq!(
        kinds,
        [
            "state",
            "prompt",
            "thinking",
            "tool_use",
            "tool_result",
            "text",
            "turn_done",
            "state"
        ]
    );
    assert!(replay.events.iter().any(|e| matches!(&e.data,
        EventData::ToolUse { title, input, .. } if title == "graphit_ast_search" && input["project"] == "P1")));
    assert!(matches!(
        replay.events[6].data,
        EventData::TurnDone {
            outcome: TurnOutcome::Completed,
            ..
        }
    ));
    assert_eq!(replay.session.state, SessionState::Ready);

    let args = std::fs::read_to_string(program.with_extension("args")).unwrap();
    let args: Vec<&str> = args.lines().collect();
    let after = |flag: &str| args[args.iter().position(|a| *a == flag).unwrap() + 1];
    assert!(args.contains(&"--strict-mcp-config"));
    assert_eq!(after("--tools"), "Read,Grep,Glob");
    assert_eq!(after("--permission-mode"), "dontAsk");
    assert_eq!(after("--model"), "sonnet");
    let allowed = after("--allowedTools");
    for read in [
        "graphit_ast_search",
        "graphit_knowledge_search",
        "graphit_memory_search",
        "graphit_task_get",
    ] {
        assert!(
            allowed.contains(&format!("mcp__graphit__{read}")),
            "{read}: {allowed}"
        );
    }
    for write in [
        "graphit_task_save",
        "graphit_task_note",
        "graphit_memory_save",
        "graphit_memory_delete",
    ] {
        assert!(!allowed.contains(write), "{write} must not be allowed");
    }
    let mcp: Value = serde_json::from_str(after("--mcp-config")).unwrap();
    assert_eq!(mcp["mcpServers"]["graphit"]["args"], json!(["mcp"]));
    assert_eq!(
        mcp["mcpServers"]["graphit"]["env"]["GRAPHIT_GLOBAL_DIR"],
        "/tmp/install"
    );
    // The instructions span lines; the recorded arguments are one per line.
    let all = args.join("\n");
    assert!(all.contains("project id P1") && all.contains("project id P2"));
    assert!(all.contains("graphit:symbol/") && all.contains("Memory (`graphit_memory_*`)"));
    assert!(
        all.contains("mode: fts"),
        "no model: the agent is told to search by words"
    );
    assert!(!args.contains(&"--resume"));
    assert_eq!(
        std::fs::read_to_string(program.with_extension("prompt")).unwrap(),
        "Where are retries?"
    );

    // A follow-up continues the agent's own conversation.
    live.send(
        "s1",
        SendRequest {
            turn_id: "t2".into(),
            text: "And the backoff?".into(),
        },
    )
    .unwrap();
    settled(&live, "s1", 2).await;
    let args = std::fs::read_to_string(program.with_extension("args")).unwrap();
    assert!(args.contains("--resume\nnative-1"), "{args}");
}

#[tokio::test]
async fn failures_cancel_and_close_are_recorded_and_bad_requests_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let resolve = |s: &ProjectSelection| Some(source(dir.path(), &s.project_id));
    let failing = live(fake_agent(dir.path(), "echo boom >&2; exit 3"));
    failing
        .create(create("f1", &["P1"], "opus"), resolve)
        .unwrap();
    let replay = settled(&failing, "f1", 1).await;
    assert!(replay.events.iter().any(|e| matches!(
        e.data,
        EventData::Error {
            code: FailureCode::Native
        }
    )));
    assert!(replay.events.iter().any(|e| matches!(
        e.data,
        EventData::TurnDone {
            outcome: TurnOutcome::Failed,
            ..
        }
    )));
    assert_eq!(
        replay.session.state,
        SessionState::Ready,
        "a failed turn can be retried"
    );

    let slow = live(fake_agent(dir.path(), "sleep 20"));
    slow.create(create("c1", &["P1"], "haiku"), resolve)
        .unwrap();
    assert!(matches!(
        slow.send(
            "c1",
            SendRequest {
                turn_id: "t2".into(),
                text: "again".into()
            }
        ),
        Err(LiveLocalError::Busy)
    ));
    slow.cancel("c1").unwrap();
    let replay = settled(&slow, "c1", 1).await;
    assert!(replay.events.iter().any(|e| matches!(
        e.data,
        EventData::TurnDone {
            outcome: TurnOutcome::Cancelled,
            ..
        }
    )));

    let closed = slow.close("c1").unwrap();
    assert_eq!(closed.state, SessionState::Closed);
    assert!(matches!(
        slow.send(
            "c1",
            SendRequest {
                turn_id: "t3".into(),
                text: "more".into()
            }
        ),
        Err(LiveLocalError::Closed)
    ));
    assert!(matches!(
        slow.observe("missing", 0),
        Err(LiveLocalError::NotFound)
    ));
    assert!(matches!(
        slow.create(create("b2", &[], "sonnet"), resolve),
        Err(LiveLocalError::Invalid)
    ));
    assert!(matches!(
        slow.create(create("b3", &["P9"], "sonnet"), |_| None),
        Err(LiveLocalError::Invalid)
    ));
    let none = LiveLocal::new(Launcher {
        binding: NativeBinding::Zed,
        agent: Some(Arc::new(
            AgentAvailability::capture(NativeBinding::Zed, None, Vec::new(), dir.path()).unwrap(),
        )),
        mcp: McpServer::default(),
        turn_timeout: Duration::from_secs(1),
        semantic: Arc::new(|| true),
    });
    let agents = none.agents().await;
    assert!(!agents[0].info.available && agents[0].models.is_empty());
    assert!(
        agents[0]
            .info
            .message
            .as_deref()
            .unwrap()
            .contains("Claude Code (claude)")
    );
    assert!(matches!(
        none.create(create("n1", &["P1"], "sonnet"), resolve),
        Err(LiveLocalError::NoAgent)
    ));
}

fn context(source: &str, provider: Option<&str>, producer: Option<&str>) -> ArtifactSelection {
    ArtifactSelection {
        source: source.into(),
        project_id: producer.map(str::to_owned),
        instance_id: provider.map(str::to_owned),
        project_kind: None,
        artifact_type: "knowledge".into(),
        id: "payments/docs".into(),
        version: "2026.11.1".into(),
    }
}

#[tokio::test]
async fn hub_contexts_installed_or_published_are_offered_to_the_agent() {
    let dir = tempfile::tempdir().unwrap();
    let program = fake_agent(dir.path(), ANSWER);
    let live = live(program.clone());
    let resolve = |s: &ProjectSelection| Some(source(dir.path(), &s.project_id));
    let mut request = create("c1", &["P1"], "sonnet");
    request.contexts = vec![
        context("hub", None, None),
        context(
            "published",
            Some("company"),
            Some("01KSH1CRFFG8Z74B5ZS78WW808"),
        ),
    ];
    let session = live.create(request, resolve).unwrap();
    assert_eq!(session.artifacts.len(), 3);
    assert_eq!(session.artifacts[2].source, "published");
    settled(&live, "c1", 1).await;
    let all = std::fs::read_to_string(program.with_extension("args")).unwrap();
    assert!(
        all.contains("docs set payments/docs@2026.11.1, installed here"),
        "{all}"
    );
    assert!(
        all.contains(r#"published on company (read without installing): pass `project: "payments/docs@2026.11.1"` and `published: {"provider": "company", "producer": "01KSH1CRFFG8Z74B5ZS78WW808"}`"#),
        "{all}"
    );

    // A context names a Hub release: a published one needs its provider and producer.
    for bad in [
        context("published", Some("company"), None),
        context("published", None, Some("01KSH1CRFFG8Z74B5ZS78WW808")),
        context("hub", Some("company"), None),
        context("project", None, None),
    ] {
        let mut request = create("c2", &["P1"], "sonnet");
        request.contexts = vec![bad];
        assert!(matches!(
            live.create(request, resolve),
            Err(LiveLocalError::Invalid)
        ));
    }
}
