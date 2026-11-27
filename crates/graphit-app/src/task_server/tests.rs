use super::*;
mod git_records;

#[tokio::test]
async fn retained_project_version_reads_real_branch_across_checkouts_and_fences_retirement() {
    let (temp, server, raw) = fixture_with_root_names(&[], &["retained"]);
    let credential = || Credential {
        role_binding: None,
        bearer: zeroize::Zeroizing::new(raw.clone()),
        origin: Origin::Runtime,
    };
    let snapshot = server
        .record_snapshot()
        .unwrap_or_else(|_| panic!("retained metadata snapshot"));
    let (origin, id, current) = snapshot.projects[0].clone();
    let installation = InstallationPaths::resolve(
        Brand::default(),
        temp.path(),
        None,
        Some(&temp.path().join("installation")),
    )
    .unwrap();
    let retained = ProjectPaths::at(temp.path().join("retained"), &installation).unwrap();
    ProjectIdentityStore::at(&retained)
        .writer(Duration::from_secs(5), &Cancellation::default())
        .unwrap()
        .ensure_with_id(&ProjectMetadata::new("project").unwrap(), id)
        .unwrap();
    let checkout = GitCheckout::inspect(
        retained.root(),
        Duration::from_secs(5),
        &Cancellation::default(),
    )
    .unwrap();
    let version =
        VersionContext::select(&retained, checkout.as_checkout(), "retained", None, "").unwrap();
    server
        .0
        .live_projects
        .replace(
            Arc::new(vec![
                (origin.clone(), id, current),
                (retained.clone(), id, version),
            ]),
            0,
        )
        .unwrap();
    // This server has no watcher or background producer. The writes and reads
    // below use its real authenticated Task protocol and native dataset branches.
    let main = server.call(
        serde_json::from_value(json!({"input":{"kind":"session","title":"Main","description":"Main branch record","strategy":"Preserve isolation"}})).unwrap(),
        "save", true, credential(), CancellationToken::new(),
    ).await.unwrap_or_else(|e| panic!("main write: {}", e.code));
    let created = server.call(
        serde_json::from_value(json!({"selection":{"project_dir":retained.root(),"project_id":id,"project_version":"retained"},"input":{"kind":"session","title":"Retained","description":"Retained branch record","strategy":"Read through another checkout selector"}})).unwrap(),
        "save", true, credential(), CancellationToken::new(),
    ).await.unwrap_or_else(|e| panic!("retained write: {}", e.code));
    let session = created["id"].clone();
    // Records follow the checkout's branch: the default checkout cannot see it.
    let other_branch = server
        .call(
            serde_json::from_value(json!({"input":{"id":session}})).unwrap(),
            "get",
            false,
            credential(),
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert_eq!(other_branch.code, "task_not_found");
    let arguments = json!({"selection":{"project_dir":origin.root(),"project_id":id,"project_version":"retained"},"input":{"id":session}});
    let selected = server
        .call(
            serde_json::from_value(arguments.clone()).unwrap(),
            "get",
            false,
            credential(),
            CancellationToken::new(),
        )
        .await
        .unwrap_or_else(|e| panic!("retained read: {}", e.code));
    assert_eq!(selected["id"], session);
    assert_eq!(selected["kind"], "session");
    assert_ne!(selected["id"], main["id"]);
    for invalid in [
        json!({"selection":{"project_dir":origin.root(),"project_version":"absent"},"input":{"id":session}}),
        json!({"selection":{"project_dir":origin.root(),"project_id":"01ARZ3NDEKTSV4RRFFQ69G5FAW","project_version":"retained"},"input":{"id":session}}),
    ] {
        let error = server
            .call(
                serde_json::from_value(invalid).unwrap(),
                "get",
                false,
                credential(),
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, "selection_unavailable");
    }
    // Removing only the selected checkout fences it despite the retained
    // physical corpus and another active checkout of the same PROJECT.
    server
        .0
        .live_projects
        .retire_checkout(id, retained.root())
        .unwrap();
    let error = server
        .call(
            serde_json::from_value(arguments).unwrap(),
            "get",
            false,
            credential(),
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, "selection_unavailable");
    server.shutdown().await.unwrap();
}

#[test]
fn typed_response_bound_counts_encoded_unicode_and_escaping() {
    let native = json!({"literal": "π\n\"\\"});
    let exact = serde_json::to_vec(&native).unwrap().len();
    assert_eq!(super::bounded_value(&native, exact).unwrap(), native);
    assert_eq!(
        super::bounded_value(&native, exact - 1)
            .unwrap_err()
            .io_error_kind(),
        Some(std::io::ErrorKind::FileTooLarge)
    );
}

#[tokio::test]
async fn bounded_native_encoding_keeps_the_confirmed_write_observable() {
    let (_temp, mut server, raw) = fixture();
    Arc::get_mut(&mut server.0)
        .unwrap()
        .policy
        .content
        .max_output_bytes = 8;
    let credential = || Credential {
        role_binding: None,
        bearer: zeroize::Zeroizing::new(raw.clone()),
        origin: Origin::Runtime,
    };
    let failure = server.call(
        serde_json::from_value(json!({"input":{"kind":"session","title":"Committed bounded write","description":"Record before encoding","strategy":"Read the persisted current state"}})).unwrap(),
        "save", true, credential(), CancellationToken::new(),
    ).await.unwrap_err();
    assert_eq!(failure.code, "response_limit");
    assert!(failure.committed);
    while server.0.jobs.lock().await.join_next().await.is_some() {}
    Arc::get_mut(&mut server.0)
        .unwrap()
        .policy
        .content
        .max_output_bytes = 65536;
    let observed = server
        .call(
            serde_json::from_value(json!({"input":{"kind":"session"}})).unwrap(),
            "find",
            false,
            credential(),
            CancellationToken::new(),
        )
        .await
        .unwrap_or_else(|_| panic!("read committed session after bounded response failure"));
    assert!(observed.to_string().contains("Committed bounded write"));
    server.shutdown().await.unwrap();
}

use graphit_auth::{
    AdminSessionPolicy, IssuerAuthorityPolicy, IssuerLimits, Permission, ServiceAdmissionLimits,
    ServiceAuthorityInput, SourceAuthorityPolicy, TtlPolicy, profile::ProfileLimits,
};
use graphit_core::{
    auth_document::AuthDocumentLimits,
    brand::Brand,
    git_checkout::GitCheckout,
    module_settings::Module,
    project_identity::{ProjectIdentityStore, ProjectMetadata},
    project_paths::InstallationPaths,
};
use graphit_daemon::auth_startup::StartupPolicy;
use rmcp::{
    RoleClient, ServiceExt,
    service::RunningService,
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use std::num::NonZeroU32;
fn fixture() -> (tempfile::TempDir, TaskServer, String) {
    fixture_with_permissions(&[])
}
pub(crate) fn browser_fixture() -> (tempfile::TempDir, TaskServer, String) {
    fixture_with_permissions(&[Permission::ManageAuthProfiles])
}
fn fixture_with_permissions(extra: &[Permission]) -> (tempfile::TempDir, TaskServer, String) {
    fixture_with_root_names(extra, &[])
}
pub(crate) fn fixture_with_root_names(
    extra: &[Permission],
    additional_names: &[&str],
) -> (tempfile::TempDir, TaskServer, String) {
    fixture_with_user_permissions(extra, additional_names, None)
}
pub(crate) fn fixture_with_user_permissions(
    extra: &[Permission],
    additional_names: &[&str],
    user_permissions: Option<&[Permission]>,
) -> (tempfile::TempDir, TaskServer, String) {
    fixture_with_reference_permissions(extra, additional_names, user_permissions, false)
}
/// Select local persistence in signed-identity fixtures that do not exercise STS.
pub(crate) struct LocalRecordStorage;
impl graphit_auth::RecordStorageResolver for LocalRecordStorage {
    fn resolve<'a>(
        &'a self,
        admission: graphit_auth::RecordStorageAdmission<'a>,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = std::io::Result<Option<graphit_auth::RemoteRecordStorage>>,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            admission.recheck().map_err(std::io::Error::other)?;
            Ok(None)
        })
    }
}
pub(crate) fn fixture_with_reference_permissions(
    extra: &[Permission],
    additional_names: &[&str],
    user_permissions: Option<&[Permission]>,
    imports: bool,
) -> (tempfile::TempDir, TaskServer, String) {
    let temp = tempfile::tempdir().unwrap();
    let paths = InstallationPaths::resolve(
        Brand::default(),
        temp.path(),
        None,
        Some(&temp.path().join("installation")),
    )
    .unwrap();
    let cancel = Cancellation::default();
    let content = ContentLimits {
        max_input_bytes: 65536,
        max_output_bytes: 65536,
        max_depth: 32,
        max_nodes: 4096,
        max_scalar_bytes: 4096,
        max_collection_entries: 64,
    };
    let ctx =
        RequestContext::new(content, &cancel, Instant::now() + Duration::from_secs(30)).unwrap();

    let permissions: Vec<_> = [
        Permission::Read(Module::Task),
        Permission::WriteTask,
        Permission::WriteOwnTask,
        Permission::CoordinateTask,
        Permission::ManageAccessGrants,
        Permission::Delegate,
    ]
    .iter()
    .chain(extra)
    .copied()
    .collect();
    let source = || SourceAuthorityPolicy {
        ordinary: &permissions,
        administrative: &permissions,
        sessions: AdminSessionPolicy {
            lifetime: Duration::from_secs(900),
            maximum: Duration::from_secs(3600),
        },
    };
    let mut authority = IssuerAuthorityPolicy::new(
        source(),
        source(),
        IssuerLimits {
            max_permissions: 64,
            max_scope_bytes: 65536,
            max_parent_bearer_bytes: 4096,
        },
        ServiceAuthorityInput {
            rules: &[],
            limits: ServiceAdmissionLimits {
                max_rules: 16,
                max_binding_bytes: 8192,
            },
            native_refresh_margin: Duration::ZERO,
        },
    )
    .unwrap();
    if let Some(permissions) = user_permissions {
        authority = authority
            .with_incoming_user_permissions("broker", permissions)
            .unwrap()
            .with_incoming_user_permissions(
                "seed",
                &[
                    Permission::ReadUser,
                    Permission::Read(Module::Memory),
                    Permission::MutateUser,
                    Permission::WriteMemory,
                ],
            )
            .unwrap();
    }
    if imports {
        authority = authority
            .with_web_imported_knowledge_read("broker")
            .unwrap()
            .with_web_installed_hub_read("broker")
            .unwrap();
    }
    let policy = StartupPolicy {
        document: AuthDocumentLimits::new(65536).unwrap(),
        profiles: ProfileLimits {
            bytes: 65536,
            nodes: 4096,
            scalar_bytes: 4096,
            collection_entries: 64,
            providers: 16,
            profiles: 16,
        },
        authority,
        ttl: TtlPolicy {
            ttl: Duration::from_secs(900),
            maximum: Duration::from_secs(3600),
            refresh_margin: Duration::from_secs(120),
        },
    };
    let root = temp.path().join("project");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("raw"), "actual native payload").unwrap();
    let project = ProjectPaths::at(&root, &paths).unwrap();
    let mut trusted_projects = vec![project.clone()];
    for name in additional_names {
        let additional_root = temp.path().join(name);
        std::fs::create_dir_all(&additional_root).unwrap();
        trusted_projects.push(ProjectPaths::at(&additional_root, &paths).unwrap());
    }
    let auth = Arc::new(DaemonAuth::start(&paths, &trusted_projects, policy, &ctx).unwrap());
    auth.issuer()
        .set_record_storage_resolver(Arc::new(LocalRecordStorage))
        .unwrap();
    let raw = {
        let key = auth.runtime().check(ctx.snapshot()).unwrap();
        String::from_utf8(key.secret(ctx.snapshot()).unwrap().to_vec()).unwrap()
    };
    let id = ProjectIdentityStore::at(&project)
        .writer(Duration::from_secs(5), &cancel)
        .unwrap()
        .ensure(&ProjectMetadata::new("project").unwrap())
        .unwrap()
        .id();
    let checkout = GitCheckout::inspect(&root, Duration::from_secs(5), &cancel).unwrap();
    let version = VersionContext::select(&project, checkout.as_checkout(), "", None, "").unwrap();
    let read = TaskStoreReadLimits {
        batch_rows: NonZeroU32::new(16).unwrap(),
    };
    let policy = TaskPolicy {
        imported_knowledge: None,
        content,
        timeout: Duration::from_secs(30),

        read,
        write: TaskStoreWriteLimits {
            read,
            references: graphit_records::task_store::TaskReferencesInputLimits {
                max_entries: std::num::NonZeroUsize::new(content.max_collection_entries).unwrap(),
                max_text_bytes: std::num::NonZeroUsize::new(content.max_input_bytes).unwrap(),
            },
        },
        role_reference: ProjectionLimits::new(128, 32, 128, 32).unwrap(),
        binding: NativeBinding::KiroV3,
    };
    let server = TaskServer::new(
        auth,
        Arc::new(vec![(project, id, version)]),
        0,
        policy,
        CancellationToken::new(),
    )
    .unwrap();
    (temp, server, raw)
}

fn listener() -> BoundListener {
    graphit_core::tcp_listener::reserve(
        graphit_core::tcp_listener::Options {
            address: std::net::Ipv4Addr::LOCALHOST.into(),
            ports: graphit_core::tcp_listener::PortSelection::Ephemeral,
            timeout: Duration::from_secs(5),
        },
        &Cancellation::default(),
    )
    .unwrap()
}
async fn connect(uri: String, raw: Option<&str>) -> RunningService<RoleClient, ()> {
    let mut headers = std::collections::HashMap::new();
    if let Some(raw) = raw {
        let mut header = axum::http::HeaderValue::from_str(&format!("Bearer {raw}")).unwrap();
        header.set_sensitive(true);
        headers.insert(axum::http::header::AUTHORIZATION, header);
        headers.insert(
            axum::http::HeaderName::from_static("x-graphit-auth-origin"),
            axum::http::HeaderValue::from_static("runtime"),
        );
    }
    ().serve(StreamableHttpClientTransport::with_client(
        reqwest::Client::new(),
        StreamableHttpClientTransportConfig::with_uri(uri).custom_headers(headers),
    ))
    .await
    .unwrap()
}
async fn call(
    client: &RunningService<RoleClient, ()>,
    name: &str,
    arguments: Value,
    error: bool,
) -> Value {
    let mut arguments = arguments.as_object().unwrap().clone();
    arguments.insert("ai_optimized".into(), Value::Bool(false));
    let result = client
        .call_tool(CallToolRequestParams::new(name.to_owned()).with_arguments(arguments))
        .await
        .unwrap();
    let value: Value = serde_json::from_str(&result.content[0].as_text().unwrap().text).unwrap();
    assert_eq!(
        result.is_error,
        Some(error),
        "{name}: {:?}",
        value.get("code")
    );
    value
}
#[tokio::test]
async fn task_mcp_uses_toon_by_default_and_strict_explicit_json() {
    let (_temp, server, raw) = fixture();
    let listener = listener();
    let address = listener.address();
    let serving = server.clone();
    let served = tokio::spawn(async move { serving.serve_listener(listener).await });
    let client = connect(format!("http://{address}/mcp"), Some(&raw)).await;
    let tools = client.peer().list_all_tools().await.unwrap();
    let query = tools
        .iter()
        .find(|tool| tool.name == "graphit_task_find")
        .unwrap();
    assert_eq!(
        query.input_schema["properties"]["ai_optimized"]["default"],
        true
    );
    let input = json!({"input":{}});
    let toon = client
        .peer()
        .call_tool(
            CallToolRequestParams::new("graphit_task_find")
                .with_arguments(input.as_object().unwrap().clone()),
        )
        .await
        .unwrap();
    assert_eq!(toon.is_error, Some(false));
    assert!(toon.structured_content.is_none());
    assert!(toon.content[0].as_text().unwrap().text.contains("items"));
    let explicit = call(&client, "graphit_task_find", input.clone(), false).await;
    assert_eq!(explicit["items"], json!([]));
    let mut invalid = input.as_object().unwrap().clone();
    invalid.insert("ai_optimized".into(), Value::String("false".into()));
    assert!(
        client
            .peer()
            .call_tool(CallToolRequestParams::new("graphit_task_find").with_arguments(invalid))
            .await
            .is_err()
    );
    client.cancel().await.unwrap();
    server.shutdown().await.unwrap();
    served.await.unwrap().unwrap();
}

#[test]
fn schema_selection_and_confirmed_errors_preserve_native_contract() {
    let (_temp, server, _raw) = fixture();
    let note_tool = catalog::tools()
        .iter()
        .find(|tool| tool.name == "graphit_task_note")
        .unwrap();
    let input = &note_tool.input_schema["properties"]["input"];
    assert_eq!(input["additionalProperties"], false);
    assert_eq!(input["required"], json!(["id", "body"]));
    for removed in ["lease_ms", "idempotency_key", "target", "claim", "reason"] {
        assert!(input["properties"].get(removed).is_none(), "{removed}");
    }
    let snapshot = server
        .record_snapshot()
        .unwrap_or_else(|_| panic!("live metadata fixture"));
    let root = &snapshot.projects[0].0;
    let selection: request::Selection = serde_json::from_value(json!({
        "project_dir":graphit_core::native_path::NativePath::new(root.root().to_owned()).unwrap(),
        "project_id":snapshot.projects[0].1
    }))
    .unwrap();
    assert_eq!(selection.select(&snapshot.projects, 0).unwrap(), 0);
    let duplicated = vec![snapshot.projects[0].clone(), snapshot.projects[0].clone()];
    assert_eq!(
        selection.select(&duplicated, 0).unwrap_err(),
        "selection_ambiguous"
    );
    let failure = Failure::store(TaskStoreError::Confirmed {
        version: 42,
        cause: Box::new(TaskStoreError::MissingTask),
    });
    assert!(failure.committed);
    let value = serde_json::to_value(failure).unwrap();
    assert_eq!(
        value,
        json!({"code":"write_confirmed","message":"task not found"})
    );
    let invalid =
        serde_json::to_value(Failure::store(TaskStoreError::Invalid("blank title"))).unwrap();
    assert_eq!(
        invalid,
        json!({"code":"invalid_native_input","message":"blank title"})
    );
    assert!(
        catalog::tools()
            .iter()
            .all(|tool| tool.input_schema["additionalProperties"] == false)
    );
}

#[tokio::test]
async fn managed_role_is_verified_per_call_and_revocation_denies_next_request() {
    use graphit_auth::{Permission, RoleDefinition};
    use graphit_core::native_path::NativePath;
    use graphit_hub::{ArtifactType, SourceOrigin, SourceRecord, SourceRef, native::Role};
    let (_temp, server, raw) = fixture();
    let cancel = Cancellation::default();
    let original = RequestContext::new(
        server.0.policy.content,
        &cancel,
        Instant::now() + Duration::from_secs(30),
    )
    .unwrap();
    let snapshot = server
        .record_snapshot()
        .unwrap_or_else(|_| panic!("live metadata fixture"));
    let (paths, id, version) = &snapshot.projects[0];
    let project = PublicationScope::project(paths, *id).unwrap();

    let scope = ScopeInput {
        installation: server.0.auth.installation(),
        project: Some(ProjectSelection {
            scope: &project,
            version,
        }),
        providers: &[],
        binding: NativeBinding::KiroV3,
        global_version: "",
    };
    let issuer = server.0.auth.issuer();
    let caller = issuer.authenticate_runtime(&raw, &original).unwrap();
    let admin = issuer.bootstrap_admin(&caller).unwrap();
    let parent = issuer.admin_parent(&caller, &admin).unwrap();
    let source = SourceRef::restore(
        SourceRecord {
            remote_file_origin: None,
            archive_sha256: None,
            origin: SourceOrigin::LocalLink,
            producer: *id,
            artifact_type: ArtifactType::Agent,
            id: "roles/scout".into(),
            physical_id: None,
            version: "1.0.0".into(),
            root: NativePath::new(paths.root().to_owned()).unwrap(),
        },
        server.0.policy.role_reference,
    )
    .unwrap();
    let permissions = [Permission::Read(Module::Task)];
    let definition = RoleDefinition::new(
        Role::Scout,
        &source,
        NativeBinding::KiroV3,
        &permissions,
        [7; 32],
        IssuerLimits {
            max_permissions: 64,
            max_scope_bytes: 65536,
            max_parent_bearer_bytes: 4096,
        },
    )
    .unwrap();
    let reference = definition.reference().clone();
    issuer.register_definition(&parent, definition).unwrap();
    let run = issuer
        .start_run(&parent, &scope, Duration::from_secs(30))
        .unwrap();
    let bearer = issuer
        .issue(&parent, &run, &reference, &permissions, &scope)
        .unwrap();
    let reference = String::from_utf8(
        reference
            .encode(server.0.policy.content.max_input_bytes, &original)
            .unwrap(),
    )
    .unwrap();
    let socket = listener();
    let uri = format!("http://{}/mcp", socket.address());
    let serving = server.clone();
    let served = tokio::spawn(async move { serving.serve_listener(socket).await });
    let mut headers = std::collections::HashMap::new();
    let mut header =
        axum::http::HeaderValue::from_str(&format!("Bearer {}", bearer.expose_for_transport()))
            .unwrap();
    header.set_sensitive(true);
    headers.insert(axum::http::header::AUTHORIZATION, header);
    headers.insert(
        axum::http::HeaderName::from_static("x-graphit-auth-origin"),
        axum::http::HeaderValue::from_static("role"),
    );
    headers.insert(
        axum::http::HeaderName::from_static("x-graphit-role-reference"),
        axum::http::HeaderValue::from_str(&reference).unwrap(),
    );
    let client = ()
        .serve(StreamableHttpClientTransport::with_client(
            reqwest::Client::new(),
            StreamableHttpClientTransportConfig::with_uri(uri).custom_headers(headers),
        ))
        .await
        .unwrap();
    let read = call(&client, "graphit_task_find", json!({"input":{}}), false).await;
    assert_eq!(read["items"], json!([]));
    let denied = call(
        &client,
        "graphit_task_save",
        json!({"input":{"kind":"session","title":"Denied","strategy":"read"}}),
        true,
    )
    .await;
    assert_eq!(denied["code"], "authentication_or_permission_denied");
    let denied = call(
        &client,
        "graphit_task_note",
        json!({"input":{"id":"00000000000000000000000001","body":"Denied"}}),
        true,
    )
    .await;
    assert_eq!(denied["code"], "authentication_or_permission_denied");
    issuer.revoke(&parent, &bearer).unwrap();
    let denied = call(&client, "graphit_task_find", json!({"input":{}}), true).await;
    assert_eq!(denied["code"], "authentication_or_permission_denied");
    client.cancel().await.unwrap();
    server.shutdown().await.unwrap();
    served.await.unwrap().unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn blocking_native_job_keeps_scheduler_cancel_and_owned_shutdown_live() {
    let (_temp, server, raw) = fixture();
    let (started, observed) = oneshot::channel();
    let (release, waiting) = std::sync::mpsc::channel();
    *server.0.gate.lock().unwrap() = Some((started, waiting));
    let (progressed, progress) = std::sync::mpsc::channel();
    // This is a deadlock watchdog, not a latency assertion. A regression that runs
    // the blocking receive on this current-thread scheduler must still release it.
    let watchdog = std::thread::spawn(move || {
        let scheduler_progressed = progress.recv_timeout(Duration::from_secs(5)).is_ok();
        let _ = release.send(());
        scheduler_progressed
    });
    let transport_cancel = CancellationToken::new();
    let caller = server.clone();
    let transport = transport_cancel.clone();
    let pending = tokio::spawn(async move {
        caller
            .call(
                serde_json::from_value(json!({})).unwrap(),
                "session_heads",
                false,
                Credential {
                    role_binding: None,
                    bearer: zeroize::Zeroizing::new(raw),
                    origin: Origin::Runtime,
                },
                transport,
            )
            .await
    });
    let original_cancel = observed.await.unwrap();
    transport_cancel.cancel();
    assert_eq!(pending.await.unwrap().unwrap_err().code, "cancelled");
    assert!(original_cancel.is_cancelled());
    // The native job remains owned after its transport ends. Cancelling one
    // shutdown waiter must leave it available for the next waiter to join.
    let first = server.clone();
    let (closing, closing_started) = oneshot::channel();
    let shutdown = tokio::spawn(async move {
        closing.send(()).unwrap();
        first.shutdown().await
    });
    closing_started.await.unwrap();
    assert!(!shutdown.is_finished());
    shutdown.abort();
    assert!(shutdown.await.unwrap_err().is_cancelled());
    let second = server.clone();
    let (closing, closing_started) = oneshot::channel();
    let shutdown = tokio::spawn(async move {
        closing.send(()).unwrap();
        second.shutdown().await
    });
    closing_started.await.unwrap();
    assert!(!shutdown.is_finished());
    progressed
        .send(())
        .expect("scheduler must progress while native work blocks");
    shutdown.await.unwrap().unwrap();
    assert!(
        watchdog.join().unwrap(),
        "native work blocked the async scheduler"
    );
    assert!(server.0.jobs.lock().await.is_empty());
}

#[tokio::test]
async fn sdk_cancellation_drains_native_writer_wait_without_publishing() {
    use rmcp::model::{CallToolRequest, ClientRequest};
    let (_temp, server, raw) = fixture();
    let cancel = Cancellation::default();
    let original = RequestContext::new(
        server.0.policy.content,
        &cancel,
        Instant::now() + Duration::from_secs(30),
    )
    .unwrap();
    let snapshot = server
        .record_snapshot()
        .unwrap_or_else(|_| panic!("live metadata fixture"));
    let (paths, id, _version) = &snapshot.projects[0];
    let project = PublicationScope::project(paths, *id).unwrap();
    let path = project.runtime_root().join("task/writer.lock");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let writer = graphit_core::file_lock::FileLock::acquire_in_existing_parent_until(
        &path,
        original.snapshot().deadline(),
        original.snapshot().cancellation(),
    )
    .unwrap();
    let socket = listener();
    let uri = format!("http://{}/mcp", socket.address());
    let serving = server.clone();
    let served = tokio::spawn(async move { serving.serve_listener(socket).await });
    let client = connect(uri, Some(&raw)).await;
    let pending=client.send_cancellable_request(
        ClientRequest::CallToolRequest(CallToolRequest::new(
            CallToolRequestParams::new("graphit_task_save").with_arguments(json!({"input":{
                "kind":"session","title":"Cancelled","description":"Actual SDK writer wait","strategy":"cancel"
            }}).as_object().unwrap().clone())
        )),Default::default()
    ).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if !server.0.jobs.lock().await.is_empty() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    pending.cancel(None).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), server.shutdown())
        .await
        .unwrap()
        .unwrap();
    assert!(server.0.jobs.lock().await.is_empty());
    served.await.unwrap().unwrap();
    client.cancel().await.unwrap();
    drop(writer);
    cancel.cancel();
    let cancelled_original = Box::pin(execute(
        &server.0,
        &server.0.live_projects.snapshot().unwrap().projects,
        0,
        Operation::Read(graphit_records::task_protocol::ReadRequest::SessionHeads),
        Credential {
            role_binding: None,
            bearer: zeroize::Zeroizing::new(raw.clone()),
            origin: Origin::Runtime,
        },
        &original,
    ))
    .await;
    assert!(matches!(
        cancelled_original,
        Err(Failure {
            code: "request_cancelled_or_expired",
            ..
        })
    ));
    let snapshot = server
        .record_snapshot()
        .unwrap_or_else(|_| panic!("live metadata fixture"));
    let reopened = TaskServer::new(
        Arc::clone(&server.0.auth),
        Arc::clone(&snapshot.projects),
        0,
        server.0.policy.clone(),
        CancellationToken::new(),
    )
    .unwrap();
    let observed = reopened
        .call(
            serde_json::from_value(json!({})).unwrap(),
            "session_heads",
            false,
            Credential {
                role_binding: None,
                bearer: zeroize::Zeroizing::new(raw),
                origin: Origin::Runtime,
            },
            CancellationToken::new(),
        )
        .await
        .unwrap_or_else(|_| panic!("read native corpus after cancellation"));
    assert_eq!(observed["result"], "NoCorpus");
    reopened.shutdown().await.unwrap();
}

pub(crate) fn browser_provider(
    server: &TaskServer,
    raw: &str,
    endpoint: &str,
    remove: bool,
) -> u64 {
    use graphit_auth::{
        profile::{AiService, BrokerService, ProviderConfig, ProviderKind, S3Location, S3Source},
        profile_manager::{NativeProfileManager, ProfileManagerAuthority},
    };
    let cancel = Cancellation::default();
    let original = RequestContext::new(
        server.0.policy.content,
        &cancel,
        Instant::now() + Duration::from_secs(30),
    )
    .unwrap();
    let issuer = server.0.auth.issuer();
    let caller = issuer.authenticate_runtime(raw, &original).unwrap();
    let session = issuer.bootstrap_admin(&caller).unwrap();
    let parent = issuer.admin_parent(&caller, &session).unwrap();
    let manager = NativeProfileManager::new(issuer);
    let snapshot = manager
        .begin(ProfileManagerAuthority::Admin(&parent))
        .unwrap();
    let revision = snapshot.revision();
    let publication = if remove {
        manager
            .remove_provider(snapshot, "broker", false, revision)
            .unwrap()
    } else {
        manager
            .add_provider(
                snapshot,
                "broker".into(),
                ProviderConfig {
                    kind: ProviderKind::Broker(BrokerService {
                        endpoint: endpoint.into(),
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
                revision,
                1,
            )
            .unwrap()
    };
    assert_eq!(
        publication,
        graphit_core::auth_document::publication::AuthPublicationEffect::Applied
    );

    if remove {
        return 0;
    }
    let snapshot = manager
        .begin(ProfileManagerAuthority::Admin(&parent))
        .unwrap();
    snapshot
        .providers()
        .find(|p| p.name() == "broker")
        .unwrap()
        .revision()
}
/// Seed records through the native wire. Fixtures describe the seed with a
/// small verb vocabulary; each verb maps to one lean `save` or `note`.
pub(crate) async fn seed_browser(
    server: &TaskServer,
    raw: &str,
    operation: &str,
    mut input: Value,
) -> Value {
    let target = |input: &Value| input["target"]["id"].clone();
    let (operation, input) = match operation {
        "create_session" | "create_task" => {
            let object = input.as_object_mut().unwrap();
            object.remove("idempotency_key");
            if let Some(checks) = object.remove("checks") {
                let acceptance: Vec<_> = checks
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|check| check["kind"] == "acceptance")
                    .map(|check| check["text"].clone())
                    .collect();
                object.insert("acceptance".into(), json!(acceptance));
            }
            let kind = if operation == "create_task" {
                "task"
            } else {
                "session"
            };
            object.insert("kind".into(), json!(kind));
            ("save", input)
        }
        "claim_task" | "claim_session" => {
            ("save", json!({"id":input["id"],"status":"in_progress"}))
        }
        "complete_task" => ("save", json!({"id":input["id"],"status":"completed"})),
        "cancel_task" => ("save", json!({"id":input["id"],"status":"cancelled"})),
        "set_task_flag" => (
            "save",
            json!({"id":target(&input),"flagged":input["flagged"]}),
        ),
        "add_task_comment" => {
            let mut note = json!({"id":target(&input),"kind":input["kind"],"body":input["body"]});
            if let Some(references) = input.get("references") {
                note["references"] = references.clone();
            }
            ("note", note)
        }
        "progress_task" | "checkpoint_session" => {
            let mut note =
                json!({"id":target(&input),"body":input["summary"],"next_step":input["next_step"]});
            if let Some(references) = input.get("references") {
                note["references"] = references.clone();
            }
            ("note", note)
        }
        other => panic!("unknown seed verb {other}"),
    };
    let written = server
        .call(
            serde_json::from_value(json!({"input":input})).unwrap(),
            operation,
            true,
            Credential {
                role_binding: None,
                bearer: zeroize::Zeroizing::new(raw.to_owned()),
                origin: Origin::Runtime,
            },
            CancellationToken::new(),
        )
        .await
        .unwrap_or_else(|e| panic!("native seed: {}", e.code));
    // Fixtures read the record id as `id` (sessions) or `specification.id` (tasks).
    json!({"id":written["id"],"status":written["status"],"specification":{"id":written["id"]}})
}
pub(crate) fn reopen_browser(server: &TaskServer) -> TaskServer {
    let snapshot = server
        .record_snapshot()
        .unwrap_or_else(|_| panic!("live metadata fixture"));
    TaskServer::new(
        Arc::clone(&server.0.auth),
        Arc::clone(&snapshot.projects),
        snapshot.current.expect("active fixture"),
        server.0.policy.clone(),
        CancellationToken::new(),
    )
    .unwrap()
}
pub(crate) fn browser_selection(server: &TaskServer) -> Value {
    let snapshot = server
        .record_snapshot()
        .unwrap_or_else(|_| panic!("live metadata fixture"));
    let (paths, id, version) = &snapshot.projects[snapshot.current.expect("active fixture")];
    json!({"project_dir":graphit_core::native_path::NativePath::new(paths.root().to_owned()).unwrap(),"project_id":id,"project_version":version.version()})
}

mod workspace;
pub(crate) use workspace::browser_workspace_fixture;
#[cfg(target_os = "linux")]
pub(crate) use workspace::{knowledge_workspace_fixture, memory_workspace_fixture};

#[test]
fn reference_failure_mapping_preserves_request_status_and_confirmed_cause() {
    use graphit_records::reference_projection::ReferenceProjectionError;
    let request = Failure::store(TaskStoreError::Reference(
        ReferenceProjectionError::Request(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "fixture deadline",
        )),
    ));
    assert_eq!(request.code, "request_cancelled_or_expired");
    assert_eq!(request.status(), StatusCode::REQUEST_TIMEOUT);
    let projection = Failure::store(TaskStoreError::Reference(
        ReferenceProjectionError::InvalidShape,
    ));
    assert_eq!(projection.code, "reference_projection_failure");
    assert_eq!(projection.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let confirmed = Failure::store(TaskStoreError::Confirmed {
        version: 42,
        cause: Box::new(TaskStoreError::Reference(
            ReferenceProjectionError::InvalidShape,
        )),
    });
    assert_eq!(confirmed.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let value = serde_json::to_value(confirmed).unwrap();
    assert_eq!(value["code"], "write_confirmed");
    assert_eq!(value["confirmed_version"], 42);
    assert_eq!(value["committed"], true);
    assert_eq!(value["cause"]["code"], "reference_projection_failure");
}

#[tokio::test]
async fn retired_selection_after_admission_wait_cannot_deliver_healthy_read() {
    let (_temp, server, raw) = fixture();
    let credential = || Credential {
        role_binding: None,
        bearer: zeroize::Zeroizing::new(raw.clone()),
        origin: Origin::Runtime,
    };
    let created = server.call(
        serde_json::from_value(json!({"input":{"kind":"session","title":"Retirement","description":"Real SDK corpus remains present","strategy":"Fence accepted work"}})).unwrap(),
        "save", true, credential(), CancellationToken::new(),
    ).await.unwrap_or_else(|_| panic!("fixture Session creation failed"));
    let id = created["id"].clone();
    let before = server
        .call(
            serde_json::from_value(json!({"input":{"id":id}})).unwrap(),
            "get",
            false,
            credential(),
            CancellationToken::new(),
        )
        .await
        .unwrap_or_else(|_| panic!("fixture Session read failed"));
    assert_eq!(before["id"], id);
    let snapshot = server
        .record_snapshot()
        .unwrap_or_else(|_| panic!("live metadata fixture"));
    let (paths, project_id, _) = &snapshot.projects[0];
    let queue = server.0.jobs.lock().await;
    let mut pending = Box::pin(server.call(
        serde_json::from_value(json!({"input":{"id":id}})).unwrap(),
        "get",
        false,
        credential(),
        CancellationToken::new(),
    ));
    std::future::poll_fn(|context| {
        assert!(pending.as_mut().poll(context).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    server
        .0
        .live_projects
        .retire_checkout(*project_id, paths.root())
        .unwrap();
    assert!(paths.brand_directory().exists());
    drop(queue);
    let result = pending.await;
    assert!(matches!(
        result,
        Err(Failure {
            code: "selection_unavailable",
            ..
        })
    ));
    server.shutdown().await.unwrap();
    assert!(server.0.jobs.lock().await.is_empty());
}

#[test]
fn storage_io_failure_mapping_preserves_auth_and_never_exposes_private_causes() {
    use graphit_auth::{ServiceUseError, profile::ProfileError};
    for kind in [
        std::io::ErrorKind::Interrupted,
        std::io::ErrorKind::TimedOut,
    ] {
        let failure = Failure::store(TaskStoreError::Request(std::io::Error::new(
            kind,
            "private storage canary",
        )));
        assert_eq!(failure.code, "request_cancelled_or_expired");
        assert_eq!(failure.status(), StatusCode::REQUEST_TIMEOUT);
    }
    for error in [
        std::io::Error::new(std::io::ErrorKind::PermissionDenied, "private token canary"),
        std::io::Error::other(ServiceUseError::Profile(ProfileError::Stale)),
    ] {
        let failure = Failure::store(TaskStoreError::Request(error));
        assert_eq!(failure.code, "authentication_or_permission_denied");
        assert_eq!(failure.status(), StatusCode::FORBIDDEN);
        assert!(!serde_json::to_string(&failure).unwrap().contains("canary"));
    }
    for kind in [
        std::io::ErrorKind::Other,
        std::io::ErrorKind::NotFound,
        std::io::ErrorKind::InvalidData,
    ] {
        let failure = Failure::store(TaskStoreError::Request(std::io::Error::new(
            kind,
            "private storage canary",
        )));
        assert_eq!(failure.code, "store_failure");
        assert_eq!(failure.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert!(!serde_json::to_string(&failure).unwrap().contains("canary"));
    }
}
