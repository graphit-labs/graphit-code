use super::*;

#[test]
fn output_blocks_parse_by_intent_and_quote() {
    let output = "Done.\n<graphit-reply>\nIt is 8080.\n</graphit-reply>\n<graphit-replacement>\nport 8080\n</graphit-replacement>";
    assert_eq!(
        parse(output, true, Intent::Correct),
        Some(Parsed {
            reply: "It is 8080.".into(),
            edit: Some(Edit::Replacement("port 8080".into())),
        })
    );
    // A passage change needs a quote, and a document change needs none.
    assert_eq!(parse(output, false, Intent::Correct), None);
    let whole = "<graphit-reply>ok</graphit-reply><graphit-document>\n# New\n</graphit-document>";
    assert_eq!(
        parse(whole, false, Intent::Expand).unwrap().edit,
        Some(Edit::Document("# New".into()))
    );
    assert_eq!(parse(whole, true, Intent::Expand), None);
    // The edit block runs to its last closing tag, so the text may quote the tag.
    let nested = "<graphit-reply>r</graphit-reply><graphit-document>a </graphit-document> b</graphit-document>";
    assert_eq!(
        parse(nested, false, Intent::Clarify).unwrap().edit,
        Some(Edit::Document("a </graphit-document> b".into()))
    );
    // A question may leave the Answer as it is; other intents must change it.
    let reply = "<graphit-reply>Because of the proxy.</graphit-reply>";
    assert_eq!(parse(reply, true, Intent::Ask).unwrap().edit, None);
    assert_eq!(parse(reply, true, Intent::Correct), None);
    for malformed in [
        "no blocks at all",
        "<graphit-reply>   </graphit-reply><graphit-document>x</graphit-document>",
        "<graphit-reply>unterminated",
        "</graphit-reply>",
        "<graphit-reply>r</graphit-reply><graphit-document>  \n</graphit-document>",
        "<graphit-reply>r</graphit-reply><graphit-replacement>x</graphit-replacement><graphit-document>y</graphit-document>",
    ] {
        assert_eq!(parse(malformed, false, Intent::Expand), None, "{malformed}");
    }
}

#[test]
fn a_moved_passage_is_found_nearest_where_it_was() {
    let quote = AnswerQuote {
        text: "port 80".into(),
        start: 30,
        end: 37,
    };
    let moved = relocate(
        &quote,
        "Intro. port 80 first, then much later port 80 again",
    )
    .unwrap();
    assert_eq!((moved.start, moved.end), (38, 45));
    assert!(relocate(&quote, "no such passage").is_none());
}

// The agent runs use a shell script as the agent, so they run where scripts execute directly.
#[cfg(unix)]
pub(crate) use with_agent::{CORRECTED, agent};

#[cfg(unix)]
mod with_agent {
    use super::*;
    use crate::task_server::{TaskServer, request::Arguments};
    use graphit_auth::Permission;
    use graphit_core::module_settings::Module;
    use graphit_records::answer_store::model::AnswerOrigin;

    const DOCUMENT: &str = "# Ports\n\nThe service listens on port 80 by default.\n";

    /// A Claude Code stand-in that waits `delay` seconds and returns `result` as its answer.
    pub(crate) fn agent(dir: &std::path::Path, delay: u32, result: &str) -> Arc<AgentAvailability> {
        use std::os::unix::fs::PermissionsExt;
        let text = serde_json::to_string(result).unwrap();
        let path = dir.join("fake-claude");
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\ncat > \"$0.prompt\"\nsleep {delay}\ncat <<'JSON'\n\
    {{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"native-1\",\"model\":\"claude-sonnet\"}}\n\
    {{\"type\":\"assistant\",\"session_id\":\"native-1\",\"message\":{{\"role\":\"assistant\",\"model\":\"claude-sonnet\",\"content\":[{{\"type\":\"text\",\"text\":{text}}}]}}}}\n\
    {{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"duration_ms\":5,\"duration_api_ms\":4,\"num_turns\":1,\"session_id\":\"native-1\",\"result\":{text}}}\n\
    JSON\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        Arc::new(
            AgentAvailability::capture(
                NativeBinding::Claude,
                path.to_str(),
                std::env::vars_os().collect(),
                dir,
            )
            .unwrap(),
        )
    }

    struct Fixture {
        _temp: tempfile::TempDir,
        _agent: tempfile::TempDir,
        server: TaskServer,
        caller: Principal,
        cancel: Cancellation,
    }
    impl Fixture {
        fn new(delay: u32, result: &str) -> Self {
            let (temp, server, raw) = crate::task_server::tests::fixture_with_root_names(
                &[
                    Permission::ReadUser,
                    Permission::MutateUser,
                    Permission::Read(Module::Answer),
                    Permission::MutateModule(Module::Answer),
                ],
                &[],
            );
            let (caller, _) = crate::task_server::tests::runtime_reader(&server, &raw);
            let dir = tempfile::tempdir().unwrap();
            server
                .attach_agent(Some(agent(dir.path(), delay, result)))
                .unwrap();
            Self {
                _temp: temp,
                _agent: dir,
                server,
                caller,
                cancel: Cancellation::default(),
            }
        }
        fn original(&self) -> graphit_hub::policy::RequestContext<'_> {
            let (limits, timeout, _) = self.server.browser_policy();
            graphit_hub::policy::RequestContext::new(limits, &self.cancel, Instant::now() + timeout)
                .unwrap()
        }
        async fn answer(&self, operation: &str, input: Value) -> Value {
            self.server
                .local_answer(
                    Arguments {
                        selection: Default::default(),
                        input: Some(input),
                    },
                    operation,
                    Scope::User,
                    &self.caller,
                    None,
                    AnswerOrigin::Ui,
                    &self.original(),
                )
                .await
                .unwrap_or_else(|failure| panic!("{operation}: {}", failure.body()))
        }
        async fn save(&self) -> String {
            let saved = self
                .answer(
                    "answer_save",
                    json!({"question": "Which port?", "document": DOCUMENT}),
                )
                .await;
            saved["id"].as_str().unwrap().to_owned()
        }
        async fn refine(&self, input: Value) -> Result<Arc<Job>, Failure> {
            self.server
                .local_refine(
                    Arguments {
                        selection: Default::default(),
                        input: Some(input),
                    },
                    &self.caller,
                    None,
                    &self.original(),
                )
                .await
        }
        async fn get(&self, id: &str) -> Value {
            self.answer("answer_get", json!({"id": id, "thread": true}))
                .await
        }
    }
    async fn finished(job: &Job) -> Value {
        assert!(job.wait(Instant::now() + Duration::from_secs(30)).await);
        job.status()
    }

    pub(crate) const CORRECTED: &str = "Checked the config.\n<graphit-reply>\nThe default is 8080.\n</graphit-reply>\n<graphit-replacement>\nport 8080\n</graphit-replacement>";

    #[tokio::test(flavor = "multi_thread")]
    async fn a_well_formed_reply_becomes_the_next_revision_with_its_turn() {
        let fixture = Fixture::new(0, CORRECTED);
        let id = fixture.save().await;
        let job = fixture
            .refine(json!({"id": id, "intent": "correct", "instruction": "Fix the port", "quote": {"text": "port 80"}}))
            .await
            .unwrap();
        let status = finished(&job).await;
        assert_eq!(status["state"], "completed", "{status}");
        assert_eq!(
            (status["revision"].clone(), status["reply"].clone()),
            (json!(2), json!("The default is 8080."))
        );
        let detail = fixture.get(&id).await;
        assert_eq!(detail["answer"]["revision"], 2, "{detail}");
        assert_eq!(
            detail["answer"]["document"],
            "# Ports\n\nThe service listens on port 8080 by default.\n"
        );
        let thread = detail["thread"].to_string();
        assert!(
            thread.contains("Fix the port")
                && thread.contains("The default is 8080.")
                && thread.contains("\"correct\""),
            "{thread}"
        );
        // The progress ends with the result, the turn's end and the ready state.
        let (events, done) = job.observe(0);
        assert!(done);
        let kinds: Vec<_> = events
            .iter()
            .map(|event| serde_json::to_value(&event.data).unwrap()["type"].clone())
            .collect();
        assert_eq!(kinds[..2], ["state", "prompt"], "{kinds:?}");
        assert_eq!(
            kinds[kinds.len() - 3..],
            ["refined", "turn_done", "state"],
            "{kinds:?}"
        );
        // The job text carries the Answer as data and asks for the blocks.
        let prompt =
            std::fs::read_to_string(fixture._agent.path().join("fake-claude.prompt")).unwrap();
        assert!(prompt.contains("Fix the port"), "{prompt}");
        // The same turn id rejoins the finished refinement.
        let again = fixture
            .refine(json!({"id": id, "intent": "correct", "instruction": "Fix the port", "quote": {"text": "port 80"}, "turn_id": status["turn_id"]}))
            .await
            .unwrap();
        assert!(Arc::ptr_eq(&job, &again));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn malformed_output_writes_nothing() {
        let fixture = Fixture::new(0, "I fixed it, the port is 8080.");
        let id = fixture.save().await;
        let job = fixture
            .refine(json!({"id": id, "intent": "correct", "instruction": "Fix the port", "quote": {"text": "port 80"}}))
            .await
            .unwrap();
        let status = finished(&job).await;
        assert_eq!(status["state"], "failed", "{status}");
        assert_eq!(status["error"]["code"], "invalid_output", "{status}");
        let detail = fixture.get(&id).await;
        assert_eq!(detail["answer"]["revision"], 1, "{detail}");
        assert_eq!(detail["answer"]["document"], DOCUMENT);
        assert!(
            !detail["thread"].to_string().contains("Fix the port"),
            "{detail}"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_concurrent_edit_is_kept_and_the_passage_spliced_again() {
        let fixture = Fixture::new(2, CORRECTED);
        let id = fixture.save().await;
        let job = fixture
            .refine(json!({"id": id, "intent": "correct", "instruction": "Fix the port", "quote": {"text": "port 80"}}))
            .await
            .unwrap();
        // While the agent works, someone else edits the Answer before the passage.
        fixture
            .answer(
                "answer_save",
                json!({"id": id, "revision": 1, "replacement": {"quote": {"text": "# Ports"}, "text": "# Ports\n\nIntro."}}),
            )
            .await;
        let status = finished(&job).await;
        assert_eq!(status["state"], "completed", "{status}");
        assert_eq!(status["revision"], 3, "{status}");
        let detail = fixture.get(&id).await;
        assert_eq!(
            detail["answer"]["document"],
            "# Ports\n\nIntro.\n\nThe service listens on port 8080 by default.\n"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_whole_new_document_is_not_merged_into_a_changed_answer() {
        let fixture = Fixture::new(
            2,
            "<graphit-reply>Rewrote it.</graphit-reply><graphit-document># Ports\n\nPort 8080.</graphit-document>",
        );
        let id = fixture.save().await;
        let job = fixture
            .refine(json!({"id": id, "intent": "clarify", "instruction": "Shorter"}))
            .await
            .unwrap();
        fixture
            .answer(
                "answer_save",
                json!({"id": id, "revision": 1, "document": "# Ports\n\nChanged meanwhile.\n"}),
            )
            .await;
        let status = finished(&job).await;
        assert_eq!(status["error"]["code"], "answer_changed", "{status}");
        let detail = fixture.get(&id).await;
        assert_eq!(detail["answer"]["revision"], 2);
        assert_eq!(
            detail["answer"]["document"],
            "# Ports\n\nChanged meanwhile.\n"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn one_refinement_runs_per_answer() {
        let fixture = Fixture::new(2, CORRECTED);
        let id = fixture.save().await;
        let request = json!({"id": id, "intent": "correct", "instruction": "Fix the port", "quote": {"text": "port 80"}, "turn_id": "turn-1"});
        let first = fixture.refine(request.clone()).await.unwrap();
        assert!(first.running());
        let busy = fixture
            .refine(json!({"id": id, "intent": "ask", "instruction": "Why?", "turn_id": "turn-2"}))
            .await
            .err()
            .unwrap();
        assert_eq!(
            (busy.status, busy.code),
            (StatusCode::CONFLICT, "answer_busy")
        );
        // The same turn id rejoins it; another request under that id is refused.
        assert!(Arc::ptr_eq(&first, &fixture.refine(request).await.unwrap()));
        let conflict = fixture
            .refine(json!({"id": id, "intent": "ask", "instruction": "Why?", "turn_id": "turn-1"}))
            .await
            .err()
            .unwrap();
        assert_eq!(conflict.code, "refine_conflict");
        assert_eq!(finished(&first).await["state"], "completed");
        // A stale revision is refused before the agent runs.
        let stale = fixture
            .refine(json!({"id": id, "intent": "ask", "instruction": "Why?", "revision": 1}))
            .await
            .err()
            .unwrap();
        assert_eq!(
            (stale.status, stale.code),
            (StatusCode::CONFLICT, "answer_changed")
        );
        let missing = fixture
            .refine(
                json!({"id": id, "intent": "ask", "instruction": "Why?", "quote": {"text": "absent"}}),
            )
            .await
            .err()
            .unwrap();
        assert_eq!(
            (missing.status, missing.code),
            (StatusCode::CONFLICT, "answer_changed")
        );
    }
}
