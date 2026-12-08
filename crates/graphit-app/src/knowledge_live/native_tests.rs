//! Live turns on the default agent through the generic ACP driver, with the fake agent CLI.
use super::*;
use crate::agent_service::AgentAvailability;
use graphit_hub::native::{RenderedContent, ToolGrants};
use std::{ffi::OsString, path::Path};

const AGENT: &[u8] = b"---\nname: documentary-agent\ndescription: Documentary fixture\nread_only: true\nallows_shell: false\n---\nUse selected sources.\n";
const PROMPT: &str = r#"{"question":"Literal Live prompt","pages":[{"slug":"fixture-page","body":"Authorized fixture text"}]}"#;

struct NativeHarness {
    _directory: tempfile::TempDir,
    availability: AgentAvailability,
    journal: std::path::PathBuf,
    agent: std::path::PathBuf,
}
impl NativeHarness {
    fn new(mode: &str) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let binary =
            std::path::PathBuf::from(std::env::var_os("GRAPHIT_TEST_AGENT_CLI_FIXTURE").expect(
                "run the App test through cargo xtask cargo test to emit its agent fixture",
            ));
        assert!(binary.is_absolute() && binary.is_file());
        // `cp` writes the copy in its own process, so no writable descriptor leaks to children.
        let copied = std::process::Command::new("cp")
            .arg("--")
            .arg(&binary)
            .arg(directory.path().join("kiro-cli"))
            .status()
            .unwrap();
        assert!(copied.success());
        let journal = directory.path().join("observed.jsonl");
        let agent = directory.path().join("AGENT.md");
        std::fs::write(&agent, AGENT).unwrap();
        let environment = vec![
            (
                OsString::from("PATH"),
                directory.path().as_os_str().to_owned(),
            ),
            ("FAKE_AGENT".into(), mode.into()),
            ("FAKE_AGENT_MODEL".into(), "fixture-model".into()),
            ("FAKE_AGENT_LOG".into(), journal.as_os_str().to_owned()),
        ];
        let availability =
            AgentAvailability::capture(NativeBinding::KiroV3, None, environment, directory.path())
                .unwrap();
        assert!(availability.service().is_some());
        Self {
            _directory: directory,
            availability,
            journal,
            agent,
        }
    }
    /// The ACP methods the fake agent received, in order.
    fn methods(&self) -> Vec<String> {
        self.log()
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter_map(|entry| entry["method"].as_str().map(str::to_owned))
            .collect()
    }
    fn log(&self) -> String {
        match std::fs::read_to_string(&self.journal) {
            Ok(value) => value,
            Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
            Err(error) => panic!("native fixture observation: {error}"),
        }
    }
}
fn rendered_agent(original: &mut RequestContext<'_>) -> RenderedContent {
    let descriptor = original.parse_agent(AGENT).unwrap();
    original
        .render_agent(
            NativeBinding::KiroV3,
            &descriptor,
            None,
            &ToolGrants {
                binding: NativeBinding::KiroV3,
                read_only: true,
                allows_shell: false,
                tools: vec![],
            },
        )
        .unwrap()
}
fn prepare_agent(
    live: &LiveSessionService,
    access: &Access<'_>,
    id: &str,
    source: &Path,
    rendered: &RenderedContent,
) {
    let reader = captured_source(source, graphit_fs::NodeKind::File, access.original());
    let selected = request();
    live.prepare(
        access,
        id,
        Preparation {
            agent_source_entry: Path::new(""),
            agent: CapturedArtifact {
                selection: &selected.agent,
                reader: &reader,
            },
            rendered,
            artifacts: &[],
            allowed: &|| access.read().is_ok(),
        },
    )
    .unwrap();
}

#[tokio::test]
async fn live_turns_run_the_default_agent_over_acp_and_continue_its_session() {
    let fixture = new_fixture();
    let native = NativeHarness::new("acp");
    let cancel = Cancellation::default();
    let mut original =
        RequestContext::new(content(), &cancel, Instant::now() + Duration::from_secs(30)).unwrap();
    let rendered = rendered_agent(&mut original);
    let access = Access::service(&fixture.auth, &fixture.raw, &original).unwrap();
    let live = LiveSessionService::new(limits());
    let created = live.create(&access, request()).unwrap();
    prepare_agent(&live, &access, &created.id, &native.agent, &rendered);
    let service = native.availability.service().unwrap();
    let send = SendRequest {
        turn_id: "first-native-turn".into(),
        text: PROMPT.into(),
    };
    let allowed = || access.read().is_ok();
    let result = live
        .run_turn(&access, &created.id, &send, service, &allowed, None, None)
        .await
        .unwrap();
    assert!(result.persistence_error.is_none());
    let terminal = observed_terminal(&fixture, &live, &created.id);
    assert_eq!(terminal.outcome, TurnOutcome::Completed, "{terminal:?}");
    assert!(terminal.persisted);
    // A retried turn changes nothing and runs no agent.
    live.run_turn(&access, &created.id, &send, service, &allowed, None, None)
        .await
        .unwrap();
    assert_eq!(
        native
            .methods()
            .iter()
            .filter(|m| *m == "session/prompt")
            .count(),
        1
    );

    let fresh_cancel = Cancellation::default();
    let fresh = RequestContext::new(
        content(),
        &fresh_cancel,
        Instant::now() + Duration::from_secs(30),
    )
    .unwrap();
    let fresh_access = Access::service(&fixture.auth, &fixture.raw, &fresh).unwrap();
    prepare_agent(&live, &fresh_access, &created.id, &native.agent, &rendered);
    live.run_turn(
        &fresh_access,
        &created.id,
        &SendRequest {
            turn_id: "second-native-turn".into(),
            text: PROMPT.into(),
        },
        service,
        &|| fresh_access.read().is_ok(),
        None,
        None,
    )
    .await
    .unwrap();
    let methods = native.methods();
    assert_eq!(methods.iter().filter(|m| *m == "session/new").count(), 1);
    assert_eq!(
        methods.iter().filter(|m| *m == "session/load").count(),
        1,
        "{methods:?}"
    );
    // Live is read-only: the agent's edit request was refused.
    let log = native.log();
    assert!(
        log.contains(r#""permission":"e1""#) && log.contains(r#""optionId":"no""#),
        "{log}"
    );
    let replay = live
        .observe(&fresh_access, &created.id, None)
        .unwrap()
        .replay;
    let public = serde_json::to_string(&replay).unwrap();
    assert!(
        !public.contains("\"s-1\""),
        "the native session stays private"
    );
    assert!(!public.contains("replayed history"));
    for turn in ["first-native-turn", "second-native-turn"] {
        assert!(
            replay
                .events
                .iter()
                .any(|event| event.turn_id.as_deref() == Some(turn)
                    && matches!(&event.data, EventData::Text { text } if text.contains("Hello")))
        );
        assert_eq!(
            replay
                .events
                .iter()
                .filter(|event| event.turn_id.as_deref() == Some(turn)
                    && matches!(event.data, EventData::ToolUse { .. }))
                .count(),
            2
        );
    }
    live.close_with_effect(&fresh_access, &created.id).unwrap();
    live.delete_with_effect(&fresh_access, &created.id).unwrap();
    assert!(live.shutdown(Instant::now() + Duration::from_secs(3)).await);
}

#[tokio::test]
async fn a_failing_agent_ends_the_turn_with_its_failure() {
    let fixture = new_fixture();
    let native = NativeHarness::new("fail");
    let cancel = Cancellation::default();
    let mut original =
        RequestContext::new(content(), &cancel, Instant::now() + Duration::from_secs(30)).unwrap();
    let rendered = rendered_agent(&mut original);
    let access = Access::service(&fixture.auth, &fixture.raw, &original).unwrap();
    let live = LiveSessionService::new(limits());
    let created = live.create(&access, request()).unwrap();
    prepare_agent(&live, &access, &created.id, &native.agent, &rendered);
    let send = SendRequest {
        turn_id: "failed-turn".into(),
        text: PROMPT.into(),
    };
    live.run_turn(
        &access,
        &created.id,
        &send,
        native.availability.service().unwrap(),
        &|| access.read().is_ok(),
        None,
        None,
    )
    .await
    .unwrap();
    let terminal = observed_terminal(&fixture, &live, &created.id);
    assert_eq!(terminal.outcome, TurnOutcome::Failed);
    assert_eq!(terminal.error, Some(FailureCode::Native));
    assert!(live.shutdown(Instant::now() + Duration::from_secs(3)).await);
}

/// A completed Broker Live turn is kept once as the asker's USER Answer and linked in the
/// journal; the retried turn adds none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_completed_turn_is_saved_once_as_the_askers_answer() {
    use graphit_records::answer_store::{AnswerPage, NativeUserAnswerStore};
    let fixture = crate::source_server::test_fixture::fixture(
        &[
            Permission::Read(Module::Knowledge),
            Permission::MutateModule(Module::Knowledge),
            Permission::ReadUser,
            Permission::MutateUser,
            Permission::Read(Module::Answer),
            Permission::MutateModule(Module::Answer),
        ],
        Brand::default(),
        NativeBinding::KiroV3,
    );
    let read = graphit_records::memory_store::MemoryStoreReadLimits {
        max_query_bytes: NonZeroUsize::new(4096).unwrap(),
        batch_rows: std::num::NonZeroU32::new(64).unwrap(),
    };
    let answers = crate::live_answers::LiveAnswers {
        limits: graphit_records::memory_store::MemoryStoreWriteLimits {
            read,
            max_input_bytes: NonZeroUsize::new(1 << 20).unwrap(),
            max_row_bytes: NonZeroUsize::new(1 << 20).unwrap(),
        },
        embeddings: None,
    };
    let native = NativeHarness::new("acp");
    let cancel = Cancellation::default();
    let mut original =
        RequestContext::new(content(), &cancel, Instant::now() + Duration::from_secs(30)).unwrap();
    let rendered = rendered_agent(&mut original);
    let access = Access::service(&fixture.auth, &fixture.raw, &original).unwrap();
    let live = LiveSessionService::new(limits());
    let mut asked = request();
    asked.project.project_id = fixture.projects[0].1.to_string();
    let created = live.create(&access, asked).unwrap();
    prepare_agent(&live, &access, &created.id, &native.agent, &rendered);
    let service = native.availability.service().unwrap();
    let send = SendRequest {
        turn_id: "answered-turn".into(),
        text: PROMPT.into(),
    };
    let allowed = || access.read().is_ok();
    for _ in 0..2 {
        live.run_turn(
            &access,
            &created.id,
            &send,
            service,
            &allowed,
            None,
            Some(&answers),
        )
        .await
        .unwrap();
    }
    let terminal = observed_terminal(&fixture, &live, &created.id);
    assert_eq!(terminal.outcome, TurnOutcome::Completed, "{terminal:?}");
    let link = terminal.answer.expect("answer link");
    assert!(link.saved && link.revision == Some(1), "{link:?}");
    let replay = live.observe(&access, &created.id, None).unwrap().replay;
    let linked: Vec<_> = replay
        .events
        .iter()
        .filter_map(|event| match &event.data {
            EventData::Answer { answer_id, .. } => Some(answer_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(linked, std::slice::from_ref(&link.answer_id));
    let list = NativeUserAnswerStore::list(
        access.original().snapshot(),
        access.principal(),
        AnswerPage {
            offset: 0,
            limit: NonZeroUsize::new(10).unwrap(),
        },
        read,
    )
    .await
    .unwrap();
    assert_eq!(list.total, 1);
    assert_eq!(Some(list.answers[0].id.to_string()), link.answer_id);
    assert_eq!(list.answers[0].question, PROMPT);
    assert!(live.shutdown(Instant::now() + Duration::from_secs(3)).await);
}
