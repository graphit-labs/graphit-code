//! An Answer refinement's read tools serve only the signed-in user who started it, only
//! while it runs.
use super::*;
use crate::browser_auth::live_mcp::{RefineRegistration, Served};

#[tokio::test]
async fn refine_tools_serve_only_their_owner_while_the_refinement_runs() {
    let (_temp, tasks, raw) = fixture_with_reference_permissions(
        &[
            Permission::ManageAuthProfiles,
            Permission::Read(Module::Knowledge),
            Permission::MutateModule(Module::Knowledge),
        ],
        &[],
        Some(&[
            Permission::ReadUser,
            Permission::MutateUser,
            Permission::Read(Module::Knowledge),
            Permission::MutateModule(Module::Knowledge),
        ]),
        false,
    );
    native::publish(
        &tasks,
        &raw,
        0,
        &[native::page("same", "Project text", &[])],
        None,
    )
    .await;
    let mut fixture = Fixture::with_tasks(policy(), Some((tasks, raw))).await;
    fixture.login().await;
    let (web, entry) = fixture
        .service
        .0
        .sessions
        .lock()
        .await
        .iter()
        .next()
        .map(|(key, value)| (key.clone(), Arc::clone(value)))
        .unwrap();
    let tasks = &fixture.tasks.as_ref().unwrap().0;
    let snapshot = tasks
        .record_snapshot()
        .unwrap_or_else(|_| panic!("refine tools metadata fixture"));
    let resources = tasks.record_resources(&snapshot);
    let cancellation = Cancellation::default();
    let original = RequestContext::new(
        resources.policy.content,
        &cancellation,
        Instant::now() + Duration::from_secs(90),
    )
    .unwrap();
    let principal = fixture
        .service
        .0
        .principal(&entry, resources.auth.issuer(), original.snapshot())
        .await
        .unwrap_or_else(|_| panic!("signed-in Web user"));
    let bearer = principal.identity().unwrap().bearer_for_broker().to_owned();
    let access = Access::user(&principal, &original).unwrap();
    let backend = task::backend(&format!(
        "{}/v1/project/access/authorize",
        fixture.issuer.origin
    ));
    let project = ProjectSelection {
        project_id: resources.projects[0].1.to_string(),
        project_version: resources.projects[0].2.version().into(),
    };
    let broker = LiveMcpBroker::new();
    let mut route = broker
        .begin_refine(RefineRegistration {
            sessions: &fixture.service,
            web_session: &web,
            entry: Arc::clone(&entry),
            turn: "refine-1",
            project: &project,
            principal: &principal,
            original: &original,
        })
        .await
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let router = broker.router(resources.policy.content, fixture.stop.clone());
    fixture.servers.push(tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    }));
    let installation = launch_installation(&resources);
    let launch = route
        .launch(
            &principal,
            &original,
            address,
            &installation,
            &installation.root().join("native-bin/graphit"),
        )
        .unwrap();
    let (server, transport) = launch.prepare(original.snapshot(), &base()).unwrap();
    assert_eq!(server.args, ["mcp", "--live-user"]);
    let uri = env(&transport, "GRAPHIT_LIVE_MCP_URL");
    assert!(uri.ends_with("/api/answers/refine/refine-1/mcp"), "{uri}");
    let allowed = always;
    let finish = route.stop_handle();
    let mut serving = Box::pin(route.serve(RunContext {
        resources: &resources,
        backend: &backend,
        original: &original,
        access: &access,
        served: Served::Refine,
        selected: &[],
        source: None,
        ast: &[],
        model: None,
        allowed: &allowed,
    }));
    let actions = async {
        let connection = client(&uri, &bearer, &web).await;
        // The tools Web Live has without selected contexts.
        let tools = connection.peer().list_all_tools().await.unwrap();
        assert_eq!(tools.len(), live_agent_tools::catalog().len());
        let heads = value(
            connection
                .peer()
                .call_tool(call(live_agent_tools::LIST, json!({})))
                .await
                .unwrap(),
        );
        assert_eq!(heads["native"]["heads"][0]["title"], "Project text");
        // A context the refinement never selected is refused.
        let unselected = connection
            .peer()
            .call_tool(call(
                live_agent_tools::LIST,
                json!({"project":"vendor/other@1.0.0"}),
            ))
            .await
            .unwrap();
        assert_eq!(unselected.is_error, Some(true));
        // Another user's token, or the owner's token from another Web session, is refused
        // before any project decision.
        let calls = fixture.issuer.project_calls.load(Ordering::SeqCst);
        let mut claims: Value = serde_json::from_slice(
            &URL_SAFE_NO_PAD
                .decode(bearer.split('.').nth(1).unwrap())
                .unwrap(),
        )
        .unwrap();
        claims["sub"] = json!("other-user");
        let other_user = fixture.issuer.jwt(claims);
        let other_session = format!("{web}-other");
        for (token, session) in [
            (other_user.as_str(), web.as_str()),
            (&bearer, &other_session),
        ] {
            let denied = client(&uri, token, session).await;
            assert_eq!(
                denied
                    .peer()
                    .call_tool(call(live_agent_tools::LIST, json!({})))
                    .await
                    .unwrap()
                    .is_error,
                Some(true)
            );
            denied.cancel().await.unwrap();
        }
        assert_eq!(fixture.issuer.project_calls.load(Ordering::SeqCst), calls);
        connection.cancel().await.unwrap();
    };
    tokio::select! {
        result = &mut serving => panic!("the refinement's tools ended early: {result:?}"),
        () = actions => {}
    }
    finish.stop();
    serving.await.unwrap();
    drop(launch);
    drop(route);
    // The refinement ended: its route is gone.
    let ended = client(&uri, &bearer, &web).await;
    assert_eq!(
        ended
            .peer()
            .call_tool(call(live_agent_tools::LIST, json!({})))
            .await
            .unwrap()
            .is_error,
        Some(true)
    );
    ended.cancel().await.unwrap();
}
