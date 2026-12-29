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

use graphit_auth::{AuthPolicy, Permission, WebPolicy, profile::ProfileLimits};
use graphit_core::{
    brand::Brand,
    git_checkout::GitCheckout,
    module_settings::Module,
    project_identity::{ProjectIdentityStore, ProjectMetadata},
    project_paths::InstallationPaths,
};
use graphit_daemon::auth_startup::StartupPolicy;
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
        _: &'a graphit_auth::Principal,
        _: graphit_auth::RecordStorageScope,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = std::io::Result<Option<graphit_auth::RemoteRecordStorage>>,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async { Ok(None) })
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
    let web = WebPolicy {
        user: user_permissions.map_or_else(Vec::new, <[Permission]>::to_vec),
        imported_reads: imports,
    };
    let policy = StartupPolicy {
        profiles: ProfileLimits {
            bytes: 65536,
            nodes: 4096,
            scalar_bytes: 4096,
            collection_entries: 64,
            providers: 16,
            profiles: 16,
        },
        authority: AuthPolicy {
            runtime: permissions.clone(),
            local: permissions,
            web,
            ..AuthPolicy::default()
        },
    };
    let root = temp.path().join("project");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("raw"), "actual native payload").unwrap();
    let project = ProjectPaths::at(&root, &paths).unwrap();
    for name in additional_names {
        std::fs::create_dir_all(temp.path().join(name)).unwrap();
    }
    let auth = Arc::new(DaemonAuth::start(&paths, policy, &ctx).unwrap());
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

/// The runtime caller of a fixture and the record service's Memory (and Answer) read limits.
/// Only the Unix agent-run tests (Live, refine) read with it.
#[cfg(unix)]
pub(crate) fn runtime_reader(
    server: &TaskServer,
    raw: &str,
) -> (
    graphit_auth::Principal,
    graphit_records::memory_store::MemoryStoreReadLimits,
) {
    (
        server.0.auth.issuer().authenticate_runtime(raw).unwrap(),
        crate::foreground_memory::limits(&server.0.policy).unwrap(),
    )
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
/// One native Task operation over `/api/tasks/native/{operation}`.
async fn call(
    base: &str,
    headers: &reqwest::header::HeaderMap,
    operation: &str,
    arguments: Value,
    error: bool,
) -> Value {
    let response = reqwest::Client::new()
        .post(format!("{base}/api/tasks/native/{operation}"))
        .headers(headers.clone())
        .json(&arguments)
        .send()
        .await
        .unwrap();
    assert_eq!(!response.status().is_success(), error, "{operation}");
    response.json().await.unwrap()
}
#[test]
fn schema_selection_and_confirmed_errors_preserve_native_contract() {
    let (_temp, server, _raw) = fixture();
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
    let issuer = server.0.auth.issuer();
    let parent = issuer.authenticate_runtime(&raw).unwrap();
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
    )
    .unwrap();
    let reference = definition.reference().clone();
    let bearer = issuer
        .issue_role(
            &parent,
            &definition,
            ProjectSelection {
                scope: &project,
                version,
            },
            &permissions,
            Duration::from_secs(30),
        )
        .unwrap()
        .bearer;
    let reference = String::from_utf8(
        reference
            .encode(server.0.policy.content.max_input_bytes, &original)
            .unwrap(),
    )
    .unwrap();
    let socket = listener();
    let base = format!("http://{}", socket.address());
    let serving = server.clone();
    let served = tokio::spawn(async move { serving.serve_listener(socket).await });
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        axum::http::header::AUTHORIZATION,
        axum::http::HeaderValue::from_str(&format!("Bearer {}", bearer.expose_for_transport()))
            .unwrap(),
    );
    headers.insert(
        "x-graphit-auth-origin",
        axum::http::HeaderValue::from_static("role"),
    );
    headers.insert(
        "x-graphit-role-reference",
        axum::http::HeaderValue::from_str(&reference).unwrap(),
    );
    let read = call(&base, &headers, "find", json!({"input":{}}), false).await;
    assert_eq!(read["items"], json!([]));
    let denied = call(
        &base,
        &headers,
        "save",
        json!({"input":{"kind":"session","title":"Denied","strategy":"read"}}),
        true,
    )
    .await;
    assert_eq!(
        denied["error"]["code"],
        "authentication_or_permission_denied"
    );
    let denied = call(
        &base,
        &headers,
        "note",
        json!({"input":{"id":"00000000000000000000000001","body":"Denied"}}),
        true,
    )
    .await;
    assert_eq!(
        denied["error"]["code"],
        "authentication_or_permission_denied"
    );
    issuer.revoke(&bearer).unwrap();
    let denied = call(&base, &headers, "find", json!({"input":{}}), true).await;
    assert_eq!(
        denied["error"]["code"],
        "authentication_or_permission_denied"
    );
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
async fn cancelled_original_and_reopened_reads_keep_the_native_writer_contract() {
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
    assert_eq!(observed["items"], json!([]));
    reopened.shutdown().await.unwrap();
}

/// The MCP resource Incoming users' tokens name on the installation's Broker provider.
pub(crate) const BROKER_MCP_RESOURCE: &str = "https://mcp.example/user-memory";

pub(crate) fn browser_provider(
    server: &TaskServer,
    raw: &str,
    endpoint: &str,
    remove: bool,
) -> u64 {
    use graphit_auth::profile::{
        AiService, BrokerService, ProviderConfig, ProviderKind, S3Location, S3Source,
    };
    // Fixture setup writes auth.json directly; the runtime key still has to be genuine.
    let issuer = server.0.auth.issuer();
    issuer.authenticate_runtime(raw).unwrap();
    let publication = issuer
        .store()
        .mutate(|document| {
            if remove {
                // Removing an absent Broker changes nothing (the slot may hold the local one).
                if document.provider("broker").is_none() {
                    return Ok(());
                }
                document.remove_provider("broker", 1)
            } else {
                document.add_provider(
                    "broker".into(),
                    ProviderConfig {
                        // The installation's one Broker also serves web MCP clients.
                        kind: ProviderKind::Broker(BrokerService {
                            endpoint: endpoint.into(),
                            mcp_resource: Some(BROKER_MCP_RESOURCE.into()),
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
            }
        })
        .unwrap();
    if remove {
        return 0;
    }
    assert_eq!(
        publication,
        graphit_auth::store::AuthPublicationEffect::Applied
    );
    issuer
        .store()
        .load()
        .unwrap()
        .document()
        .provider("broker")
        .unwrap()
        .revision()
}
/// Seed records through the native wire with one lean `save` or `note`.
pub(crate) async fn seed_browser(
    server: &TaskServer,
    raw: &str,
    operation: &str,
    input: Value,
) -> Value {
    server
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
        .unwrap_or_else(|e| panic!("native seed: {}", e.code))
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
/// The server as it is with no project registered.
#[cfg(target_os = "linux")]
pub(crate) fn retire_projects(server: &TaskServer) {
    server
        .0
        .live_projects
        .replace(Arc::new(Vec::new()), 0)
        .unwrap();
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
    assert!(value["message"].is_string());
    assert!(value.get("committed").is_none());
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

#[test]
fn refused_mesh_requests_are_not_server_errors() {
    for (code, status) in [
        ("project_access_denied", StatusCode::FORBIDDEN),
        ("mesh_system_not_found", StatusCode::NOT_FOUND),
        ("mesh_revision_not_found", StatusCode::NOT_FOUND),
        ("invalid_time", StatusCode::BAD_REQUEST),
        ("target_unknown", StatusCode::BAD_REQUEST),
        ("target_conflicts", StatusCode::CONFLICT),
        ("mesh_unavailable", StatusCode::SERVICE_UNAVAILABLE),
    ] {
        assert_eq!(Failure::new(code).status(), status, "{code}");
    }
}
