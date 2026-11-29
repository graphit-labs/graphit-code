use super::*;
use serde_json::{Value, json};

const INSTANCE: &str = "fixture-installation";
const PROJECT: &str = "01M1YEAE1WYMWG9KJKV1XQC4T4";
#[test]
fn broker_inventory_url_preserves_prefix_and_escapes() {
    let id = InstallationId::new(INSTANCE).unwrap();
    for (endpoint, expected) in [
        (
            "https://example.test/api",
            "https://example.test/api/v1/instances/fixture-installation/inventory",
        ),
        (
            "https://example.test/api/",
            "https://example.test/api/v1/instances/fixture-installation/inventory",
        ),
        (
            "https://example.test/a%20b/@path",
            "https://example.test/a%20b/@path/v1/instances/fixture-installation/inventory",
        ),
    ] {
        assert_eq!(inventory_url(endpoint, &id).unwrap().as_str(), expected);
    }
}

use crate::auth_startup::StartupPolicy;
use graphit_auth::{
    AuthPolicy,
    profile::{
        AiService, BrokerService, LocalCredentials, OidcTokens, ProfileCredentials, ProfileData,
        ProfileLimits, ProviderConfig, ProviderKind, S3Location, S3Source, Secret,
    },
    store::AuthPublicationEffect,
};
use graphit_core::{
    brand::Brand, file_lock::Cancellation, installation_identity::InstallationIdentityStore,
    project_paths::InstallationPaths,
};
use graphit_http::client::{ClientPolicy, Limits};
use graphit_hub::native::ContentLimits;
use secrecy::SecretString;
use std::{
    sync::{Arc, Mutex as StdMutex},
    time::{Duration, Instant},
};

fn request_until(cancel: &Cancellation, deadline: Instant) -> RequestContext<'_> {
    RequestContext::new(
        ContentLimits {
            max_input_bytes: 65536,
            max_output_bytes: 65536,
            max_depth: 32,
            max_nodes: 4096,
            max_scalar_bytes: 4096,
            max_collection_entries: 64,
        },
        cancel,
        deadline,
    )
    .unwrap()
}
fn startup() -> StartupPolicy {
    StartupPolicy {
        profiles: ProfileLimits::default(),
        authority: AuthPolicy::default(),
    }
}
fn network(endpoint: &str, response_bytes: usize) -> BoundedClient {
    network_with_request_bound(endpoint, response_bytes, 65536)
}
fn network_with_request_bound(
    endpoint: &str,
    response_bytes: usize,
    request_bytes: usize,
) -> BoundedClient {
    BoundedClient::new(
        ClientPolicy {
            origin: endpoint,
            allow_loopback_http: true,
            proxy: None,
            additional_roots: &[],
        },
        Limits {
            request_body_bytes: request_bytes,
            response_body_bytes: response_bytes,
            url_bytes: 8192,
            header_bytes: 8192,
            header_count: 32,
            max_in_flight: 1,
            max_idle_per_host: 1,
            idle_timeout: Duration::from_secs(30),
            max_certificates: 8,
            max_certificate_bytes: 65536,
        },
    )
    .unwrap()
}
struct TemporaryInstallation {
    _directory: tempfile::TempDir,
    paths: InstallationPaths,
}
impl TemporaryInstallation {
    fn new(_original: &RequestContext<'_>) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let owner = directory.path().join("installation");
        let paths =
            InstallationPaths::resolve(Brand::default(), directory.path(), None, Some(&owner))
                .unwrap();
        graphit_fs::create_private_directory(paths.root()).unwrap();
        Self {
            _directory: directory,
            paths,
        }
    }
}
fn profile(auth: &DaemonAuth, endpoint: &str, key: &str, username: &str, name: &str) {
    install_profile(
        auth,
        ProviderKind::Local {
            allow_aws_credential_chain: false,
            broker: Some(BrokerService {
                endpoint: endpoint.into(),
                mcp_resource: None,
                allow_anonymous: false,
            }),
        },
        ProfileData {
            name: name.into(),
            provider: "inventory".into(),
            username: username.into(),
            organization: None,
            teams: vec![],
            credentials: ProfileCredentials::Local(LocalCredentials {
                anonymous: false,
                mcp_key: Some(Secret::new(SecretString::from(
                    "runtime-inventory-local-key",
                ))),
                broker_key: Some(Secret::new(SecretString::from(key))),
                embedding_api_key: None,
                rerank_api_key: None,
                s3: None,
            }),
        },
    );
}
fn install_profile(auth: &DaemonAuth, kind: ProviderKind, data: ProfileData) {
    let store = auth.issuer().store();
    let result = store
        .mutate(|doc| {
            let s3_source = match &kind {
                ProviderKind::Broker(_) => S3Source::BrokerScope,
                ProviderKind::Local { .. } => S3Source::LocalCredentials,
            };
            if doc.provider("inventory").is_none() {
                doc.add_provider(
                    "inventory".into(),
                    ProviderConfig {
                        kind,
                        embedding: AiService::Disabled,
                        rerank: AiService::Disabled,
                        s3: S3Location {
                            bucket: None,
                            region: None,
                            endpoint: None,
                            prefix: None,
                            source: s3_source,
                        },
                    },
                    1,
                )?;
            }
            let profile_name = data.name.clone();
            doc.replace_profile_data(data, 1)?;
            doc.activate(&profile_name)
        })
        .unwrap();
    assert_eq!(result, AuthPublicationEffect::Applied);
}

#[tokio::test]
async fn native_inventory_needs_refresh_before_any_request() {
    let cancel = Cancellation::default();
    let original = request_until(&cancel, Instant::now() + Duration::from_secs(30));
    let temp = TemporaryInstallation::new(&original);
    let endpoint = "http://127.0.0.1:1";
    let auth = DaemonAuth::start(&temp.paths, startup(), &original).unwrap();
    install_profile(
        &auth,
        ProviderKind::Broker(BrokerService {
            endpoint: endpoint.into(),
            mcp_resource: None,
            allow_anonymous: false,
        }),
        ProfileData {
            name: "native".into(),
            provider: "inventory".into(),
            username: "fixture".into(),
            organization: None,
            teams: vec![],
            credentials: ProfileCredentials::Broker {
                issuer: endpoint.into(),
                subject: "fixture-native".into(),
                s3_disabled: true,
                tokens: OidcTokens {
                    access_token: Secret::new(SecretString::from("stored-access-token")),
                    refresh_token: None,
                    id_token: Secret::new(SecretString::from("not-an-id-token")),
                    // Renewable OAuth profile expiry is stored in UTC microseconds; long past.
                    expires_at: 1_000_000,
                },
            },
        },
    );
    let owner = auth.issuer().installation_principal();
    let client = network(endpoint, 65536);
    assert!(matches!(
        publish_maintained_inventory(&client, &auth, &owner, &original, 65536).await,
        Err(OwnInventoryPublicationFailure::Admission {
            source: InventoryAdmissionFailure::Auth(ServiceUseError::NeedsRefresh),
            effect: NetworkEffect::NotSent,
        })
    ));
}

fn runtime_key(auth: &DaemonAuth, original: &RequestContext<'_>) -> String {
    let checked = auth.runtime().check(original.snapshot()).unwrap();
    String::from_utf8(checked.secret(original.snapshot()).unwrap().to_vec()).unwrap()
}
/// The Broker inventory endpoint as graphit-code sees it: PUT replaces the instance's
/// document and answers 204. `failure` makes it answer with a remote error instead.
#[derive(Default)]
struct FakeInventory {
    projects: Option<Value>,
    failure: Option<(u16, &'static str)>,
}
async fn fake_inventory_broker(
    id: &InstallationId,
    key: &'static str,
) -> (String, Arc<StdMutex<FakeInventory>>) {
    use axum::{
        Json, Router,
        extract::State,
        http::{HeaderMap, StatusCode, header},
        response::IntoResponse,
        routing::put,
    };
    type Shared = Arc<StdMutex<FakeInventory>>;
    let state: Shared = Arc::default();
    let path = format!("/v1/instances/{}/inventory", id.as_str());
    let router =
        Router::new()
            .route(
                &path,
                put(
                    move |State(state): State<Shared>,
                          headers: HeaderMap,
                          Json(body): Json<Value>| async move {
                        let mut state = state.lock().unwrap();
                        let bearer = headers
                            .get(header::AUTHORIZATION)
                            .and_then(|value| value.to_str().ok());
                        let failure = state.failure.or((bearer != Some(&format!("Bearer {key}")))
                            .then_some((401, "unauthenticated")));
                        if let Some((status, code)) = failure {
                            return (
                                StatusCode::from_u16(status).unwrap(),
                                Json(json!({"error":{"code":code,"message":"refused"}})),
                            )
                                .into_response();
                        }
                        state.projects = Some(body["projects"].clone());
                        StatusCode::NO_CONTENT.into_response()
                    },
                ),
            )
            .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (endpoint, state)
}
fn remote_code(result: Result<(), OwnInventoryPublicationFailure>) -> String {
    match result {
        Err(OwnInventoryPublicationFailure::Remote { code, effect }) => {
            assert_eq!(effect, NetworkEffect::MayHaveApplied);
            code
        }
        other => panic!("expected a Broker error code, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_inventory_publishes_and_reports_remote_codes_through_a_fake_broker() {
    let cancel = Cancellation::default();
    let original = request_until(&cancel, Instant::now() + Duration::from_secs(60));
    let temp = TemporaryInstallation::new(&original);
    let id = InstallationIdentityStore::new(&temp.paths)
        .unwrap()
        .ensure(Duration::from_secs(5), original.cancellation())
        .unwrap()
        .unit_id()
        .clone();
    let auth = DaemonAuth::start(&temp.paths, startup(), &original).unwrap();
    let (endpoint, broker) = fake_inventory_broker(&id, "inventory-broker-key").await;
    profile(
        &auth,
        &endpoint,
        "inventory-broker-key",
        "fixture",
        "access",
    );
    let key = runtime_key(&auth, &original);
    let caller = auth.issuer().authenticate_runtime(&key).unwrap();
    let client = network(&endpoint, 65536);

    publish_maintained_inventory(&client, &auth, &caller, &original, 65536)
        .await
        .unwrap();
    assert_eq!(broker.lock().unwrap().projects, Some(json!([])));
    // Codes decide, whatever the status; the contract's statuses are only the kinds.
    for (status, code) in [
        (403, "forbidden"),
        (409, "owner_conflict"),
        (503, "deadline"),
        (400, "invalid_inventory"),
    ] {
        broker.lock().unwrap().failure = Some((status, code));
        assert_eq!(
            remote_code(
                publish_maintained_inventory(&client, &auth, &caller, &original, 65536).await
            ),
            code
        );
    }
    broker.lock().unwrap().failure = None;
    profile(&auth, &endpoint, "another-key", "fixture", "access");
    assert_eq!(
        remote_code(publish_maintained_inventory(&client, &auth, &caller, &original, 65536).await),
        "unauthenticated"
    );
    cancel.cancel();
    assert!(matches!(
        publish_maintained_inventory(&client, &auth, &caller, &original, 65536).await,
        Err(OwnInventoryPublicationFailure::Admission {
            source: InventoryAdmissionFailure::Scope(ref error),
            effect: NetworkEffect::NotSent,
        }) if error.kind() == io::ErrorKind::Interrupted
    ));
}

#[test]
fn broker_inventory_publication_encoding_uses_actual_client_bound_and_preserves_labels() {
    let cancellation = Cancellation::default();
    let original = request_until(&cancellation, Instant::now() + Duration::from_secs(5));
    let projects = vec![MaintainedProjectVersions {
        project_id: PROJECT.parse().unwrap(),
        versions: vec!["main".into(), "feature/topic".into(), "versão\"nova".into()],
    }];
    let expected=serde_json::to_vec(&json!({"projects":[{"project_id":PROJECT,"versions":["main","feature/topic","versão\"nova"]}]})).unwrap();
    let client = network_with_request_bound("http://127.0.0.1:1", 65536, expected.len());
    let encoded = encode_inventory(&projects, &client, &original).unwrap();
    assert_eq!(encoded, expected);
    let small = network_with_request_bound("http://127.0.0.1:1", 65536, expected.len() - 1);
    let failure = encode_inventory(&projects, &small, &original).unwrap_err();
    assert_eq!(failure.io_error_kind(), Some(io::ErrorKind::FileTooLarge));
    let empty = network_with_request_bound("http://127.0.0.1:1", 65536, b"{\"projects\":[]}".len());
    assert_eq!(
        encode_inventory(&[], &empty, &original).unwrap(),
        b"{\"projects\":[]}"
    );
    cancellation.cancel();
    assert_eq!(
        encode_inventory(&projects, &client, &original)
            .unwrap_err()
            .io_error_kind(),
        Some(io::ErrorKind::Interrupted)
    );
}
