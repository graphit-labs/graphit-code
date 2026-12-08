use super::*;
use graphit_auth::Permission;
use graphit_core::{brand::Brand, module_settings::Module};

fn fixture() -> super::super::test_fixture::Fixture {
    let mut f = super::super::test_fixture::fixture(
        &[
            Permission::Read(Module::Task),
            Permission::Read(Module::Memory),
            Permission::Read(Module::Knowledge),
            Permission::Read(Module::Ast),
            Permission::CoordinateTask,
            Permission::WriteTask,
            Permission::WriteMemory,
        ],
        Brand::default(),
        graphit_hub::NativeBinding::Codex,
    );
    let config = graphit_core::config::ConfigSnapshot::new(f.paths.brand(), []).unwrap();
    let hub = graphit_hub::policy::HubResourcePolicy::resolve(&config).unwrap();
    let policy =
        crate::foreground_tasks::task_policy(&hub, graphit_hub::NativeBinding::Codex).unwrap();
    f.server.attach_tasks(policy).unwrap();
    f
}
fn app(f: &super::super::test_fixture::Fixture) -> Router {
    Router::new()
        .fallback(|| async { StatusCode::UNAUTHORIZED })
        .layer(axum::middleware::from_fn_with_state(
            LocalUi::new(f.server.clone(), "127.0.0.1:9876".parse().unwrap()),
            dispatch,
        ))
}
fn request(path: &str, body: Option<Value>) -> Request {
    let builder = Request::builder()
        .uri(path)
        .header(header::HOST, "127.0.0.1:9876");
    match body {
        Some(body) => builder
            .method(Method::POST)
            .header(header::ORIGIN, "http://127.0.0.1:9876")
            .header("x-graphit-request", "ui")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    }
}
async fn value(response: Response) -> Value {
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    serde_json::from_slice(&bytes).unwrap()
}
#[tokio::test]
async fn d0_identity_and_native_records_need_no_broker_or_login() {
    let f = fixture();
    assert!(!f.paths.auth_file().exists());
    let router = app(&f);
    let identity = value(
        router
            .clone()
            .oneshot(request("/auth/session", None))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(identity["mode"], "local");
    assert_eq!(identity["anonymous"], true);
    assert!(identity["subject"].is_null());
    assert_eq!(
        value(
            router
                .clone()
                .oneshot(request("/auth/providers", None))
                .await
                .unwrap()
        )
        .await,
        json!({"providers":[]})
    );
    let tasks = f.server.task_server().unwrap();
    let seed=tasks.call(serde_json::from_value(json!({"input":{"kind":"session","title":"Local session","description":"Real persisted task data","strategy":"Local UI regression"}})).unwrap(),"save",true,crate::task_server::request::Credential{role_binding:None,bearer:Zeroizing::new(f.raw.clone()),origin:crate::task_server::request::Origin::Runtime},CancellationToken::new()).await.unwrap_or_else(|_|panic!("native session seed failed"));
    let session_id = seed["id"].clone();
    assert!(session_id.is_string());
    for (path, body) in [("/api/tasks/contexts", json!({"selection":{}}))] {
        let reply = value(
            router
                .clone()
                .oneshot(request(path, Some(body)))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(
            reply["contexts"].as_array().unwrap().len(),
            1,
            "{path}: {reply}"
        );
        assert!(!reply.to_string().contains(&f.raw));
    }
    let sessions = value(
        router
            .clone()
            .oneshot(request(
                "/api/tasks/session-heads",
                Some(json!({"selection":{}})),
            ))
            .await
            .unwrap(),
    )
    .await;
    assert!(sessions.to_string().contains("Local session"), "{sessions}");
    assert!(!sessions.to_string().contains(&f.raw));
    let selected = &f.projects[0];
    let selection = json!({"project_dir":selected.0.root(),"project_id":selected.1,"project_version":selected.2.version()});
    let snapshot = Arc::new(graphit_core::file_io::SnapshotContext::new(
        Instant::now() + Duration::from_secs(30),
        Cancellation::default(),
    ));
    let checkout = graphit_core::git_checkout::GitCheckout::inspect(
        selected.0.root(),
        Duration::from_secs(5),
        snapshot.cancellation(),
    )
    .unwrap();
    let observation = graphit_core::project_inventory::ProjectInventoryObservation::observe(
        &selected.0,
        selected.1,
        &checkout,
        &selected.2,
        &snapshot,
    )
    .unwrap();
    graphit_core::project_inventory::GlobalProjectInventory::at(&f.paths, 65536)
        .unwrap()
        .writer(&snapshot)
        .unwrap()
        .register_checkout(&observation)
        .unwrap();
    let inventory = value(
        router
            .clone()
            .oneshot(request("/api/projects", None))
            .await
            .unwrap(),
    )
    .await;
    assert!(
        inventory["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == selection["project_id"] && item["dir"].is_string())
    );
    // `?cursor=` reaches the paged inventory; unknown parameters are rejected.
    for (path, status) in [
        ("/api/projects?cursor=bad", StatusCode::SERVICE_UNAVAILABLE),
        ("/api/projects?page=2", StatusCode::BAD_REQUEST),
    ] {
        let response = router.clone().oneshot(request(path, None)).await.unwrap();
        assert_eq!(response.status(), status, "{path}");
    }
    let activity = value(
        router
            .clone()
            .oneshot(request(
                "/api/now/web/snapshot",
                Some(json!({"selection":selection})),
            ))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(activity["selection"], selection);
    assert_eq!(activity["snapshot"]["project_id"], selection["project_id"]);
    assert!(activity["snapshot"]["sections"]["sessions"].is_object());
    let partial = router
        .clone()
        .oneshot(request(
            "/api/now/web/snapshot",
            Some(json!({"selection":{"project_id":selection["project_id"]}})),
        ))
        .await
        .unwrap();
    assert_eq!(partial.status(), StatusCode::BAD_REQUEST);
    let links = value(router.clone().oneshot(request("/api/records/references", Some(json!({
        "selection":selection,"input":{"focus":{"kind":"session","scope":{"project":selection["project_id"]},"id":session_id},
        "outgoing_source":{"kind":"project_task"},"page_size":20,"include_user":false,"contexts":[],
        "pages":[{"source":{"kind":"project_task"},"direction":"outgoing"}]}
    })))).await.unwrap()).await;
    assert_eq!(links["sources"][0]["source"]["kind"], "project_task");
    let dream = value(
        router
            .clone()
            .oneshot(request(
                "/api/dream/status",
                Some(json!({"selection":selection})),
            ))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(dream["enabled"], false);
    assert_eq!(dream["worker_attached"], false);
    let created=value(router.clone().oneshot(request("/api/memory/create",Some(json!({"selection":selection,"input":{"title":"Local memory","body":"Native persisted body","classification":"fact","tags":[],"references":[]}})))).await.unwrap()).await;
    assert!(created["id"].is_string(), "{created}");
    let memories = value(
        router
            .clone()
            .oneshot(request(
                "/api/memory/list",
                Some(json!({"selection":selection,"input":{}})),
            ))
            .await
            .unwrap(),
    )
    .await;
    assert!(memories.to_string().contains("Native persisted body"));
    let knowledge = value(
        router
            .clone()
            .oneshot(request(
                "/api/knowledge/heads",
                Some(json!({"selection":selection,"input":{}})),
            ))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(knowledge["native"]["state"], "no_corpus");
    let source = value(
        router
            .clone()
            .oneshot(request(
                "/api/ast/source",
                Some(json!({"selection":selection,"source":{"path":"raw"}})),
            ))
            .await
            .unwrap(),
    )
    .await;
    assert!(source.to_string().contains("actual native payload"));
    assert!(!source.to_string().contains(&f.raw));
    f.server.shutdown().await.unwrap();
}
async fn status_of(router: &Router, path: &str, body: Option<Value>) -> StatusCode {
    router
        .clone()
        .oneshot(request(path, body))
        .await
        .unwrap()
        .status()
}
#[tokio::test]
async fn ui_api_reports_capabilities_status_task_writes_actors_and_symbols() {
    let f = fixture();
    let router = app(&f);
    let caps = value(
        router
            .clone()
            .oneshot(request("/api/capabilities", None))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(caps["mode"], "local");
    assert_eq!(caps["features"]["task_write"], true);
    assert_eq!(caps["features"]["hub"], false);
    assert_eq!(caps["features"]["semantic_search"], false);
    assert_eq!(caps["features"]["answers"], true);
    assert_eq!(
        caps["features"]["answer_refine"], caps["features"]["live"],
        "refining an Answer runs the same default agent as Live search"
    );
    let status = value(
        router
            .clone()
            .oneshot(request("/api/status", None))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(status["daemon"]["state"], "running");
    assert!(status["daemon"]["version"].is_string());
    assert_eq!(status["models"]["configured"], false);

    let tasks = f.server.task_server().unwrap();
    let credential = || crate::task_server::request::Credential {
        role_binding: None,
        bearer: Zeroizing::new(f.raw.clone()),
        origin: crate::task_server::request::Origin::Runtime,
    };
    let session = tasks
        .call(
            serde_json::from_value(json!({"input":{"kind":"session","title":"UI session"}}))
                .unwrap(),
            "save",
            true,
            credential(),
            CancellationToken::new(),
        )
        .await
        .unwrap_or_else(|_| panic!("session seed"))["id"]
        .clone();
    let task = tasks
        .call(
            serde_json::from_value(
                json!({"input":{"kind":"task","session_id":session,"title":"UI task"}}),
            )
            .unwrap(),
            "save",
            true,
            credential(),
            CancellationToken::new(),
        )
        .await
        .unwrap_or_else(|_| panic!("task seed"))["id"]
        .clone();
    let selected = &f.projects[0];
    let selection = json!({"project_dir":selected.0.root(),"project_id":selected.1,"project_version":selected.2.version()});

    let saved = value(
        router
            .clone()
            .oneshot(request(
                "/api/tasks/save",
                Some(json!({"selection":selection,"input":{"id":task,"status":"in_progress","flagged":true}})),
            ))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(saved, json!({"id":task,"status":"in_progress"}));
    let noted = value(
        router
            .clone()
            .oneshot(request(
                "/api/tasks/note",
                Some(json!({"selection":selection,"input":{"id":session,"body":"Halfway","next_step":"Review the diff"}})),
            ))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(noted["id"], session);
    // The UI changes existing records only, and the native input stays strict.
    for body in [
        json!({"selection":selection,"input":{"kind":"task","title":"New"}}),
        json!({"selection":selection,"input":{"id":task,"status":"done"}}),
    ] {
        assert_eq!(
            status_of(&router, "/api/tasks/save", Some(body)).await,
            StatusCode::BAD_REQUEST
        );
    }

    let record = value(
        router
            .clone()
            .oneshot(request(
                "/api/tasks/get",
                Some(json!({"selection":selection,"input":{"id":task,"history":true}})),
            ))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(record["flagged"], true);
    let owner = record["owner"].as_str().unwrap();
    assert_eq!(
        record["actors"][owner],
        json!({"name":"Local agents","kind":"agent"})
    );
    let now = value(
        router
            .clone()
            .oneshot(request(
                "/api/now/web/snapshot",
                Some(json!({"selection":selection})),
            ))
            .await
            .unwrap(),
    )
    .await;
    let card = &now["snapshot"]["sections"]["sessions"]["items"][0];
    assert_eq!(card["id"], session);
    assert_eq!(card["next_step"], "Review the diff");
    assert_eq!(card["progress_summary"], "Halfway");
    assert_eq!(now["actors"][owner]["kind"], "agent");

    let graph = json!({"project_dir":selected.0.root(),"project_version":selected.2.version()});
    for (path, body) in [
        (
            "/api/ast/symbol",
            json!({"selection":graph,"entity_key":""}),
        ),
        ("/api/ast/symbol", json!({"selection":graph})),
        (
            "/api/ast/impact",
            json!({"selection":graph,"entity_key":"k","depth":4}),
        ),
        (
            "/api/ast/impact",
            json!({"selection":graph,"entity_key":"k","direction":"sideways"}),
        ),
    ] {
        assert_eq!(
            status_of(&router, path, Some(body)).await,
            StatusCode::BAD_REQUEST,
            "{path}"
        );
    }
    assert_ne!(
        status_of(
            &router,
            "/api/ast/symbol",
            Some(json!({"selection":graph,"entity_key":"k1:missing"}))
        )
        .await,
        StatusCode::OK
    );
    assert_ne!(
        status_of(
            &router,
            "/api/index/status",
            Some(json!({"selection":selection,"input":{}}))
        )
        .await,
        StatusCode::NOT_FOUND
    );
    f.server.shutdown().await.unwrap();
}
#[tokio::test]
async fn routes_only_the_old_ui_used_are_gone() {
    let f = fixture();
    let router = app(&f);
    for path in [
        "/api/tasks/search",
        "/api/tasks/session",
        "/api/memory/contexts",
        "/api/knowledge/contexts",
        "/api/ast/contexts",
        "/api/hub/contexts",
        "/api/now/web/contexts",
        "/api/ast/imports",
        "/api/ast/sample",
    ] {
        assert_eq!(
            status_of(&router, path, Some(json!({"selection":{}}))).await,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
    // No longer a UI path at all: it reaches the next router (this fixture's 401 fallback).
    assert_eq!(
        status_of(
            &router,
            "/api/dream/local/status",
            Some(json!({"selection":{}}))
        )
        .await,
        StatusCode::UNAUTHORIZED
    );
    f.server.shutdown().await.unwrap();
}
#[tokio::test]
async fn live_routes_answer_locally_with_the_broker_shapes() {
    let f = fixture();
    let router = app(&f);
    let agents = value(
        router
            .clone()
            .oneshot(request("/api/live/agents", None))
            .await
            .unwrap(),
    )
    .await;
    assert!(agents["agents"].is_array());
    let sessions = value(
        router
            .clone()
            .oneshot(request("/api/live/sessions", None))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(sessions, json!({"sessions": []}));
    assert_eq!(
        status_of(&router, "/api/live/sessions/missing", None).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        status_of(&router, "/api/live/sessions", Some(json!({"prompt": "hi"}))).await,
        StatusCode::BAD_REQUEST
    );
    // Answer refinements answer directly too: their own body, and streams by turn id.
    assert_eq!(
        status_of(
            &router,
            "/api/answers/refine",
            Some(json!({"input": {"id": "x"}}))
        )
        .await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        status_of(&router, "/api/answers/refine/missing/events", None).await,
        StatusCode::NOT_FOUND
    );
    f.server.shutdown().await.unwrap();
}
#[test]
fn actors_are_named_or_labelled_wherever_an_identifier_appears() {
    let runtime = ulid::Ulid::generate();
    let other = ulid::Ulid::generate().to_string();
    let mut value = json!({"items":[{"owner":runtime.to_string(),"comments":[{"actor":other}]}],"title":"owner"});
    let known = vec![(runtime, graphit_auth::KnownActor::Runtime)];
    api::annotate_actors(&mut value, &known);
    assert_eq!(value["actors"][runtime.to_string()]["kind"], "agent");
    assert_eq!(value["actors"][&other]["kind"], "unknown");
    assert_eq!(
        value["actors"][&other]["name"],
        format!("Actor {}", &other[22..])
    );
    assert_eq!(value["actors"].as_object().unwrap().len(), 2);
}
#[tokio::test]
async fn local_ui_rejects_foreign_origins_hosts_and_simple_posts() {
    let f = fixture();
    let router = app(&f);
    let mut requests = Vec::new();
    let mut foreign = request("/api/tasks/contexts", Some(json!({"selection":{}})));
    foreign.headers_mut().insert(
        header::ORIGIN,
        header::HeaderValue::from_static("https://foreign.example"),
    );
    requests.push(foreign);
    let mut foreign = request("/auth/session", None);
    foreign.headers_mut().insert(
        header::HOST,
        header::HeaderValue::from_static("foreign.example:9876"),
    );
    requests.push(foreign);
    let mut simple = request("/api/tasks/contexts", Some(json!({"selection":{}})));
    simple.headers_mut().remove("x-graphit-request");
    requests.push(simple);
    let mut no_origin = request("/api/tasks/contexts", Some(json!({"selection":{}})));
    no_origin.headers_mut().remove(header::ORIGIN);
    requests.push(no_origin);
    let mut cross_site = request("/auth/session", None);
    cross_site.headers_mut().insert(
        "sec-fetch-site",
        header::HeaderValue::from_static("cross-site"),
    );
    requests.push(cross_site);
    for request in requests {
        assert_eq!(
            router.clone().oneshot(request).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        router
            .clone()
            .oneshot(request("/api/tasks/native/find", Some(json!({}))))
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    f.server.shutdown().await.unwrap();
}
/// Configure `name` as the installation's one provider, a Broker, as `provider add` does.
fn configure_broker(f: &super::super::test_fixture::Fixture, name: &str) {
    use graphit_auth::profile::{
        AiService, BrokerService, ProviderConfig, ProviderKind, S3Location, S3Source,
    };
    f.auth
        .issuer()
        .store()
        .mutate(|doc| {
            doc.add_provider(
                name.into(),
                ProviderConfig {
                    kind: ProviderKind::Broker(BrokerService {
                        endpoint: "https://broker.example".into(),
                        mcp_resource: None,
                        allow_anonymous: false,
                    }),
                    embedding: AiService::Disabled,
                    rerank: AiService::Disabled,
                    s3: S3Location {
                        bucket: None,
                        region: None,
                        endpoint: None,
                        prefix: None,
                        source: S3Source::BrokerScope,
                    },
                },
                1,
            )
        })
        .unwrap();
}
#[tokio::test]
async fn a_configured_broker_keeps_the_broker_boundary_and_its_removal_restores_local() {
    let f = fixture();
    let router = app(&f);
    let caps = |router: Router| async move {
        value(
            router
                .oneshot(request("/api/capabilities", None))
                .await
                .unwrap(),
        )
        .await
    };
    assert_eq!(caps(router.clone()).await["mode"], "local");
    // A Broker configured on the running daemon: the same server now serves Broker sign-in.
    configure_broker(&f, "broker");
    let broker = caps(router.clone()).await;
    assert_eq!(broker["mode"], "broker");
    assert_eq!(broker["features"]["hub"], true);
    assert_eq!(broker["features"]["task_write"], false);
    assert_eq!(
        router
            .clone()
            .oneshot(request(
                "/api/tasks/contexts",
                Some(json!({"selection":{}}))
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    // Removing the Broker brings the local provider, and the local UI, back.
    f.auth
        .issuer()
        .store()
        .mutate(|doc| doc.remove_provider("broker", 2))
        .unwrap();
    assert_eq!(caps(router).await["mode"], "local");
    f.server.shutdown().await.unwrap();
}

#[tokio::test]
async fn local_deadline_and_stop_preserve_their_failure_categories() {
    let mut expired = fixture();
    Arc::get_mut(&mut expired.server.0).unwrap().policy.timeout = Duration::from_nanos(1);
    let response = app(&expired)
        .oneshot(request(
            "/api/tasks/contexts",
            Some(json!({"selection":{}})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);
    expired.server.shutdown().await.unwrap();
    let stopped = fixture();
    stopped.stop.cancel();
    let response = app(&stopped)
        .oneshot(request(
            "/api/tasks/contexts",
            Some(json!({"selection":{}})),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    stopped.server.shutdown().await.unwrap();
}
