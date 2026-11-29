#![cfg(target_os = "linux")]

#[expect(
    dead_code,
    reason = "Mature PostgreSQL support also serves other native Broker control journeys"
)]
mod pg {
    include!(concat!(
        env!("GRAPHIT_BROKER_CONTROL_SOURCE"),
        "/tests/support/mod.rs"
    ));
}

use aws_lc_rs::{
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use broker_control::{
    BrokerAccessVerifier, ConnectionLimits, InstanceInventory, InstanceProjectVersions,
    PostgresConfig, PostgresControlStore, PostgresCredentials, PostgresEndpoint,
};
use broker_presence::{
    BrokerOwnReadHttpConfig, BrokerPublishHttpConfig, LocalRealtimeHttpConfig, RealtimeHttpConfig,
    RealtimeServerRuntime, broker_instance_inventory_router, broker_realtime_router,
    local_realtime_router,
};
use broker_security::TokenKind;
use graphit_auth::{
    AuthPolicy, ExternalEffect, Permission, Principal, ProjectSelection, Service, ServicePurpose,
    profile::{
        AiService, BrokerService, LocalCredentials, OidcTokens, ProfileCredentials, ProfileData,
        ProfileLimits, ProviderConfig, ProviderKind, S3Location, S3Source, Secret,
    },
    store::AuthPublicationEffect,
};
use graphit_core::{
    artifact_store::{PublicationScope, StoreOwner},
    brand::Brand,
    file_lock::Cancellation,
    module_settings::Module,
    project_identity::{ProjectIdentityStore, ProjectMetadata},
    project_inventory::GlobalProjectInventory,
    project_paths::{InstallationPaths, ProjectPaths},
    version_context::VersionContext,
};
use graphit_daemon::{
    auth_startup::{DaemonAuth, StartupPolicy},
    now_publisher::{
        NowPublisherError, NowPublisherInput, NowPublisherLimits, start_now_publisher,
    },
    now_subscription::{NowRemoteCode, NowSubscriptionConfig, start_now_subscription},
    project_bootstrap::{ProjectBootstrapInput, bootstrap_project},
    project_now::ProjectNowLimits,
};
use graphit_data::{
    knowledge_document_projection as h,
    knowledge_index::{
        KnowledgeHeadReadLimits, KnowledgeIndexContentLimits, KnowledgeIndexWriteLimits,
        publish_native_authored,
    },
};
use graphit_http::{
    client::{BoundedClient, ClientPolicy, Limits, NetworkRequest, NetworkRequestContext},
    websocket::{WebSocketClient, WebSocketLimits},
};
use graphit_hub::{native::ContentLimits, policy::RequestContext};
use graphit_records::{
    gates::TaskStatus,
    memory_attributes::{MemoryAttributes, MemoryClass},
    memory_store::{
        CreateMemory, MemoryHeadReadLimits, MemoryStoreReadLimits, MemoryStoreWriteLimits,
        NativeMemoryStore,
    },
    reference_projection::AuthoredReferencesField,
    task_store::{
        NativeTaskStore, NewSession, NewTask, SessionPatch, TaskPatch, TaskStoreReadLimits,
        TaskStoreWriteLimits,
    },
};
use http::{HeaderMap, HeaderValue, Method, header};
use pg::n;
use secrecy::SecretString;
use serde_json::json;
use sqlx_core::{connection::Connection, executor::Executor};
use sqlx_postgres::PgConnection;
use std::{
    num::{NonZeroU16, NonZeroU32},
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::net::TcpListener;
use zeroize::Zeroizing;

const LOCAL_RAW: &str = "gb_at_runtime-now-fixture";

fn seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}
fn request(signal: &Cancellation, duration: Duration) -> RequestContext<'_> {
    RequestContext::new(
        ContentLimits {
            max_input_bytes: 65536,
            max_output_bytes: 65536,
            max_depth: 32,
            max_nodes: 4096,
            max_scalar_bytes: 4096,
            max_collection_entries: 64,
        },
        signal,
        Instant::now() + duration,
    )
    .unwrap()
}
fn network() -> Limits {
    Limits {
        request_body_bytes: 65536,
        response_body_bytes: 65536,
        url_bytes: 2048,
        header_bytes: 16384,
        header_count: 32,
        max_in_flight: 4,
        max_idle_per_host: 2,
        idle_timeout: Duration::from_secs(5),
        max_certificates: 2,
        max_certificate_bytes: 8192,
    }
}
fn websocket(origin: &str) -> WebSocketClient {
    WebSocketClient::new(
        ClientPolicy {
            origin,
            allow_loopback_http: true,
            proxy: None,
            additional_roots: &[],
        },
        network(),
        WebSocketLimits {
            frame_bytes: n(65536),
            message_bytes: n(65536),
            send_bytes: n(65536),
        },
    )
    .unwrap()
}
enum Credential {
    Native(String),
    Local,
}
struct AuthFixture {
    auth: DaemonAuth,
    paths: InstallationPaths,
    project_paths: ProjectPaths,
    project: PublicationScope,
    version: VersionContext,
    _directory: tempfile::TempDir,
}
impl AuthFixture {
    fn new(
        endpoint: &str,
        credential: Credential,
        project_root: Option<&std::path::Path>,
        permissions: &[Permission],
        original: &RequestContext<'_>,
    ) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let paths = InstallationPaths::resolve(
            Brand::default(),
            directory.path(),
            None,
            Some(&directory.path().join("installation")),
        )
        .unwrap();
        let root = project_root.map_or_else(|| directory.path().join("project"), ToOwned::to_owned);
        std::fs::create_dir_all(&root).unwrap();
        let project_paths = ProjectPaths::at(&root, &paths).unwrap();
        let identity = ProjectIdentityStore::at(&project_paths)
            .writer(Duration::from_secs(5), original.cancellation())
            .unwrap()
            .ensure(&ProjectMetadata::new("actual-now-publisher").unwrap())
            .unwrap();
        let native = matches!(&credential, Credential::Native(_));
        let policy = StartupPolicy {
            profiles: ProfileLimits::default(),
            authority: AuthPolicy {
                runtime: permissions.to_vec(),
                ..AuthPolicy::default()
            },
        };
        let auth = DaemonAuth::start(&paths, policy, original).unwrap();
        let inventory = GlobalProjectInventory::at(&paths, 65536).unwrap();
        let mut selected = None;
        for name in ["branch/ação", "main"] {
            let bootstrapped = bootstrap_project(
                ProjectBootstrapInput {
                    project: &project_paths,
                    explicit_version: name,
                    pin: None,
                    detached_base: "",
                },
                &inventory,
                original.snapshot(),
            )
            .unwrap();
            selected = Some(bootstrapped);
        }
        let version = selected.unwrap();
        let project = PublicationScope::project(&project_paths, identity.id()).unwrap();
        let result = auth
            .issuer()
            .store()
            .mutate(|doc| {
                let service = BrokerService {
                    endpoint: endpoint.into(),
                    mcp_resource: None,
                    allow_anonymous: false,
                };
                doc.add_provider(
                    "now".into(),
                    ProviderConfig {
                        kind: if native {
                            ProviderKind::Broker(service)
                        } else {
                            ProviderKind::Local {
                                allow_aws_credential_chain: false,
                                broker: Some(service),
                            }
                        },
                        embedding: AiService::Broker,
                        rerank: AiService::Broker,
                        s3: S3Location {
                            bucket: None,
                            region: None,
                            endpoint: None,
                            prefix: None,
                            source: if native {
                                S3Source::BrokerScope
                            } else {
                                S3Source::LocalCredentials
                            },
                        },
                    },
                    1,
                )?;
                let credentials = match &credential {
                    Credential::Native(raw) => ProfileCredentials::Broker {
                        issuer: endpoint.into(),
                        subject: "fixture-sub".into(),
                        s3_disabled: true,
                        tokens: OidcTokens {
                            access_token: Secret::new(SecretString::from(raw.clone())),
                            refresh_token: None,
                            id_token: Secret::new(SecretString::from("historical-fixture")),
                            expires_at: i64::try_from(
                                Duration::from_secs(seconds() + 3600).as_micros(),
                            )
                            .unwrap(),
                        },
                    },
                    Credential::Local => ProfileCredentials::Local(LocalCredentials {
                        anonymous: false,
                        mcp_key: Some(Secret::new(SecretString::from("runtime-fixture"))),
                        broker_key: Some(Secret::new(SecretString::from(LOCAL_RAW))),
                        embedding_api_key: None,
                        rerank_api_key: None,
                        s3: None,
                    }),
                };
                doc.replace_profile_data(
                    ProfileData {
                        name: "now".into(),
                        provider: "now".into(),
                        username: "fixture".into(),
                        organization: None,
                        teams: vec![],
                        credentials,
                    },
                    1,
                )?;
                doc.activate("now")
            })
            .unwrap();
        assert_eq!(result, AuthPublicationEffect::Applied);
        Self {
            auth,
            paths,
            project_paths,
            project,
            version,
            _directory: directory,
        }
    }
}

struct Server {
    origin: String,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<()>>,
}
impl Server {
    fn start(listener: TcpListener, app: axum::Router) -> Self {
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let (stop, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = rx.await;
                })
                .await
                .unwrap();
        });
        Self {
            origin,
            stop: Some(stop),
            task: Some(task),
        }
    }
    async fn shutdown(mut self) {
        let _ = self.stop.take().unwrap().send(());
        tokio::time::timeout(Duration::from_secs(3), self.task.as_mut().unwrap())
            .await
            .unwrap()
            .unwrap();
        self.task.take();
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

fn pg_config(f: &pg::Fixture) -> PostgresConfig {
    PostgresConfig::new(
        PostgresEndpoint {
            host: "127.0.0.1".into(),
            port: NonZeroU16::new(f.port).unwrap(),
            database: "postgres".into(),
        },
        PostgresCredentials::new(
            "runtime_now_owner".into(),
            Zeroizing::new("ephemeral-owner".into()),
        ),
        f.ca.clone(),
        ConnectionLimits {
            text_bytes: n(256),
            ca_bytes: n(8192),
        },
        pg::pool(2),
        pg::limits(),
    )
    .unwrap()
}
fn realtime() -> RealtimeHttpConfig {
    RealtimeHttpConfig {
        required_scopes: vec!["presence-sdk".into()],
        grants_json_bytes: n(65536),
        inventory_json_bytes: n(65536),
        command_bytes: n(65536),
        outbound_bytes: n(65536),
        operation_timeout: Duration::from_secs(2),
    }
}
async fn acl(
    connection: &mut PgConnection,
    caps: &[&str],
    projects: &[graphit_core::project_identity::ProjectId],
) {
    connection.execute("BEGIN; DELETE FROM public.resource_grants; UPDATE public.resource_acl_state SET revision=revision+1,updated_at=0 WHERE id=1").await.unwrap();
    sqlx_core::query::query("INSERT INTO public.resource_grants(id,name,access_kind,principal,s3_route,created_at,updated_at) VALUES('runtime-now','fixture','authenticated','','',0,0)").execute(&mut *connection).await.unwrap();
    for cap in caps {
        sqlx_core::query::query(
            "INSERT INTO public.grant_capabilities(grant_id,value) VALUES('runtime-now',$1)",
        )
        .bind(*cap)
        .execute(&mut *connection)
        .await
        .unwrap();
    }
    for project in projects {
        sqlx_core::query::query(
            "INSERT INTO public.grant_projects(grant_id,value) VALUES('runtime-now',$1)",
        )
        .bind(project.to_string())
        .execute(&mut *connection)
        .await
        .unwrap();
    }
    connection.execute("COMMIT").await.unwrap();
}

fn heads() -> ProjectNowLimits {
    ProjectNowLimits {
        task: TaskStoreReadLimits {
            batch_rows: NonZeroU32::new(1).unwrap(),
        },
        memory: MemoryHeadReadLimits {
            batch_rows: NonZeroU32::new(1).unwrap(),
        },
        knowledge: KnowledgeHeadReadLimits {
            max_slug_bytes: n(256),
            batch_rows: NonZeroU32::new(1).unwrap(),
        },
    }
}
fn wire() -> NowPublisherLimits {
    NowPublisherLimits {
        command_bytes: n(65536),
        control_bytes: n(65536),
    }
}
fn ordinary() -> Vec<Permission> {
    vec![
        Permission::External(ExternalEffect::RemoteRequest),
        Permission::Read(Module::Task),
        Permission::Read(Module::Memory),
        Permission::Read(Module::Knowledge),
        Permission::WriteTask,
        Permission::WriteOwnTask,
        Permission::CoordinateTask,
        Permission::WriteMemory,
        Permission::MutateModule(Module::Knowledge),
    ]
}
impl AuthFixture {
    fn project_id(&self) -> graphit_core::project_identity::ProjectId {
        let StoreOwner::Project { project_id } = self.project.owner() else {
            panic!()
        };
        *project_id
    }
    fn instance_id(&self) -> &str {
        let StoreOwner::Installation { installation_id } = self.auth.installation().owner() else {
            panic!()
        };
        installation_id.as_str()
    }
    /// The installation owner acting in this fixture's project at `version`.
    fn principal(&self, version: &VersionContext) -> Principal {
        self.auth
            .issuer()
            .installation_principal()
            .with_project(ProjectSelection {
                scope: &self.project,
                version,
            })
            .unwrap()
    }
    fn service(&self, purpose: ServicePurpose) -> Service {
        let issuer = self.auth.issuer();
        issuer
            .service(&issuer.installation_principal(), purpose)
            .unwrap()
    }
}

fn task_write() -> TaskStoreWriteLimits {
    TaskStoreWriteLimits {
        read: heads().task,
        references: graphit_records::task_store::TaskReferencesInputLimits {
            max_entries: n(65536),
            max_text_bytes: n(1048576),
        },
    }
}
fn memory_write() -> MemoryStoreWriteLimits {
    MemoryStoreWriteLimits {
        read: MemoryStoreReadLimits {
            max_query_bytes: n(4 * 1024 * 1024),
            batch_rows: NonZeroU32::new(1).unwrap(),
        },
        max_input_bytes: n(1048576),
        max_row_bytes: n(2 * 1048576),
    }
}
fn knowledge_write() -> KnowledgeIndexWriteLimits {
    KnowledgeIndexWriteLimits {
        content: KnowledgeIndexContentLimits {
            max_identifier_bytes: n(256),
        },
    }
}
async fn seed(principal: &Principal, original: &RequestContext<'_>, name: &str) {
    let task = principal.clone();
    let session = NativeTaskStore::create_session(
        original.snapshot(),
        &task,
        NewSession {
            title: name.into(),
            description: "PRIVATE_SESSION_BODY".into(),
            strategy: "actual native".into(),
        },
        AuthoredReferencesField::Omitted,
        task_write(),
    )
    .await
    .unwrap();
    let saved = NativeTaskStore::create_task(
        original.snapshot(),
        &task,
        NewTask {
            commit: None,
            session_id: session.id,
            parent_id: None,
            depends_on: vec![],
            title: name.into(),
            description: "PRIVATE_TASK_BODY".into(),
            task_type: "task".into(),
            priority: 2,
            schedule: None,
            acceptance: vec!["Publish actual fixture head".into()],
        },
        AuthoredReferencesField::Omitted,
        task_write(),
    )
    .await
    .unwrap();
    // In progress with an owner: active heads in Now.
    NativeTaskStore::update_task(
        original.snapshot(),
        &task,
        saved.specification.id,
        TaskPatch {
            status: Some(TaskStatus::InProgress),
            ..TaskPatch::default()
        },
        AuthoredReferencesField::Omitted,
        task_write(),
    )
    .await
    .unwrap();
    NativeTaskStore::update_session(
        original.snapshot(),
        &task,
        session.id,
        SessionPatch {
            status: Some(TaskStatus::InProgress),
            ..SessionPatch::default()
        },
        AuthoredReferencesField::Omitted,
        task_write(),
    )
    .await
    .unwrap();
    add_memory(principal, original, name).await;
    let knowledge = principal.clone();
    let page = h::AuthoredPageFields {
        slug: Some(name),
        title: Some(name),
        body: Some("PRIVATE_KNOWLEDGE_BODY"),
        kind: Some("page"),
        summary: Some("Knowledge fixture summary"),
        description: None,
        summary_truncated: false,
        source_path: "private/wiki.md",
        physical_digest: None,
        compilation_digest: h::CompilationDigest32::from_bytes([1; 32]),
        recipe: h::RecipeFields {
            id: h::AUTHORED_RECIPE_ID,
            parameters: Some(h::AuthoredParameters {
                fallback_title: "fallback",
                kind_on_absent: "page",
                max_summary_bytes: n(256),
            }),
        },
        updated_at: Some(UNIX_EPOCH + Duration::from_nanos(9_007_199_254_740_993)),
        stale_since: None,
        stale_after: None,
        resolved_wiki_targets: &[],
    };
    let pages = [page];
    let prepared = h::prepare(
        original.snapshot(),
        &pages,
        &[],
        h::KnowledgeDocumentProjectionLimits {
            max_documents: n(128),
            max_observations: n(128),
            max_rows: n(1024),
            max_field_bytes: n(65536),
            max_text_bytes: n(4 * 1024 * 1024),
        },
    )
    .unwrap();
    publish_native_authored(
        original.snapshot(),
        &knowledge,
        &prepared,
        knowledge_write(),
    )
    .await
    .unwrap();
}
async fn add_memory(principal: &Principal, original: &RequestContext<'_>, name: &str) {
    let memory = principal.clone();
    NativeMemoryStore::create(
        original.snapshot(),
        &memory,
        CreateMemory {
            title: name.into(),
            body: "PRIVATE_MEMORY_BODY".into(),
            attributes: MemoryAttributes {
                classification: MemoryClass::Decision,
                mandatory: false,
                important: true,
            },
            tags: vec![],
            references: None,
        },
        memory_write(),
    )
    .await
    .unwrap();
}
async fn register_native(
    http: &BoundedClient,
    origin: &str,
    raw: &str,
    auth: &AuthFixture,
    original: &RequestContext<'_>,
    versions: &[&str],
) {
    let mut authorization = HeaderValue::from_str(&format!("Bearer {raw}")).unwrap();
    authorization.set_sensitive(true);
    let mut headers = HeaderMap::new();
    headers.insert(header::AUTHORIZATION, authorization);
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    let body =
        json!({"projects":[{"project_id":auth.project_id(),"versions":versions}]}).to_string();
    let response = http
        .execute(
            NetworkRequest {
                method: Method::PUT,
                url: &format!("{origin}/v1/instances/{}/inventory", auth.instance_id()),
                headers: &headers,
                body: body.as_bytes(),
            },
            NetworkRequestContext::with_deadline(original.deadline(), original.cancellation()),
        )
        .await
        .unwrap();
    assert!(response.status().is_success());
}

async fn seed_empty(principal: &Principal, original: &RequestContext<'_>) {
    let task = principal.clone();
    NativeTaskStore::create_session(
        original.snapshot(),
        &task,
        NewSession {
            title: "empty".into(),
            description: "actual empty native".into(),
            strategy: "EOF".into(),
        },
        AuthoredReferencesField::Omitted,
        task_write(),
    )
    .await
    .unwrap();
    let memory = principal.clone();
    let saved = NativeMemoryStore::create(
        original.snapshot(),
        &memory,
        CreateMemory {
            title: "empty".into(),
            body: "PRIVATE_EMPTY_BODY".into(),
            attributes: MemoryAttributes {
                classification: MemoryClass::Decision,
                mandatory: false,
                important: false,
            },
            tags: vec![],
            references: None,
        },
        memory_write(),
    )
    .await
    .unwrap();
    NativeMemoryStore::delete(original.snapshot(), &memory, saved.id, memory_write())
        .await
        .unwrap();
    let knowledge = principal.clone();
    let prepared = h::prepare(
        original.snapshot(),
        &[],
        &[],
        h::KnowledgeDocumentProjectionLimits {
            max_documents: n(128),
            max_observations: n(128),
            max_rows: n(1024),
            max_field_bytes: n(65536),
            max_text_bytes: n(4 * 1024 * 1024),
        },
    )
    .unwrap();
    publish_native_authored(
        original.snapshot(),
        &knowledge,
        &prepared,
        knowledge_write(),
    )
    .await
    .unwrap();
}

async fn channels_and_lifecycle(
    auth: &AuthFixture,
    local_auth: &AuthFixture,
    original: &RequestContext<'_>,
    endpoints: (&str, &str, &str),
    connection: &mut sqlx_postgres::PgConnection,
    project_ids: &[graphit_core::project_identity::ProjectId],
    capabilities: &[&str],
) {
    let (origin, local_origin, raw) = endpoints;
    let transport = websocket(origin);
    let http = BoundedClient::new(
        ClientPolicy {
            origin,
            allow_loopback_http: true,
            proxy: None,
            additional_roots: &[],
        },
        network(),
    )
    .unwrap();
    let local_transport = websocket(local_origin);
    let native_scope = auth.principal(&auth.version);
    let branch = VersionContext::select(
        &local_auth.project_paths,
        graphit_core::version_context::Checkout::NonGit,
        "branch/ação",
        None,
        "",
    )
    .unwrap();
    let local_scope = local_auth.principal(&branch);
    seed(&native_scope, original, "first").await;
    let lease = auth.service(ServicePurpose::PresencePublish);
    let local_lease = local_auth.service(ServicePurpose::PresencePublish);
    let input = NowPublisherInput {
        principal: &native_scope,
        heads: heads(),
    };
    let local_input = NowPublisherInput {
        principal: &local_scope,
        heads: heads(),
    };
    let mut small = wire();
    small.command_bytes = n(32);
    assert!(matches!(
        start_now_publisher(&transport, &lease, original, input, small).await,
        Err(NowPublisherError::Limit)
    ));
    let mut p1 = start_now_publisher(&transport, &lease, original, input, wire())
        .await
        .unwrap();
    let mut p2 = start_now_publisher(
        &local_transport,
        &local_lease,
        original,
        local_input,
        wire(),
    )
    .await
    .unwrap();
    let read_lease = auth.service(ServicePurpose::PresenceRead);
    let observer = NowSubscriptionConfig {
        project_id: auth.project_id(),
        instance_id: None,
        version: None,
        command_bytes: n(65536),
        snapshot_bytes: n(65536),
    };
    let mut subscriber = start_now_subscription(&transport, &read_lease, original, observer)
        .await
        .unwrap();
    let snapshot = subscriber.next().await.unwrap();
    assert_eq!(snapshot.instances().len(), 2);
    let mut expected = vec![
        (auth.instance_id(), "main"),
        (local_auth.instance_id(), "branch/ação"),
    ];
    expected.sort();
    assert_eq!(
        snapshot
            .instances()
            .iter()
            .map(|i| (i.instance_id(), i.version()))
            .collect::<Vec<_>>(),
        expected
    );
    let full = snapshot
        .instances()
        .iter()
        .find(|i| i.instance_id() == auth.instance_id())
        .unwrap()
        .now();
    let data = serde_json::to_value(full).unwrap();
    assert_eq!(data["sections"]["tasks"]["total"], 1);
    assert_eq!(data["sections"]["sessions"]["total"], 1);
    assert_eq!(data["sections"]["memories"]["total"], 1);
    assert_eq!(
        data["sections"]["knowledge"]["items"][0]["updated_at"],
        "9007199254740993"
    );
    let empty = snapshot
        .instances()
        .iter()
        .find(|i| i.instance_id() == local_auth.instance_id())
        .unwrap()
        .now();
    let absent = serde_json::to_value(empty).unwrap();
    // A missing named ref reads the default corpus through the real SDK inheritance.
    for section in ["tasks", "sessions", "memories", "knowledge"] {
        assert_eq!(absent["sections"][section]["availability"], "available");
        assert_eq!(
            absent["sections"][section]["total"],
            data["sections"][section]["total"]
        );
    }
    assert!(!serde_json::to_string(&data).unwrap().contains("PRIVATE_"));
    assert!(full.generated_at().parse::<u128>().unwrap() > 9_007_199_254_740_991);
    add_memory(&native_scope, original, "second").await;
    // A heartbeat may repeat the prior genuine observation while a real SDK
    // read is pending. Keep driving both owners until the new head is observed.
    loop {
        let (one, two, replacement) = tokio::join!(p1.next(), p2.next(), subscriber.next());
        one.unwrap();
        two.unwrap();
        let replacement = replacement.unwrap();
        let first = replacement
            .instances()
            .iter()
            .find(|i| i.instance_id() == auth.instance_id())
            .unwrap();
        if serde_json::to_value(first.now()).unwrap()["sections"]["memories"]["total"] == 2 {
            break;
        }
    }
    assert!(matches!(
        start_now_publisher(&transport, &read_lease, original, input, wire()).await,
        Err(NowPublisherError::WrongPurpose)
    ));
    assert!(
        tokio::time::timeout(Duration::from_millis(20), p2.next())
            .await
            .is_err()
    );
    assert!(matches!(
        p2.next().await,
        Err(NowPublisherError::Closed(1000))
    ));
    p2.shutdown().await.unwrap();
    loop {
        // p1 remains a live owner while observing p2's departure. Every next
        // future finishes; abandoning one would itself terminate that channel.
        let (publication, snapshot) = tokio::join!(p1.next(), subscriber.next());
        publication.unwrap();
        if snapshot.unwrap().instances().len() == 1 {
            break;
        }
    }
    register_native(&http, origin, raw, auth, original, &["branch/ação"]).await;
    let terminal = loop {
        if let Err(error) = p1.next().await {
            break error;
        }
    };
    assert!(
        matches!(
            terminal,
            NowPublisherError::Remote(NowRemoteCode::NotRegistered)
                | NowPublisherError::Closed(1008)
        ),
        "{terminal:?}"
    );
    assert!(matches!(
        p1.next().await,
        Err(NowPublisherError::Closed(1000))
    ));
    p1.shutdown().await.unwrap();
    subscriber.shutdown().await.unwrap();
    register_native(&http, origin, raw, auth, original, &["main", "branch/ação"]).await;
    let mut restored = start_now_publisher(&transport, &lease, original, input, wire())
        .await
        .unwrap();
    let mut replacement = start_now_publisher(&transport, &lease, original, input, wire())
        .await
        .unwrap();
    let superseded = loop {
        if let Err(error) = restored.next().await {
            break error;
        }
    };
    assert!(
        matches!(
            superseded,
            NowPublisherError::Remote(NowRemoteCode::Superseded) | NowPublisherError::Closed(1008)
        ),
        "{superseded:?}"
    );
    restored.shutdown().await.unwrap();
    acl(
        connection,
        &[
            "presence:read",
            "task:read",
            "memory:read",
            "knowledge:read",
        ],
        project_ids,
    )
    .await;
    let denied = loop {
        if let Err(error) = replacement.next().await {
            break error;
        }
    };
    assert!(
        matches!(
            denied,
            NowPublisherError::Remote(NowRemoteCode::Forbidden) | NowPublisherError::Closed(1008)
        ),
        "{denied:?}"
    );
    replacement.shutdown().await.unwrap();
    acl(connection, capabilities, project_ids).await;
}

async fn corpus_section_matrix(
    origin: &str,
    raw: &str,
    original: &RequestContext<'_>,
    connection: &mut sqlx_postgres::PgConnection,
    project_ids: &mut Vec<graphit_core::project_identity::ProjectId>,
    capabilities: &[&str],
) {
    let transport = websocket(origin);
    let http = BoundedClient::new(
        ClientPolicy {
            origin,
            allow_loopback_http: true,
            proxy: None,
            additional_roots: &[],
        },
        network(),
    )
    .unwrap();
    // Corpora denials differ from PresencePublish denial; empty EOF and inherited data differ from physical absence.
    for mode in 0..5 {
        let permissions = match mode {
            1 => vec![
                Permission::External(ExternalEffect::RemoteRequest),
                Permission::Read(Module::Task),
            ],
            2 => vec![Permission::External(ExternalEffect::RemoteRequest)],
            _ => ordinary(),
        };
        let matrix_auth = AuthFixture::new(
            origin,
            Credential::Native(raw.to_string()),
            None,
            &permissions,
            original,
        );
        project_ids.push(matrix_auth.project_id());
        acl(connection, capabilities, project_ids).await;
        register_native(&http, origin, raw, &matrix_auth, original, &["main"]).await;
        let matrix_scope = matrix_auth.principal(&matrix_auth.version);
        if mode == 0 {
            seed_empty(&matrix_scope, original).await;
        }
        if mode == 3 {
            std::fs::create_dir_all(matrix_auth.project.runtime_root()).unwrap();
            drop(
                graphit_fs::create_private_directory(
                    &matrix_auth
                        .project_paths
                        .project_runtime(matrix_auth.project_id(), &["memory"])
                        .unwrap(),
                )
                .unwrap(),
            );
        }
        let matrix_lease = matrix_auth.service(ServicePurpose::PresencePublish);
        let matrix_input = NowPublisherInput {
            principal: &matrix_scope,
            heads: heads(),
        };
        let matrix_publisher =
            start_now_publisher(&transport, &matrix_lease, original, matrix_input, wire())
                .await
                .unwrap();
        let matrix_read_lease = matrix_auth.service(ServicePurpose::PresenceRead);
        let matrix_observer = NowSubscriptionConfig {
            project_id: matrix_auth.project_id(),
            instance_id: None,
            version: None,
            command_bytes: n(65536),
            snapshot_bytes: n(65536),
        };
        let mut matrix_subscriber =
            start_now_subscription(&transport, &matrix_read_lease, original, matrix_observer)
                .await
                .unwrap();
        let observed = matrix_subscriber.next().await.unwrap();
        assert_eq!(observed.instances().len(), 1);
        let data = serde_json::to_value(observed.instances()[0].now()).unwrap();
        for section in ["tasks", "sessions", "memories", "knowledge"] {
            let failed = mode == 2
                || (mode == 1 && matches!(section, "memories" | "knowledge"))
                || (mode == 3 && section == "memories");
            if failed {
                assert_eq!(data["sections"][section]["availability"], "failed");
                assert!(
                    data["sections"][section]["items"]
                        .as_array()
                        .unwrap()
                        .is_empty()
                );
                assert!(data["sections"][section]["total"].is_null());
                assert!(data["sections"][section]["has_more"].is_null());
                assert_eq!(
                    data["sections"][section]["error"],
                    if mode == 3 {
                        "invalid_data"
                    } else {
                        "forbidden"
                    }
                );
            } else {
                assert_eq!(
                    data["sections"][section]["availability"],
                    if mode == 0 { "available" } else { "no_corpus" }
                );
                assert_eq!(data["sections"][section]["total"], 0);
                assert_eq!(data["sections"][section]["has_more"], false);
                assert!(data["sections"][section]["error"].is_null());
            }
        }
        matrix_publisher.shutdown().await.unwrap();
        loop {
            if matrix_subscriber
                .next()
                .await
                .unwrap()
                .instances()
                .is_empty()
            {
                break;
            }
        }
        matrix_subscriber.shutdown().await.unwrap();
        assert!(matrix_auth.auth.remove_runtime(original.snapshot()).is_ok());
    }
}

async fn registered_owner_conflict(
    origin: &str,
    raw: &str,
    key: &Ed25519KeyPair,
    original: &RequestContext<'_>,
    connection: &mut sqlx_postgres::PgConnection,
    project_ids: &mut Vec<graphit_core::project_identity::ProjectId>,
    capabilities: &[&str],
) {
    let transport = websocket(origin);
    let http = BoundedClient::new(
        ClientPolicy {
            origin,
            allow_loopback_http: true,
            proxy: None,
            additional_roots: &[],
        },
        network(),
    )
    .unwrap();
    // A different actual verified subject owns this inventory; our caller cannot replace it.
    let conflict_auth = AuthFixture::new(
        origin,
        Credential::Native(raw.to_string()),
        None,
        &ordinary(),
        original,
    );
    project_ids.push(conflict_auth.project_id());
    acl(connection, capabilities, project_ids).await;
    let owner_claims = json!({"iss":origin,"sub":"another-verified-owner","aud":["broker-api"],"client_id":"graphit-cli",
        "jti":"owner-conflict-test","token_use":"access","scope":"presence-sdk","iat":seconds()-1,"exp":seconds()+3600});
    let owner_message = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(json!({"alg":"EdDSA","kid":"actual","typ":"JWT"}).to_string()),
        URL_SAFE_NO_PAD.encode(owner_claims.to_string())
    );
    let owner_raw = Zeroizing::new(format!(
        "{owner_message}.{}",
        URL_SAFE_NO_PAD.encode(key.sign(owner_message.as_bytes()).as_ref())
    ));
    register_native(
        &http,
        origin,
        &owner_raw,
        &conflict_auth,
        original,
        &["main"],
    )
    .await;
    let conflict_lease = conflict_auth.service(ServicePurpose::PresencePublish);
    let conflict_input = NowPublisherInput {
        principal: &conflict_auth.principal(&conflict_auth.version),
        heads: heads(),
    };
    assert!(matches!(
        start_now_publisher(
            &transport,
            &conflict_lease,
            original,
            conflict_input,
            wire()
        )
        .await,
        Err(NowPublisherError::Remote(NowRemoteCode::OwnerConflict))
    ));
    assert!(
        conflict_auth
            .auth
            .remove_runtime(original.snapshot())
            .is_ok()
    );
}

async fn ordinary_and_service_lifetimes(auth: &AuthFixture, origin: &str) {
    let transport = websocket(origin);
    let native_scope = auth.principal(&auth.version);
    // A finite ordinary operation still expires without replacing its Original.
    let finite_signal = Cancellation::default();
    let finite = request(&finite_signal, Duration::from_secs(2));
    let finite_lease = auth.service(ServicePurpose::PresencePublish);
    let finite_input = NowPublisherInput {
        principal: &native_scope,
        heads: heads(),
    };
    let mut finite_publisher =
        start_now_publisher(&transport, &finite_lease, &finite, finite_input, wire())
            .await
            .unwrap();
    assert!(matches!(
        finite_publisher.next().await,
        Err(NowPublisherError::Request(_))
    ));
    assert!(matches!(
        finite_publisher.next().await,
        Err(NowPublisherError::Closed(1000))
    ));
    finite_publisher.shutdown().await.unwrap();

    // Service None is a real cancelable Original, not a deadline sentinel.
    let service_signal = Cancellation::default();
    let service = RequestContext::service(
        ContentLimits {
            max_input_bytes: 65536,
            max_output_bytes: 65536,
            max_depth: 32,
            max_nodes: 4096,
            max_scalar_bytes: 4096,
            max_collection_entries: 64,
        },
        &service_signal,
    )
    .unwrap();
    assert!(service.deadline().is_none());
    let service_lease = auth.service(ServicePurpose::PresencePublish);
    let service_input = NowPublisherInput {
        principal: &native_scope,
        heads: heads(),
    };
    let mut service_publisher =
        start_now_publisher(&transport, &service_lease, &service, service_input, wire())
            .await
            .unwrap();
    service_publisher.next().await.unwrap();
    service_signal.cancel();
    assert!(matches!(
        service_publisher.next().await,
        Err(NowPublisherError::Request(_))
    ));
    assert!(matches!(
        service_publisher.next().await,
        Err(NowPublisherError::Closed(1000))
    ));
    service_publisher.shutdown().await.unwrap();
}

async fn signed_expiry_without_original_deadline(
    origin: &str,
    key: &Ed25519KeyPair,
    original: &RequestContext<'_>,
    connection: &mut sqlx_postgres::PgConnection,
    project_ids: &mut Vec<graphit_core::project_identity::ProjectId>,
    capabilities: &[&str],
) {
    let transport = websocket(origin);
    let http = BoundedClient::new(
        ClientPolicy {
            origin,
            allow_loopback_http: true,
            proxy: None,
            additional_roots: &[],
        },
        network(),
    )
    .unwrap();
    // JWT expiry is independent of the absence of an Original clock deadline.
    let expiry_signal = Cancellation::default();
    let expiry = RequestContext::service(
        ContentLimits {
            max_input_bytes: 65536,
            max_output_bytes: 65536,
            max_depth: 32,
            max_nodes: 4096,
            max_scalar_bytes: 4096,
            max_collection_entries: 64,
        },
        &expiry_signal,
    )
    .unwrap();
    let short_claims = json!({"iss":origin,"sub":"fixture-sub","aud":["broker-api"],"client_id":"graphit-cli",
        "jti":"actual-short-native","token_use":"access","scope":"presence-sdk","iat":seconds()-1,"exp":seconds()+5});
    let short_message = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(json!({"alg":"EdDSA","kid":"actual","typ":"JWT"}).to_string()),
        URL_SAFE_NO_PAD.encode(short_claims.to_string())
    );
    let short_raw = Zeroizing::new(format!(
        "{short_message}.{}",
        URL_SAFE_NO_PAD.encode(key.sign(short_message.as_bytes()).as_ref())
    ));
    let short_auth = AuthFixture::new(
        origin,
        Credential::Native(short_raw.to_string()),
        None,
        &ordinary(),
        original,
    );
    project_ids.push(short_auth.project_id());
    acl(connection, capabilities, project_ids).await;
    register_native(&http, origin, &short_raw, &short_auth, &expiry, &["main"]).await;
    let short_lease = short_auth.service(ServicePurpose::PresencePublish);
    let short_input = NowPublisherInput {
        principal: &short_auth.principal(&short_auth.version),
        heads: heads(),
    };
    let mut short_publisher =
        start_now_publisher(&transport, &short_lease, &expiry, short_input, wire())
            .await
            .unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            match short_publisher.next().await {
                Ok(()) => continue,
                Err(
                    NowPublisherError::Admission(_)
                    | NowPublisherError::Remote(NowRemoteCode::Unauthenticated)
                    | NowPublisherError::Closed(1008),
                ) => break,
                Err(error) => panic!("actual signed expiry expected: {error:?}"),
            }
        }
    })
    .await
    .expect("fixture watchdog: signed JWT expiry did not terminate the publisher");
    assert!(expiry.deadline().is_none());
    assert!(matches!(
        short_publisher.next().await,
        Err(NowPublisherError::Closed(1000))
    ));
    short_publisher.shutdown().await.unwrap();
    assert!(short_auth.auth.remove_runtime(expiry.snapshot()).is_ok());
}

async fn original_cancellation(
    auth: &AuthFixture,
    origin: &str,
    original: &RequestContext<'_>,
    signal: &Cancellation,
) {
    let transport = websocket(origin);
    let native_scope = auth.principal(&auth.version);
    let lease = auth.service(ServicePurpose::PresencePublish);
    let input = NowPublisherInput {
        principal: &native_scope,
        heads: heads(),
    };
    let mut cancelled = start_now_publisher(&transport, &lease, original, input, wire())
        .await
        .unwrap();
    signal.cancel();
    assert!(matches!(
        cancelled.next().await,
        Err(NowPublisherError::Request(_))
    ));
    assert!(matches!(
        cancelled.next().await,
        Err(NowPublisherError::Closed(1000))
    ));
    cancelled.shutdown().await.unwrap();
}

#[tokio::test]
#[ignore = "real DaemonAuth/Core PROJECT/Lance compositor, Broker TCP WS and PostgreSQL TLS NOSUPERUSER"]
async fn now_publisher_broker_postgres() {
    let fixture = pg::Fixture::new(true).await;
    let mut connection = fixture.connection().await;
    connection.execute("CREATE ROLE runtime_now_owner LOGIN NOSUPERUSER PASSWORD 'ephemeral-owner'; DROP SCHEMA public CASCADE; CREATE SCHEMA public AUTHORIZATION runtime_now_owner; GRANT CONNECT,TEMP ON DATABASE postgres TO runtime_now_owner").await.unwrap();
    let store = Arc::new(
        PostgresControlStore::open(pg_config(&fixture), pg::digester(), pg::deadline())
            .await
            .unwrap(),
    );
    assert!(
        !sqlx_core::query_scalar::query_scalar::<_, bool>(
            "SELECT rolsuper FROM pg_roles WHERE rolname='runtime_now_owner'"
        )
        .fetch_one(&mut connection)
        .await
        .unwrap()
    );
    let capabilities = [
        "presence:read",
        "presence:publish",
        "task:read",
        "memory:read",
        "knowledge:read",
    ];

    let key = Arc::new(
        Ed25519KeyPair::from_pkcs8(
            Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
                .unwrap()
                .as_ref(),
        )
        .unwrap(),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let keys = json!({"keys":[{"kty":"OKP","crv":"Ed25519","x":URL_SAFE_NO_PAD.encode(key.public_key().as_ref()),"kid":"actual","alg":"EdDSA","use":"sig","key_ops":["verify"]}]});
    let jwks = serde_json::from_value(keys.clone()).unwrap();
    let verifier =
        Arc::new(BrokerAccessVerifier::new(&origin, "broker-api", None, &jwks, n(8192)).unwrap());
    let claims = json!({"iss":origin,"sub":"fixture-sub","aud":["broker-api"],"client_id":"graphit-cli","jti":"runtime-now","token_use":"access","scope":"presence-sdk","iat":seconds()-1,"exp":seconds()+3600});
    let message = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(json!({"alg":"EdDSA","kid":"actual","typ":"JWT"}).to_string()),
        URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    let raw = Zeroizing::new(format!(
        "{message}.{}",
        URL_SAFE_NO_PAD.encode(key.sign(message.as_bytes()).as_ref())
    ));
    let metadata = json!({"version":"1","issuer":origin,"authentication":{"type":"oidc","issuer":origin,"client_id":"graphit-cli","scopes":["openid","profile"],"redirect_uri_path":"/callback","audiences":["broker-api"],"access_token_audience":"broker-api","mcp_resources":[]}});
    let discovery = json!({"issuer":origin,"authorization_endpoint":format!("{origin}/authorize"),"token_endpoint":format!("{origin}/token"),"jwks_uri":format!("{origin}/keys"),"userinfo_endpoint":format!("{origin}/userinfo"),"grant_types_supported":["authorization_code","refresh_token"],"code_challenge_methods_supported":["S256"],"token_endpoint_auth_methods_supported":["none"],"id_token_signing_alg_values_supported":["EdDSA"]});
    let runtime = RealtimeServerRuntime::new(Duration::from_secs(4), n(8)).unwrap();
    let routes = broker_realtime_router(store.clone(), verifier.clone(), realtime(), &runtime)
        .unwrap()
        .merge(
            broker_instance_inventory_router(
                store.clone(),
                verifier,
                BrokerPublishHttpConfig {
                    required_scopes: vec!["presence-sdk".into()],
                    grants_json_bytes: n(65536),
                    body_bytes: n(65536),
                    request_timeout: Duration::from_secs(2),
                },
                BrokerOwnReadHttpConfig {
                    required_scopes: vec!["presence-sdk".into()],
                    grants_json_bytes: n(65536),
                    inventory_json_bytes: n(65536),
                    request_timeout: Duration::from_secs(2),
                },
            )
            .unwrap(),
        )
        .route(
            "/.well-known/graphit-broker",
            axum::routing::get(move || async move { axum::Json(metadata) }),
        )
        .route(
            "/.well-known/openid-configuration",
            axum::routing::get(move || async move { axum::Json(discovery) }),
        )
        .route(
            "/keys",
            axum::routing::get(move || async move { axum::Json(keys) }),
        );
    let native_server = Server::start(listener, routes);
    connection.execute("INSERT INTO public.local_users(username,subject,identity_kind,password_hash,name,email,organization,teams_json,enabled,password_change_required,revision,created_at,updated_at) VALUES('fixture','fixture-local','human','','Fixture','','','[]',1,0,1,0,0)").await.unwrap();
    let digest = pg::digester()
        .token(TokenKind::LocalAccess, LOCAL_RAW.as_bytes())
        .unwrap();
    sqlx_core::query::query("INSERT INTO public.local_tokens(token_hash,token_id,token_kind,subject,oidc_subject,principal_json,client_id,audience,resource,scopes_json,local_user_revision,family_id,auth_time,expires_at,created_at) VALUES($1,'runtime-local','access','fixture-local','local',$2,'graphit-cli','explicit-audience','','[\"presence-sdk\"]',1,'',0,$3,0)")
        .bind(digest.to_sql_hex()).bind(json!({"issuer":"local","subject":"fixture-local","username":"fixture","auth_method":"fixture","local_user_revision":1}).to_string())
        .bind(i64::try_from(seconds()*1_000_000).unwrap()+300_000_000).execute(&mut connection).await.unwrap();
    let local_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local_server = Server::start(
        local_listener,
        local_realtime_router(
            store.clone(),
            LocalRealtimeHttpConfig {
                audience: "explicit-audience".into(),
                identity_json_bytes: n(16384),
                realtime: realtime(),
            },
            &runtime,
        )
        .unwrap(),
    );
    let signal = Cancellation::default();
    let original = request(&signal, Duration::from_secs(180));
    let auth = AuthFixture::new(
        &origin,
        Credential::Native(raw.to_string()),
        None,
        &ordinary(),
        &original,
    );
    let local_auth = AuthFixture::new(
        &local_server.origin,
        Credential::Local,
        Some(auth.project_paths.root()),
        &ordinary(),
        &original,
    );
    assert_eq!(auth.project_id(), local_auth.project_id());
    let mut project_ids = vec![auth.project_id()];
    acl(&mut connection, &capabilities, &project_ids).await;

    let core_inventory = GlobalProjectInventory::at(&auth.paths, 65536)
        .unwrap()
        .load(original.snapshot())
        .unwrap();
    let maintained = core_inventory.get(auth.project_id()).unwrap();
    assert!(maintained.versions().any(|version| version == "main"));
    assert!(
        maintained
            .versions()
            .any(|version| version == "branch/ação")
    );
    assert!(
        auth.auth
            .issuer()
            .store()
            .load()
            .unwrap()
            .document()
            .provider("now")
            .is_some()
    );

    let http = BoundedClient::new(
        ClientPolicy {
            origin: &origin,
            allow_loopback_http: true,
            proxy: None,
            additional_roots: &[],
        },
        network(),
    )
    .unwrap();
    register_native(
        &http,
        &origin,
        &raw,
        &auth,
        &original,
        &["main", "branch/ação"],
    )
    .await;
    store
        .local_instance_registrar("explicit-audience", n(16384), n(65536))
        .unwrap()
        .register(
            LOCAL_RAW,
            &["presence-sdk".into()],
            &InstanceInventory::new(
                local_auth.instance_id().into(),
                vec![
                    InstanceProjectVersions::new(
                        auth.project_id().to_string(),
                        vec!["main".into(), "branch/ação".into()],
                    )
                    .unwrap(),
                ],
            )
            .unwrap(),
            pg::deadline(),
        )
        .await
        .unwrap();
    channels_and_lifecycle(
        &auth,
        &local_auth,
        &original,
        (&origin, &local_server.origin, &raw),
        &mut connection,
        &project_ids,
        &capabilities,
    )
    .await;
    corpus_section_matrix(
        &origin,
        &raw,
        &original,
        &mut connection,
        &mut project_ids,
        &capabilities,
    )
    .await;
    registered_owner_conflict(
        &origin,
        &raw,
        &key,
        &original,
        &mut connection,
        &mut project_ids,
        &capabilities,
    )
    .await;
    ordinary_and_service_lifetimes(&auth, &origin).await;
    signed_expiry_without_original_deadline(
        &origin,
        &key,
        &original,
        &mut connection,
        &mut project_ids,
        &capabilities,
    )
    .await;
    original_cancellation(&auth, &origin, &original, &signal).await;
    let cleanup_signal = Cancellation::default();
    let cleanup = request(&cleanup_signal, Duration::from_secs(10));
    assert!(auth.auth.remove_runtime(cleanup.snapshot()).is_ok());
    assert!(local_auth.auth.remove_runtime(cleanup.snapshot()).is_ok());
    runtime.shutdown().await.unwrap();
    local_server.shutdown().await;
    native_server.shutdown().await;
    store.shutdown(pg::deadline()).await.unwrap();
    drop(store);
    connection.close().await.unwrap();
    fixture.shutdown().unwrap();
}
