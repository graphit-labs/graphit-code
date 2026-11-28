use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn role_knowledge_log_and_root_cli_read_actual_commit_history_without_models() {
    let (_temp, roles, raw) = fixture();
    references::knowledge_with_references(&roles, &raw).await;
    let snapshot = project_snapshot(&roles);
    let mut root = crate::source_server::SourceServer::new(
        Arc::clone(&roles.0.auth),
        Arc::clone(&snapshot.projects),
        0,
        roles.0.policy.source.clone(),
        CancellationToken::new(),
    )
    .unwrap();
    // Foreground startup attaches Task records; the catalogue's Knowledge list needs them.
    root.attach_tasks(
        crate::foreground_tasks::task_policy(
            &roles.0.policy.source.native_install.hub,
            NativeBinding::Codex,
        )
        .unwrap(),
    )
    .unwrap();
    let cancel = Cancellation::default();
    let original = request(&cancel, roles.0.task.content);
    let listener = graphit_core::tcp_listener::reserve(
        graphit_core::tcp_listener::Options {
            address: std::net::Ipv4Addr::LOCALHOST.into(),
            ports: graphit_core::tcp_listener::PortSelection::Ephemeral,
            timeout: Duration::from_secs(5),
        },
        &cancel,
    )
    .unwrap();
    graphit_daemon::source_discovery::publish_discovery(
        &roles.0.auth,
        &listener,
        original.content_limits().max_input_bytes,
        original.snapshot(),
    )
    .unwrap();
    let owner = root.clone();
    let root_serving = tokio::spawn(async move { owner.serve(listener).await });
    let (_session, _run, reference, bearer) = credential(
        &roles,
        &raw,
        Role::Scout,
        &[Permission::Read(Module::Knowledge)],
        Duration::from_secs(90),
    );
    let (_no_session, _no_run, no_ref, no_bearer) = credential(
        &roles,
        &raw,
        Role::Tracker,
        &[Permission::Read(Module::Task)],
        Duration::from_secs(90),
    );
    let (uri, role_serving) = serve(&roles).await;
    let client = connect(
        &uri,
        role_credential(&reference, &bearer, roles.0.task.content),
    )
    .await;
    let denied = connect(
        &uri,
        role_credential(&no_ref, &no_bearer, roles.0.task.content),
    )
    .await;
    assert!(
        client
            .list_all_tools()
            .await
            .unwrap()
            .iter()
            .any(|tool| tool.name == "graphit_knowledge_list")
    );
    assert!(
        !denied
            .list_all_tools()
            .await
            .unwrap()
            .iter()
            .any(|tool| tool.name == "graphit_knowledge_list")
    );
    let log = json!({"view":"log","limit":1});
    let role = call(&client, "graphit_knowledge_list", log.clone(), false).await;
    assert_eq!(role["kind"], "published");
    assert_eq!(role["entries"].as_array().unwrap().len(), 1);
    let changes = &role["entries"][0]["changes"];
    assert!(
        changes["added"]
            .as_array()
            .unwrap()
            .iter()
            .any(|slug| slug == "alpha")
    );
    assert!(
        role["entries"][0]["timestamp"]
            .as_str()
            .unwrap()
            .ends_with('Z')
            || role["entries"][0]["timestamp"]
                .as_str()
                .unwrap()
                .ends_with("+00:00")
    );
    assert!(role["generation"].get("corpus_uri").is_none());
    call(&denied, "graphit_knowledge_list", log, true).await;
    for input in [
        json!({"view":"log","limit":0}),
        json!({"view":"log","limit":1,"cursor":"forged"}),
    ] {
        call(&client, "graphit_knowledge_list", input, true).await;
    }
    // The root CLI reads the same log through the catalogue.
    let log = |index: usize| {
        let (paths, _, version) = &snapshot.projects[index];
        crate::cli_catalog::Call::new(
            "knowledge_list",
            json!({"view":"log","limit":1,
                "project":format!("{}@{}", paths.root().display(), version.version())}),
        )
    };
    let installation = &roles.0.policy.source.installation;
    let root_result = crate::cli_catalog::call(installation, log(0), &original)
        .await
        .unwrap();
    assert_eq!(root_result, role);
    let peer = crate::cli_catalog::call(installation, log(1), &original)
        .await
        .unwrap();
    assert_eq!(peer["kind"], "no_corpus");
    client.cancel().await.unwrap();
    denied.cancel().await.unwrap();
    roles.shutdown().await.unwrap();
    role_serving.await.unwrap().unwrap();
    root.shutdown().await.unwrap();
    root_serving.await.unwrap().unwrap();
}
