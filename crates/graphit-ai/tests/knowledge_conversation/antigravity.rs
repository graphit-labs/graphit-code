use super::*;

fn antigravity_binding() -> ConversationBinding {
    let mut metadata = binding();
    metadata.engine = ConversationEngine::Antigravity;
    metadata.provider = "antigravity".into();
    metadata
}
fn antigravity_command() -> Request {
    let mut request = command();
    request.args = [
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--model",
        "literal-model",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    request.stdin = Some(
        graphit_ai::cli_antigravity_wire::encode_antigravity_prompt(
            "Authorized documentary prompt",
        )
        .unwrap()
        .into(),
    );
    request
}
#[test]
fn antigravity_native_continuity_cold_reopen_keeps_exact_private_identity_and_request() {
    let f = Fixture::new();
    let current = original(Duration::from_secs(20));
    let store = f.store("A", &current, limits());
    let mut turn = store
        .begin_create("antigravity-selected", antigravity_binding(), &current)
        .unwrap();
    let mut request = antigravity_command();
    let args = request.args.clone();
    let environment = request.environment.clone();
    let cwd = request.cwd.clone();
    turn.configure_antigravity_request(&mut request, &current)
        .unwrap();
    assert_eq!(request.args, args);
    assert_eq!(request.environment, environment);
    assert_eq!(request.cwd, cwd);
    assert!(request.stdin.is_some());
    assert_eq!(
        kind(turn.commit(&current)),
        ConversationErrorKind::NativeSession
    );
    turn.observe_engine_session(
        ConversationEngine::Antigravity,
        "00000000-0000-4000-8000-000000000001",
        &current,
    )
    .unwrap();
    let projection = turn.commit(&current).unwrap();
    assert_eq!(
        serde_json::to_value(projection).unwrap()["engine"],
        "antigravity"
    );
    drop(turn);
    drop(store);
    let next = original(Duration::from_secs(20));
    let reopened = f.store("A", &next, limits());
    let public =
        serde_json::to_string(&reopened.read("antigravity-selected", &next).unwrap()).unwrap();
    assert!(!public.contains("00000000-0000-4000-8000-000000000001"));
    assert!(!public.contains("native_id"));
    assert!(
        f.store("B", &next, limits())
            .list(&next)
            .unwrap()
            .is_empty()
    );
    let mut turn = reopened
        .begin_turn("antigravity-selected", &antigravity_binding(), &next)
        .unwrap();
    let mut resumed = antigravity_command();
    turn.configure_antigravity_request(&mut resumed, &next)
        .unwrap();
    assert_eq!(
        &resumed.args[6..],
        [
            OsString::from("--conversation"),
            OsString::from("00000000-0000-4000-8000-000000000001")
        ]
    );
    assert_eq!(resumed.environment, environment);
    assert_eq!(resumed.cwd, cwd);
    turn.observe_engine_session(
        ConversationEngine::Antigravity,
        "00000000-0000-4000-8000-000000000001",
        &next,
    )
    .unwrap();
    turn.commit(&next).unwrap();
}
#[test]
fn antigravity_continuity_rejects_invalid_requests_originals_and_sticky_mismatch() {
    let f = Fixture::new();
    let current = original(Duration::from_secs(20));
    let store = f.store("A", &current, limits());
    let mut turn = store
        .begin_create("antigravity-invalid", antigravity_binding(), &current)
        .unwrap();
    for change in 0..8 {
        let mut request = antigravity_command();
        match change {
            0 => request.args.push("--continue".into()),
            1 => request
                .args
                .extend(["--conversation".into(), "injected".into()]),
            2 => request.args[5] = "other model".into(),
            3 => request.args[1] = "text".into(),
            4 => request.program = PathBuf::from("/another/program"),
            5 => request.stdin = None,
            6 => request.cwd = PathBuf::from("relative"),
            7 => request.args.push("--dangerously-skip-permissions".into()),
            _ => unreachable!(),
        }
        let before = request.args.clone();
        assert!(
            turn.configure_antigravity_request(&mut request, &current)
                .is_err()
        );
        assert_eq!(request.args, before);
    }
    let different = original(Duration::from_secs(20));
    assert_eq!(
        kind(turn.configure_antigravity_request(&mut antigravity_command(), &different)),
        ConversationErrorKind::Request
    );
    assert_eq!(
        kind(turn.observe_engine_session(ConversationEngine::Antigravity, "", &current)),
        ConversationErrorKind::InvalidInput
    );
    assert_eq!(
        kind(turn.observe_engine_session(ConversationEngine::Antigravity, "later-valid", &current)),
        ConversationErrorKind::NativeSession
    );
    assert_eq!(
        kind(turn.commit(&current)),
        ConversationErrorKind::NativeSession
    );
    drop(turn);
    let mut turn = store
        .begin_create("antigravity-mismatch", antigravity_binding(), &current)
        .unwrap();
    turn.observe_engine_session(ConversationEngine::Antigravity, "expected-native", &current)
        .unwrap();
    turn.commit(&current).unwrap();
    drop(turn);
    let mut continued = store
        .begin_turn("antigravity-mismatch", &antigravity_binding(), &current)
        .unwrap();
    assert_eq!(
        kind(continued.observe_engine_session(
            ConversationEngine::Antigravity,
            "different-native",
            &current
        )),
        ConversationErrorKind::NativeSession
    );
    assert_eq!(
        kind(continued.observe_engine_session(
            ConversationEngine::Antigravity,
            "expected-native",
            &current
        )),
        ConversationErrorKind::NativeSession
    );
    assert_eq!(
        kind(continued.commit(&current)),
        ConversationErrorKind::NativeSession
    );
    drop(continued);
    let mut valid = store
        .begin_turn("antigravity-mismatch", &antigravity_binding(), &current)
        .unwrap();
    let mut request = antigravity_command();
    valid
        .configure_antigravity_request(&mut request, &current)
        .unwrap();
    assert_eq!(request.args[6], "--conversation");
    assert_eq!(request.args[7], "expected-native");
    current.cancellation().cancel();
    assert_eq!(
        kind(valid.observe_engine_session(
            ConversationEngine::Antigravity,
            "expected-native",
            &current
        )),
        ConversationErrorKind::Request
    );
}
#[test]
fn antigravity_engine_cannot_enter_any_kiro_api_and_other_engines_cannot_enter_antigravity() {
    let f = Fixture::new();
    let current = original(Duration::from_secs(20));
    let store = f.store("A", &current, limits());
    let metadata = antigravity_binding();
    assert_eq!(
        kind(store.begin_kiro_delete("absent", kiro_target(&metadata), &current)),
        ConversationErrorKind::BindingChanged
    );
    let mut turn = store
        .begin_create("antigravity-isolated", metadata.clone(), &current)
        .unwrap();
    assert_eq!(
        kind(turn.configure_kiro_session(&metadata.program, &std::env::temp_dir(), &current)),
        ConversationErrorKind::BindingChanged
    );
    assert_eq!(
        kind(turn.configure_kiro_delete(&metadata.program, &current)),
        ConversationErrorKind::BindingChanged
    );
    assert_eq!(
        kind(turn.observe_kiro_session(
            &agent_client_protocol::schema::v1::SessionId::new("kiro"),
            &current
        )),
        ConversationErrorKind::BindingChanged
    );
    assert_eq!(
        kind(turn.delete_kiro_record(&current)),
        ConversationErrorKind::NativeSession
    );
    assert_eq!(
        kind(turn.configure_claude_request(&mut claude_command(), &current)),
        ConversationErrorKind::BindingChanged
    );
    assert_eq!(
        kind(turn.observe_engine_session(ConversationEngine::Claude, "claude", &current)),
        ConversationErrorKind::BindingChanged
    );
    assert_eq!(
        kind(turn.configure_codex_request(&mut command(), &current)),
        ConversationErrorKind::BindingChanged
    );
    assert_eq!(
        kind(turn.observe_engine_session(ConversationEngine::Codex, "codex", &current)),
        ConversationErrorKind::BindingChanged
    );
    drop(turn);
    for (engine, provider) in [
        (ConversationEngine::Codex, "codex"),
        (ConversationEngine::Claude, "claude"),
        (ConversationEngine::KiroV3, "kiro"),
    ] {
        let mut metadata = binding();
        metadata.engine = engine;
        metadata.provider = provider.into();
        let mut turn = store
            .begin_create("other-engine", metadata, &current)
            .unwrap();
        assert_eq!(
            kind(turn.configure_antigravity_request(&mut antigravity_command(), &current)),
            ConversationErrorKind::BindingChanged
        );
        assert_eq!(
            kind(turn.observe_engine_session(
                ConversationEngine::Antigravity,
                "antigravity",
                &current
            )),
            ConversationErrorKind::BindingChanged
        );
        drop(turn);
    }
}
