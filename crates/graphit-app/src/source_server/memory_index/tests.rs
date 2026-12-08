use super::*;
use graphit_auth::{Permission, profile::*};
use graphit_core::brand::Brand;
use graphit_daemon::{auth_startup::DaemonAuth, broker_verifiers::BrokerVerifierCache};

// Reuse the signed Broker used by the Native installation journeys. Its
// UserInfo and refresh endpoints are absent: authentication must use the JWT.
use crate::native_install_http::auth_fixture as native_support;

type SourceFixture = super::super::test_fixture::Fixture;

mod search_fixture {
    //! Memory fixtures for the index tests: a project with an embedding model, and writes.
    use super::super::*;
    use crate::foreground_memory_jobs::MemoryJobResources;
    use crate::foreground_source::foreground_memory_jobs_tests::{
        model_fixture, model_peer::ModelPeer,
    };
    use graphit_auth::{
        Permission,
        profile::{LocalDevice, LocalExecution},
    };
    use graphit_core::{
        brand::Brand,
        config::{ConfigSnapshot, ConfigStore},
    };
    use graphit_daemon::model_service as model_api;
    use graphit_daemon::model_service::ExpectedModel;
    use graphit_records::memory_attributes::{MemoryAttributes, MemoryClass};

    type SourceFixture = super::super::super::test_fixture::Fixture;

    fn read_limits() -> MemoryStoreReadLimits {
        MemoryStoreReadLimits {
            max_query_bytes: NonZeroUsize::new(65536).unwrap(),
            batch_rows: NonZeroU32::new(8192).unwrap(),
        }
    }
    fn configure(source: &mut SourceFixture, embedding: bool) -> ConfigSnapshot {
        let global = ConfigStore::global(&source.paths).unwrap();
        let cancel = Cancellation::default();
        for (module, enabled) in [
            (Module::Memory, true),
            (Module::Embedding, embedding),
            (Module::Ast, false),
            (Module::Knowledge, false),
        ] {
            global
                .set(
                    module.key(),
                    json!(enabled),
                    Duration::from_secs(5),
                    &cancel,
                )
                .unwrap();
        }
        let config = ConfigSnapshot::new(source.paths.brand(), [global.load().unwrap()]).unwrap();
        source.server.attach_project_hook(&config).unwrap();
        config
    }

    pub(super) struct Fixture {
        pub(super) source: SourceFixture,
        pub(super) model: ModelPeer,
        _resources: Arc<MemoryJobResources>,
        _bundle: model_fixture::Fixture,
    }
    impl Fixture {
        pub(super) async fn new() -> Self {
            Self::with_permissions(&[Permission::Read(Module::Memory), Permission::WriteMemory])
                .await
        }
        pub(super) async fn with_permissions(permissions: &[Permission]) -> Self {
            let mut source = super::super::test_fixture::fixture_with_projects(
                permissions,
                Brand::default(),
                NativeBinding::KiroV3,
                &["first-memory", "second-memory"],
            );
            local_profile(&source);
            let mut bundle = model_fixture::Fixture::metadata(model_api::TaskKind::Embedding);
            bundle.body["recipe"]["dimensions"] = serde_json::json!(128);
            std::fs::write(
                bundle.directory.path().join("model.json"),
                serde_json::to_vec(&bundle.body).unwrap(),
            )
            .unwrap();
            let settings = bundle.settings(&[crate::models::DEFAULT_SLOT]);
            let resolution = Arc::new(graphit_core::artifact_store::SnapshotContext::new(
                Instant::now() + Duration::from_secs(30),
                Cancellation::default(),
            ));
            // Follow production's metadata admission. The private artifact was
            // checked above; the real model child validates the weights on use.
            let resolved = model_api::ResolvedConfig::resolve_declared(
                bundle.settings(&[crate::models::DEFAULT_SLOT]),
                model_fixture::cpu_selection(),
                &resolution,
                &model_fixture::capture_policy(),
                graphit_core::artifact_store::SourceReadLimits::new(65536, 512, 65536).unwrap(),
                &model_fixture::manifest_limits(),
            )
            .unwrap();
            let cancel = Cancellation::default();
            ConfigStore::global(&source.paths)
                .unwrap()
                .set(
                    graphit_core::config::ConfigKey::new("daemon.models").unwrap(),
                    serde_json::to_value(settings).unwrap(),
                    Duration::from_secs(5),
                    &cancel,
                )
                .unwrap();
            let config = configure(&mut source, true);
            let policy = graphit_hub::policy::HubResourcePolicy::resolve(&config).unwrap();
            let expected =
                ExpectedModel::new(&resolved, crate::models::DEFAULT_SLOT, "cpu").unwrap();
            let mut resources = MemoryJobResources::remote(
                Arc::clone(&source.auth),
                None,
                crate::foreground_memory_jobs::test_broker_cache(&policy),
                policy,
                NativeBinding::KiroV3,
            )
            .unwrap();
            let model = ModelPeer::bind(&mut resources, expected).await;
            let resources = Arc::new(resources);
            source
                .server
                .attach_semantic_model(Some(Arc::clone(&resources)))
                .unwrap();
            assert!(Arc::ptr_eq(
                &source.server.0.semantic_model().unwrap().unwrap(),
                &resources
            ));
            Self {
                source,
                model,
                _resources: resources,
                _bundle: bundle,
            }
        }
        pub(super) async fn close(mut self) {
            self.source.server.shutdown().await.unwrap();
            self.model.shutdown().await.unwrap();
        }
    }

    fn local_profile(source: &SourceFixture) {
        use graphit_auth::profile::{
            AiService, LocalCredentials, ProfileCredentials, ProfileData, ProviderConfig,
            ProviderKind, S3Location, S3Source, Secret,
        };
        let store = source.auth.issuer().store();
        store
            .mutate(|doc| {
                doc.add_provider(
                    "cpu".into(),
                    ProviderConfig {
                        kind: ProviderKind::Local {
                            allow_aws_credential_chain: false,
                            broker: None,
                        },
                        embedding: AiService::Local(LocalExecution {
                            device: LocalDevice::Cpu,
                            device_id: 0,
                        }),
                        rerank: AiService::Disabled,
                        s3: S3Location {
                            bucket: None,
                            region: None,
                            endpoint: None,
                            prefix: None,
                            source: S3Source::LocalCredentials,
                        },
                    },
                    1,
                )?;
                doc.replace_profile_data(
                    ProfileData {
                        name: "local".into(),
                        provider: "cpu".into(),
                        username: "Memory fixture".into(),
                        organization: None,
                        teams: vec![],
                        credentials: ProfileCredentials::Local(LocalCredentials {
                            anonymous: false,
                            mcp_key: Some(Secret::new(secrecy::SecretString::from(
                                "memory-local-fixture",
                            ))),
                            broker_key: None,
                            embedding_api_key: None,
                            rerank_api_key: None,
                            s3: None,
                        }),
                    },
                    1,
                )?;
                doc.activate("local")?;
                Ok(())
            })
            .unwrap();
    }

    macro_rules! admissions {
        ($source:ident,$index:expr,$cancel:ident,$request:ident,$issuer:ident,$read:ident,$write:ident) => {
            let $cancel = Cancellation::default();
            let $request = RequestContext::new(
                $source.server.0.policy.content,
                &$cancel,
                Instant::now() + Duration::from_secs(60),
            )
            .unwrap();
            let $issuer = $source.auth.issuer();
            let (paths, id, version) = &$source.projects[$index];
            let live = PublicationScope::project(paths, *id).unwrap();
            let $write = $issuer
                .authenticate_runtime(&$source.raw)
                .unwrap()
                .with_project(ProjectSelection {
                    scope: &live,
                    version,
                })
                .unwrap();
            let $read = &$write;
        };
    }

    fn write_limits() -> MemoryStoreWriteLimits {
        MemoryStoreWriteLimits {
            read: read_limits(),
            max_input_bytes: NonZeroUsize::new(1048576).unwrap(),
            max_row_bytes: NonZeroUsize::new(2097152).unwrap(),
        }
    }
    fn input(_key: &str, body: &str) -> CreateMemory {
        CreateMemory {
            title: "Memory record".into(),
            body: body.into(),
            attributes: MemoryAttributes {
                classification: MemoryClass::Fact,
                mandatory: false,
                important: false,
            },
            tags: vec!["retained".into()],
            references: None,
        }
    }
    pub(super) async fn create(
        source: &SourceFixture,
        index: usize,
        key: &str,
        body: &str,
    ) -> Memory {
        admissions!(source, index, cancel, request, _issuer, _read, write);
        NativeMemoryStore::create(request.snapshot(), &write, input(key, body), write_limits())
            .await
            .unwrap()
    }
    /// A shared Answer in project `index`.
    pub(super) async fn create_answer(
        source: &SourceFixture,
        index: usize,
        question: &str,
    ) -> graphit_records::answer_store::Answer {
        admissions!(source, index, cancel, request, _issuer, _read, write);
        graphit_records::answer_store::NativeAnswerStore::create(
            request.snapshot(),
            &write,
            graphit_records::answer_store::NewAnswer {
                question: question.into(),
                document: format!("{question}: indexed with the project"),
                title: None,
                origin: graphit_records::answer_store::model::AnswerOrigin::Cli,
                references: None,
            },
            write_limits(),
        )
        .await
        .unwrap()
    }
    /// FTS over the project's Memory, as the catalogue search reads it.
    pub(super) async fn search(
        source: &SourceFixture,
        index: usize,
        text: &str,
    ) -> MemoryLexicalSearchRead {
        admissions!(source, index, cancel, request, _issuer, read, _write);
        NativeMemoryStore::search_lexical(
            request.snapshot(),
            read,
            MemoryLexicalQuery {
                text: text.into(),
                filter: MemoryListFilter::default(),
                include_deleted_history: false,
                top_k: NonZeroUsize::new(4).unwrap(),
            },
            read_limits(),
        )
        .await
        .unwrap()
    }
}

fn request(cancel: &Cancellation) -> RequestContext<'_> {
    let config = ConfigSnapshot::new(&Brand::default(), []).unwrap();
    RequestContext::new(
        graphit_hub::policy::HubResourcePolicy::resolve(&config)
            .unwrap()
            .content(),
        cancel,
        Instant::now() + Duration::from_secs(90),
    )
    .unwrap()
}

struct Connection {
    client: rmcp::service::RunningService<rmcp::RoleClient, ()>,
    serving: tokio::task::JoinHandle<io::Result<()>>,
}
impl Connection {
    async fn new(source: &SourceFixture, request: &RequestContext<'_>) -> Self {
        let listener = graphit_core::tcp_listener::reserve(
            graphit_core::tcp_listener::Options {
                address: std::net::Ipv4Addr::LOCALHOST.into(),
                ports: graphit_core::tcp_listener::PortSelection::Ephemeral,
                timeout: Duration::from_secs(5),
            },
            request.cancellation(),
        )
        .unwrap();
        let address = listener.address();
        graphit_daemon::source_discovery::publish_discovery(
            &source.auth,
            &listener,
            source.server.0.policy.content.max_input_bytes,
            request.snapshot(),
        )
        .unwrap();
        let server = source.server.clone();
        let serving =
            tokio::spawn(
                async move { crate::source_server::Handlers::serve(&server, listener).await },
            );
        let client = crate::ast_source::connect_handlers(
            &source.paths,
            address,
            &crate::source_server::test_http_client(),
            request,
            (),
        )
        .await
        .unwrap();
        Self { client, serving }
    }
    async fn tool(&self, name: &str, input: Value) -> CallToolResult {
        self.client
            .peer()
            .call_tool(
                CallToolRequestParams::new(name.to_owned())
                    .with_arguments(input.as_object().unwrap().clone()),
            )
            .await
            .unwrap()
    }
    async fn close(self) -> tokio::task::JoinHandle<io::Result<()>> {
        self.client.cancel().await.unwrap();
        self.serving
    }
}
fn payload(result: &CallToolResult) -> &Value {
    assert_ne!(result.is_error, Some(true), "{result:?}");
    result.structured_content.as_ref().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_index_ensure_refresh_search_and_disabled_selection_use_real_proxy() {
    let mut source = super::super::test_fixture::fixture(
        &[Permission::Read(Module::Memory), Permission::WriteMemory],
        Brand::default(),
        NativeBinding::Codex,
    );
    let cancel = Cancellation::default();
    let request = request(&cancel);
    let config = ConfigSnapshot::new(source.paths.brand(), []).unwrap();
    source.server.attach_project_hook(&config).unwrap();
    search_fixture::create(
        &source,
        0,
        "project-index",
        "indexneedle authoritative corpus",
    )
    .await;
    let connection = Connection::new(&source, &request).await;
    let ensured = connection.tool(TOOL, json!({})).await;
    let ensured = payload(&ensured);
    assert_eq!(ensured["scope"], "project");
    assert_eq!(ensured["lexical"]["state"], "ready");
    assert_eq!(ensured["semantic"]["state"], "not_configured");
    let pin = ensured["lexical"]["generation"]["sdk_version"]
        .as_u64()
        .unwrap();
    let repeated = connection.tool(TOOL, json!({})).await;
    assert_eq!(
        payload(&repeated)["lexical"]["generation"]["sdk_version"],
        pin
    );
    let refreshed_result = connection.tool(TOOL, json!({"refresh":true})).await;
    let refreshed = payload(&refreshed_result);
    assert_eq!(refreshed["lexical"]["state"], "published");
    assert!(refreshed["lexical"]["recovery_key"].is_object());
    let refreshed_pin = refreshed["lexical"]["generation"]["sdk_version"]
        .as_u64()
        .unwrap();
    assert!(refreshed_pin > pin);
    crate::memory_index_entry::tests::assert_publication_delivery(&refreshed_result);
    // A cancellation observed together with the completed result must not
    // become success or discard this actual SDK publication and receipt.
    let late = finish_response(Ok(Ok(refreshed.clone())), true);
    assert_eq!(late.is_error, Some(true));
    let late = late.structured_content.unwrap();
    assert_eq!(late["code"], "request_cancelled_or_expired");
    assert_eq!(late["result"]["lexical"], refreshed["lexical"]);
    assert!(matches!(
        search_fixture::search(&source, 0, "indexneedle").await,
        MemoryLexicalSearchRead::Published { hits, .. } if hits.len() == 1
    ));
    let project = ConfigStore::project(&source.projects[0].0).unwrap();
    project
        .set(
            Module::Memory.key(),
            json!(false),
            Duration::from_secs(5),
            &cancel,
        )
        .unwrap();
    let disabled = connection.tool(TOOL, json!({"refresh":true})).await;
    assert_eq!(disabled.is_error, Some(true));
    assert_eq!(
        disabled.structured_content.as_ref().unwrap()["error"]["code"],
        "module_disabled"
    );
    project
        .set(
            Module::Memory.key(),
            json!(true),
            Duration::from_secs(5),
            &cancel,
        )
        .unwrap();
    let unchanged = connection.tool(TOOL, json!({})).await;
    assert_eq!(
        payload(&unchanged)["lexical"]["generation"]["sdk_version"],
        refreshed_pin
    );
    let serving = connection.close().await;
    source.server.shutdown().await.unwrap();
    serving.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fenced_memory_permission_does_not_authorize_explicit_ordinary_index() {
    let source = super::super::test_fixture::fixture(
        &[
            Permission::Read(Module::Memory),
            Permission::WriteFencedMemory,
        ],
        Brand::default(),
        NativeBinding::Codex,
    );
    let cancel = Cancellation::default();
    let request = request(&cancel);
    let connection = Connection::new(&source, &request).await;
    let denied = connection.tool(TOOL, json!({})).await;
    assert_eq!(denied.is_error, Some(true));
    assert_eq!(
        denied.structured_content.as_ref().unwrap()["error"]["code"],
        "access_denied"
    );
    assert_eq!(
        search_fixture::search(&source, 0, "absent").await,
        MemoryLexicalSearchRead::NoCorpus
    );
    let serving = connection.close().await;
    source.server.shutdown().await.unwrap();
    serving.await.unwrap().unwrap();
}

fn native_store(source: &SourceFixture, _request: &RequestContext<'_>) -> Arc<DaemonAuth> {
    Arc::clone(&source.auth)
}
fn native_profile(
    store: &DaemonAuth,
    broker: &native_support::Broker,
    audience: &str,
    request: &RequestContext<'_>,
) {
    let binding = BrokerService {
        endpoint: broker.origin.clone(),
        mcp_resource: None,
        allow_anonymous: false,
    };
    let expiry = native_support::now() + 600;
    let data = ProfileData {
        name: "native".into(),
        provider: "service".into(),
        username: "display-not-principal".into(),
        organization: None,
        teams: vec![],
        credentials: ProfileCredentials::Broker {
            issuer: broker.origin.clone(),
            subject: "native-fixture-sub".into(),
            s3_disabled: true,
            tokens: OidcTokens {
                access_token: Secret::new(broker.token(expiry, audience).into()),
                refresh_token: None,
                id_token: Secret::new("historical-fixture-id-token".into()),
                expires_at: (expiry * 1_000_000).try_into().unwrap(),
            },
        },
    };
    let _ = request;
    let result = store
        .issuer()
        .store()
        .mutate(|doc| {
            if doc.provider("service").is_none() {
                doc.add_provider(
                    "service".into(),
                    ProviderConfig {
                        kind: ProviderKind::Broker(binding),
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
                )?;
            }
            let updated = doc
                .profile("native")
                .map_or(1, |profile| profile.updated_at() + 1);
            doc.replace_profile_data(data, updated)?;
            doc.activate("native")
        })
        .unwrap();
    assert_eq!(result, graphit_auth::store::AuthPublicationEffect::Applied);
}
fn cache(source: &SourceFixture) -> Arc<BrokerVerifierCache> {
    Arc::new(BrokerVerifierCache::new(
        graphit_http::client::Limits {
            request_body_bytes: 8192,
            response_body_bytes: 8192,
            url_bytes: 2048,
            header_bytes: 16384,
            header_count: 32,
            max_in_flight: 8,
            max_idle_per_host: 2,
            idle_timeout: Duration::from_secs(30),
            max_certificates: 2,
            max_certificate_bytes: 8192,
        },
        crate::admin_auth::verifier_limits(source.server.0.policy.content),
        true,
        None,
        &[],
    ))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn verified_user_index_through_project_selected_proxy_preserves_subject_and_warm_jwks() {
    let broker = native_support::Broker::start().await;
    let mut source = super::super::test_fixture::fixture_with_projects(
        &[
            Permission::Read(Module::Memory),
            Permission::WriteMemory,
            Permission::ReadUser,
            Permission::MutateUser,
            Permission::External(graphit_auth::ExternalEffect::RemoteRequest),
        ],
        Brand::default(),
        NativeBinding::Codex,
        &["project"],
    );
    let cancel = Cancellation::default();
    let request = request(&cancel);
    let store = native_store(&source, &request);
    native_profile(&store, &broker, "broker-api", &request);
    source
        .auth
        .issuer()
        .set_record_storage_resolver(Arc::new(crate::task_server::tests::LocalRecordStorage))
        .unwrap();
    let cache = cache(&source);
    source
        .server
        .attach_native_verifiers(Arc::clone(&cache))
        .unwrap();
    let issuer = source.auth.issuer();
    let caller = issuer.authenticate_runtime(&source.raw).unwrap();
    let verifier = crate::foreground_user_memory::native_verifier(issuer, &caller, Some(&cache))
        .await
        .unwrap()
        .unwrap();
    assert!(Arc::ptr_eq(
        &verifier,
        &crate::foreground_user_memory::native_verifier(issuer, &caller, Some(&cache))
            .await
            .unwrap()
            .unwrap()
    ));
    assert_eq!(broker.requests(), [0, 0]);
    let caller = issuer
        .authenticate_native(&caller, &verifier, &request)
        .await
        .unwrap();
    let connection = Connection::new(&source, &request).await;
    let absent = connection.tool(TOOL, json!({"scope":"user"})).await;
    assert_eq!(payload(&absent)["scope"], "user");
    assert_eq!(payload(&absent)["lexical"]["state"], "no_corpus");
    assert!(payload(&absent).get("project").is_none());
    let warm = broker.requests();
    assert_eq!(warm, [1, 1]);
    assert_eq!(caller.identity().unwrap().subject, "native-fixture-sub");
    let write = &caller;
    let limits = write_limits(&source.server.0).unwrap_or_else(|error| panic!("{}", error.0));
    NativeUserMemoryStore::create(
        request.snapshot(),
        write,
        CreateMemory {
            title: "User index".into(),
            body: "userindexneedle belongs to verified subject".into(),
            attributes: graphit_records::memory_attributes::MemoryAttributes {
                classification: graphit_records::memory_attributes::MemoryClass::Fact,
                mandatory: false,
                important: false,
            },
            tags: vec![],
            references: None,
        },
        limits,
    )
    .await
    .unwrap();
    let ensured = connection.tool(TOOL, json!({"scope":"user"})).await;
    assert_eq!(payload(&ensured)["lexical"]["state"], "ready");
    assert_eq!(payload(&ensured)["semantic"]["state"], "not_configured");
    let generation: UserMemoryGeneration =
        serde_json::from_value(payload(&ensured)["lexical"]["generation"].clone()).unwrap();
    assert_eq!(generation.owner.identity.subject(), "native-fixture-sub");
    let refreshed = connection
        .tool(TOOL, json!({"scope":"user","refresh":true}))
        .await;
    assert_eq!(payload(&refreshed)["lexical"]["state"], "published");
    let read = &caller;
    let found = NativeUserMemoryStore::search_lexical(
        request.snapshot(),
        read,
        MemoryLexicalQuery {
            text: "userindexneedle".into(),
            filter: MemoryListFilter::default(),
            include_deleted_history: false,
            top_k: NonZeroUsize::new(4).unwrap(),
        },
        limits.read,
    )
    .await
    .unwrap();
    assert!(matches!(
        found,
        UserMemoryLexicalSearchRead::Published { total_hits: 1, .. }
    ));
    assert_eq!(broker.requests(), warm);
    let mixed = connection
        .tool(TOOL, json!({"scope":"user","project_version":"main"}))
        .await;
    assert_eq!(mixed.is_error, Some(true));
    assert_eq!(
        mixed.structured_content.as_ref().unwrap()["error"]["code"],
        "invalid_arguments"
    );
    native_profile(&store, &broker, "other-service", &request);
    let wrong_audience = connection.tool(TOOL, json!({"scope":"user"})).await;
    assert_eq!(wrong_audience.is_error, Some(true));
    assert_eq!(
        wrong_audience.structured_content.as_ref().unwrap()["error"]["code"],
        "service_denied"
    );
    assert_eq!(broker.requests(), warm);
    let serving = connection.close().await;
    source.server.shutdown().await.unwrap();
    serving.await.unwrap().unwrap();
    broker.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn configured_index_uses_existing_model_and_preserves_lexical_publication_on_model_failure() {
    let mut fixture = search_fixture::Fixture::new().await;
    search_fixture::create(&fixture.source, 0, "model-index", "model index first text").await;
    let cancel = Cancellation::default();
    let request = request(&cancel);
    let connection = Connection::new(&fixture.source, &request).await;
    let indexed = connection.tool(TOOL, json!({})).await;
    assert_eq!(payload(&indexed)["lexical"]["state"], "ready");
    assert_eq!(payload(&indexed)["semantic"]["state"], "complete");
    assert_eq!(
        payload(&indexed)["semantic"]["last_attachment"]["state"],
        "published"
    );
    let repeated = connection.tool(TOOL, json!({})).await;
    assert_eq!(payload(&repeated)["semantic"]["state"], "complete");
    assert!(payload(&repeated)["semantic"]["last_attachment"].is_null());
    search_fixture::create(
        &fixture.source,
        0,
        "model-index-second",
        "second new document needs inference",
    )
    .await;
    fixture.model.shutdown().await.unwrap();
    let failed = connection.tool(TOOL, json!({"refresh":true})).await;
    assert_eq!(failed.is_error, Some(true));
    let failed = failed.structured_content.as_ref().unwrap();
    assert_eq!(failed["error"]["code"], "model_failed");
    let serving = connection.close().await;
    fixture.close().await;
    serving.await.unwrap().unwrap();
}

/// A caller who may write Answers refreshes the Answers index too, reported under `answers`;
/// one who may not sees Memory only.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn configured_index_covers_answers_for_answer_writers() {
    let fixture = search_fixture::Fixture::with_permissions(&[
        Permission::Read(Module::Memory),
        Permission::WriteMemory,
        Permission::Read(Module::Answer),
        Permission::MutateModule(Module::Answer),
    ])
    .await;
    search_fixture::create(&fixture.source, 0, "with-answers", "memory beside answers").await;
    let cancel = Cancellation::default();
    let request = request(&cancel);
    let connection = Connection::new(&fixture.source, &request).await;
    let before = connection.tool(TOOL, json!({})).await;
    assert_eq!(payload(&before)["semantic"]["state"], "complete");
    assert_eq!(payload(&before)["answers"]["lexical"]["state"], "no_corpus");
    assert_eq!(
        payload(&before)["answers"]["semantic"]["state"],
        "no_corpus"
    );
    let answer = search_fixture::create_answer(&fixture.source, 0, "Indexed answer?").await;
    let indexed = connection.tool(TOOL, json!({})).await;
    assert_eq!(payload(&indexed)["lexical"]["state"], "ready");
    assert_eq!(payload(&indexed)["answers"]["lexical"]["state"], "ready");
    assert_eq!(
        payload(&indexed)["answers"]["semantic"]["state"],
        "complete"
    );
    assert_eq!(
        payload(&indexed)["answers"]["semantic"]["last_attachment"]["state"],
        "published"
    );
    // Memory's vectors were already complete; only the Answer needed inference.
    assert!(payload(&indexed)["semantic"]["last_attachment"].is_null());
    let refreshed = connection.tool(TOOL, json!({"refresh":true})).await;
    assert_eq!(
        payload(&refreshed)["answers"]["lexical"]["state"],
        "published"
    );
    let (paths, id, version) = &fixture.source.projects[0];
    let live = PublicationScope::project(paths, *id).unwrap();
    let reader = fixture
        .source
        .auth
        .issuer()
        .authenticate_runtime(&fixture.source.raw)
        .unwrap()
        .with_project(ProjectSelection {
            scope: &live,
            version,
        })
        .unwrap();
    let found = graphit_records::answer_store::NativeAnswerStore::search_lexical(
        request.snapshot(),
        &reader,
        "indexed",
        NonZeroUsize::new(4).unwrap(),
        MemoryStoreReadLimits {
            max_query_bytes: NonZeroUsize::new(65536).unwrap(),
            batch_rows: NonZeroU32::new(64).unwrap(),
        },
    )
    .await
    .unwrap();
    assert_eq!(found.hits[0].answer.id, answer.id);
    let serving = connection.close().await;
    fixture.close().await;
    serving.await.unwrap().unwrap();

    // Without Answer writes the index covers Memory only.
    let fixture = search_fixture::Fixture::new().await;
    search_fixture::create(&fixture.source, 0, "memory-only", "memory without answers").await;
    let connection = Connection::new(&fixture.source, &request).await;
    let memory_only = connection.tool(TOOL, json!({})).await;
    assert_eq!(payload(&memory_only)["semantic"]["state"], "complete");
    assert!(payload(&memory_only).get("answers").is_none());
    let serving = connection.close().await;
    fixture.close().await;
    serving.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_terminal_user_memory_uses_verified_subject_and_rejects_project_selection() {
    use axum::body::{Body, to_bytes};
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;
    let broker = native_support::Broker::start().await;
    let mut source = super::super::test_fixture::fixture_with_projects(
        &[
            Permission::Read(Module::Memory),
            Permission::WriteMemory,
            Permission::ReadUser,
            Permission::MutateUser,
            Permission::External(graphit_auth::ExternalEffect::RemoteRequest),
        ],
        Brand::default(),
        NativeBinding::Codex,
        &["project"],
    );
    let cancel = Cancellation::default();
    let request = request(&cancel);
    let store = native_store(&source, &request);
    native_profile(&store, &broker, "broker-api", &request);
    source
        .auth
        .issuer()
        .set_record_storage_resolver(Arc::new(crate::task_server::tests::LocalRecordStorage))
        .unwrap();
    source
        .server
        .attach_native_verifiers(cache(&source))
        .unwrap();
    let policy = crate::foreground_tasks::task_policy(
        &source.server.0.policy.native_install.hub,
        NativeBinding::Codex,
    )
    .unwrap();
    source.server.attach_tasks(policy).unwrap();
    let tasks = source.server.task_server().unwrap();
    async fn call(
        tasks: &crate::task_server::TaskServer,
        raw: &str,
        operation: &str,
        body: Value,
    ) -> (StatusCode, Value) {
        let response = tasks
            .native_router()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/records/native/{operation}"))
                    .header("content-type", "application/json")
                    .header("x-graphit-auth-origin", "runtime")
                    .header("authorization", format!("Bearer {raw}"))
                    .body(Body::from(serde_json::to_vec(&body).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        (
            status,
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap(),
        )
    }
    let (status, absent) = call(
        &tasks,
        &source.raw,
        "memory_list",
        json!({"scope":"user","input":{}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{absent}");
    assert_eq!(absent["native"]["state"], "no_corpus");
    let (status,created)=call(&tasks,&source.raw,"memory_create",json!({"scope":"user","input":{"title":"User record","body":"Verified Native user body","classification":"fact","tags":[]}})).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["id"].clone();
    assert!(id.is_string());
    let (status, listed) = call(
        &tasks,
        &source.raw,
        "memory_list",
        json!({"scope":"user","input":{}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["native"]["memories"].as_array().unwrap().len(), 1);
    assert_eq!(call(&tasks,&source.raw,"memory_get",json!({"scope":"user","selection":{"project_dir":source.projects[0].0.root()},"input":{"id":id}})).await.0,StatusCode::BAD_REQUEST);
    let (status, history) = call(
        &tasks,
        &source.raw,
        "memory_history",
        json!({"scope":"user","input":{"id":id}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{history}");
    assert!(history.to_string().contains("Verified Native user body"));
    source.server.shutdown().await.unwrap();
    let mut anonymous = super::super::test_fixture::fixture(
        &[Permission::ReadUser, Permission::MutateUser],
        Brand::default(),
        NativeBinding::Codex,
    );
    let policy = crate::foreground_tasks::task_policy(
        &anonymous.server.0.policy.native_install.hub,
        NativeBinding::Codex,
    )
    .unwrap();
    anonymous.server.attach_tasks(policy).unwrap();
    let tasks = anonymous.server.task_server().unwrap();
    assert_eq!(
        call(
            &tasks,
            &anonymous.raw,
            "memory_list",
            json!({"scope":"user","input":{}})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    anonymous.server.shutdown().await.unwrap();
}
