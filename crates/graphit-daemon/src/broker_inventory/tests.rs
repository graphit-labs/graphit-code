use super::*;
use serde_json::{Value, json};

const INSTANCE: &str = "fixture-installation";
const PROJECT: &str = "01M1YEAE1WYMWG9KJKV1XQC4T4";
fn valid_wire() -> Value {
    json!({"instance_id":INSTANCE,"projects":[{"project_id":PROJECT,"versions":["main","feature/topic","versão"]}],"created_at":1234567,"updated_at":0})
}
fn decode(value: &Value) -> Result<OwnInventory, ()> {
    decode_inventory(
        &serde_json::to_vec(value).unwrap(),
        &InstallationId::new(INSTANCE).unwrap(),
    )
}
#[test]
fn broker_inventory_decodes_exact_labels_microseconds_and_empty() {
    let wire = valid_wire();
    let result = decode(&wire).unwrap();
    assert_eq!(result.instance_id.as_str(), INSTANCE);
    assert_eq!(result.projects[0].project_id.to_string(), PROJECT);
    assert_eq!(
        result.projects[0].versions,
        ["main", "feature/topic", "versão"]
    );
    assert_eq!((result.created_at, result.updated_at), (1234567, 0));
    let mut empty = wire;
    empty["projects"] = json!([]);
    assert!(decode(&empty).unwrap().projects.is_empty());
}
#[test]
fn broker_inventory_rejects_invalid_wire_without_normalizing() {
    let mut cases = Vec::new();
    for id in [
        " fixture-installation",
        "fixture-installation ",
        "other",
        "",
        "bad/id",
    ] {
        let mut v = valid_wire();
        v["instance_id"] = json!(id);
        cases.push(v);
    }
    for id in [
        "00000000000000000000000000",
        "01m1yeae1wymwg9kjkv1xqc4t4",
        "bad",
    ] {
        let mut v = valid_wire();
        v["projects"][0]["project_id"] = json!(id);
        cases.push(v);
    }
    for labels in [
        json!([]),
        json!([""]),
        json!([" main"]),
        json!(["main "]),
        json!(["line\nfeed"]),
        json!(["main", "main"]),
        json!([null]),
    ] {
        let mut v = valid_wire();
        v["projects"][0]["versions"] = labels;
        cases.push(v);
    }
    let mut duplicate = valid_wire();
    duplicate["projects"] = json!([
        duplicate["projects"][0].clone(),
        duplicate["projects"][0].clone()
    ]);
    cases.push(duplicate);
    for field in ["created_at", "updated_at"] {
        for timestamp in [
            json!(-1),
            json!(1.5),
            json!("123"),
            json!(null),
            json!(u64::MAX),
        ] {
            let mut v = valid_wire();
            v[field] = timestamp;
            cases.push(v);
        }
    }
    for field in ["instance_id", "projects", "created_at", "updated_at"] {
        let mut v = valid_wire();
        v.as_object_mut().unwrap().remove(field);
        cases.push(v);
    }
    let mut v = valid_wire();
    v["owner"] = json!("private");
    cases.push(v);
    let mut v = valid_wire();
    v["projects"][0]["extra"] = json!(true);
    cases.push(v);
    for (index, v) in cases.iter().enumerate() {
        assert!(decode(v).is_err(), "case {index}");
    }
    let raw = serde_json::to_string(&valid_wire()).unwrap();
    let duplicate = raw.replacen("{", "{\"instance_id\":\"fixture-installation\",", 1);
    for bytes in [duplicate, format!("{raw} {{}}"), format!("{raw} trailing")] {
        assert!(
            decode_inventory(bytes.as_bytes(), &InstallationId::new(INSTANCE).unwrap()).is_err()
        );
    }
}
#[test]
fn broker_inventory_remote_codes_are_closed_and_status_bound() {
    let pairs = [
        (401, "unauthenticated"),
        (403, "forbidden"),
        (400, "invalid_inventory"),
        (409, "owner_conflict"),
        (404, "not_found"),
        (503, "authentication_unavailable"),
        (503, "authorization_unavailable"),
        (503, "invalid_policy"),
        (503, "inventory_unavailable"),
        (503, "closed"),
        (503, "outcome_uncertain"),
        (504, "deadline"),
        (405, "method_not_allowed"),
    ];
    for (status, code) in pairs {
        let bytes = serde_json::to_vec(&json!({"error":{"code":code}})).unwrap();
        assert!(decode_remote(&bytes, status).is_ok());
        assert!(decode_remote(&bytes, 200).is_err());
    }
    for wire in [
        r#"{"error":{"code":"unknown"}}"#,
        r#"{"error":{"code":"not_found","detail":"private"}}"#,
        r#"{"error":{"code":"not_found"},"extra":true}"#,
        r#"{"error":{"code":"not_found","code":"not_found"}}"#,
        r#"{"error":{"code":"not_found"}} {}"#,
    ] {
        assert!(decode_remote(wire.as_bytes(), 404).is_err());
    }
}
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
        read_own_inventory(&client, &auth, &owner, &original).await,
        Err(OwnInventoryReadFailure::Admission {
            source: InventoryAdmissionFailure::Auth(ServiceUseError::NeedsRefresh),
            effect: NetworkEffect::NotSent,
        })
    ));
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
fn remote_failure(
    result: Result<OwnInventory, OwnInventoryReadFailure>,
    status: u16,
    code: InventoryRemoteCode,
) {
    match result {
        Err(OwnInventoryReadFailure::Remote {
            status: actual,
            code: actual_code,
            effect,
        }) => {
            assert_eq!(actual, status);
            assert_eq!(actual_code, code);
            assert_eq!(effect, NetworkEffect::MayHaveApplied)
        }
        _ => panic!("expected finite Broker failure"),
    }
}

/// The Broker inventory endpoint as graphit-code sees it: one document per instance,
/// read with GET and replaced with PUT. `failure` makes both answer with a remote error.
#[derive(Default)]
struct FakeInventory {
    document: Option<Value>,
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
        response::{IntoResponse, Response},
        routing::get,
    };
    type Shared = Arc<StdMutex<FakeInventory>>;
    /// The remote error the fake answers with, if any.
    fn refused(state: &Shared, headers: &HeaderMap, key: &str) -> Option<Response> {
        let failure = state.lock().unwrap().failure;
        let bearer = headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok());
        let failure = failure
            .or((bearer != Some(&format!("Bearer {key}"))).then_some((401, "unauthenticated")));
        failure.map(|(status, code)| {
            (
                StatusCode::from_u16(status).unwrap(),
                [(header::WWW_AUTHENTICATE, "Bearer")],
                Json(json!({"error":{"code":code}})),
            )
                .into_response()
        })
    }
    let state: Shared = Arc::default();
    let path = format!("/v1/instances/{}/inventory", id.as_str());
    let instance = id.as_str().to_owned();
    let router = Router::new()
        .route(
            &path,
            get(move |State(state): State<Shared>, headers: HeaderMap| async move {
                if let Some(response) = refused(&state, &headers, key) {
                    return response;
                }
                match state.lock().unwrap().document.clone() {
                    Some(document) => Json(document).into_response(),
                    None => (
                        StatusCode::NOT_FOUND,
                        Json(json!({"error":{"code":"not_found"}})),
                    )
                        .into_response(),
                }
            })
            .put(
                move |State(state): State<Shared>, headers: HeaderMap, Json(body): Json<Value>| async move {
                    if let Some(response) = refused(&state, &headers, key) {
                        return response;
                    }
                    let mut state = state.lock().unwrap();
                    let document = json!({"instance_id":instance,"projects":body["projects"],"created_at":1,"updated_at":2});
                    let (status, change) = match &state.document {
                        None => (StatusCode::CREATED, "created"),
                        Some(previous) if *previous == document => (StatusCode::OK, "unchanged"),
                        Some(_) => (StatusCode::OK, "updated"),
                    };
                    state.document = Some(document);
                    (
                        status,
                        Json(json!({"instance_id":instance,"change":change,"created_at":1,"updated_at":2})),
                    )
                        .into_response()
                },
            ),
        )
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (endpoint, state)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_inventory_reads_publishes_and_maps_remote_failures_through_a_fake_broker() {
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

    remote_failure(
        read_own_inventory(&client, &auth, &caller, &original).await,
        404,
        InventoryRemoteCode::NotFound,
    );
    let published = publish_maintained_inventory(&client, &auth, &caller, &original, 65536)
        .await
        .unwrap();
    assert_eq!(published.instance_id, id);
    assert_eq!(published.change, OwnInventoryChange::Created);
    let again = publish_maintained_inventory(&client, &auth, &caller, &original, 65536)
        .await
        .unwrap();
    assert_eq!(again.change, OwnInventoryChange::Unchanged);
    let snapshot = read_own_inventory(&client, &auth, &caller, &original)
        .await
        .unwrap();
    assert_eq!(snapshot.instance_id, id);
    assert!(snapshot.projects.is_empty());
    assert_eq!((snapshot.created_at, snapshot.updated_at), (1, 2));

    let small = network(&endpoint, 1);
    assert!(matches!(
        read_own_inventory(&small, &auth, &caller, &original).await,
        Err(OwnInventoryReadFailure::Network {
            source: NetworkError::Limit,
            effect: NetworkEffect::MayHaveApplied
        })
    ));
    for (status, wire, code) in [
        (403, "forbidden", InventoryRemoteCode::Forbidden),
        (401, "unauthenticated", InventoryRemoteCode::Unauthenticated),
        (409, "owner_conflict", InventoryRemoteCode::OwnerConflict),
    ] {
        broker.lock().unwrap().failure = Some((status, wire));
        remote_failure(
            read_own_inventory(&client, &auth, &caller, &original).await,
            status,
            code,
        );
    }
    broker.lock().unwrap().failure = Some((403, "forbidden"));
    assert!(matches!(
        publish_maintained_inventory(&client, &auth, &caller, &original, 65536).await,
        Err(OwnInventoryPublicationFailure::Remote {
            status: 403,
            code: InventoryPublicationRemoteCode::Forbidden,
            effect: NetworkEffect::MayHaveApplied,
        })
    ));
    broker.lock().unwrap().failure = None;
    profile(&auth, &endpoint, "another-key", "fixture", "access");
    remote_failure(
        read_own_inventory(&client, &auth, &caller, &original).await,
        401,
        InventoryRemoteCode::Unauthenticated,
    );
    cancel.cancel();
    assert!(matches!(
        read_own_inventory(&client, &auth, &caller, &original).await,
        Err(OwnInventoryReadFailure::Admission {
            source: InventoryAdmissionFailure::Scope(ref error),
            effect: NetworkEffect::NotSent,
        }) if error.kind() == io::ErrorKind::Interrupted
    ));
}

#[test]
fn broker_inventory_publication_rejects_status_shape_and_timestamp_mismatches() {
    let id = InstallationId::new(INSTANCE).unwrap();
    let valid =
        json!({"instance_id":INSTANCE,"change":"created","created_at":1234567,"updated_at":0});
    for (status, change) in [(201, "created"), (200, "updated"), (200, "unchanged")] {
        let mut wire = valid.clone();
        wire["change"] = json!(change);
        assert!(decode_publication(&serde_json::to_vec(&wire).unwrap(), &id, status).is_ok());
        assert!(
            decode_publication(
                &serde_json::to_vec(&wire).unwrap(),
                &id,
                if status == 201 { 200 } else { 201 }
            )
            .is_err()
        );
    }
    let mut cases = Vec::new();
    for value in [
        json!("other"),
        json!(" fixture-installation"),
        json!("fixture-installation "),
        json!(""),
    ] {
        let mut wire = valid.clone();
        wire["instance_id"] = value;
        cases.push(wire);
    }
    for field in ["created_at", "updated_at"] {
        for value in [
            json!(-1),
            json!(1.5),
            json!("1"),
            Value::Null,
            json!(18446744073709551615u64),
        ] {
            let mut wire = valid.clone();
            wire[field] = value;
            cases.push(wire);
        }
    }
    for field in ["instance_id", "change", "created_at", "updated_at"] {
        let mut wire = valid.clone();
        wire.as_object_mut().unwrap().remove(field);
        cases.push(wire);
    }
    for change in ["unknown", "Created", ""] {
        let mut wire = valid.clone();
        wire["change"] = json!(change);
        cases.push(wire);
    }
    let mut extra = valid.clone();
    extra["projects"] = json!([]);
    cases.push(extra);
    for (index, wire) in cases.iter().enumerate() {
        assert!(
            decode_publication(&serde_json::to_vec(wire).unwrap(), &id, 201).is_err(),
            "invalid case {index}"
        );
    }
    for raw in [
        r#"{"instance_id":"fixture-installation","change":"created","change":"created","created_at":1,"updated_at":1}"#,
        r#"{"instance_id":"fixture-installation","change":"created","created_at":1,"updated_at":1} {}"#,
    ] {
        assert!(decode_publication(raw.as_bytes(), &id, 201).is_err());
    }
}
#[test]
fn broker_inventory_publication_codes_are_finite_and_match_put_status() {
    for (status, code) in [
        (400, "invalid_json"),
        (400, "invalid_inventory"),
        (400, "body_too_large"),
        (401, "unauthenticated"),
        (403, "forbidden"),
        (409, "owner_conflict"),
        (404, "not_found"),
        (503, "authentication_unavailable"),
        (503, "authorization_unavailable"),
        (503, "invalid_policy"),
        (503, "registration_unavailable"),
        (503, "closed"),
        (503, "outcome_uncertain"),
        (504, "deadline"),
        (405, "method_not_allowed"),
    ] {
        let wire = serde_json::to_vec(&json!({"error":{"code":code}})).unwrap();
        assert!(decode_publication_remote(&wire, status).is_ok());
        assert!(decode_publication_remote(&wire, 200).is_err());
    }
    for raw in [
        r#"{"error":{"code":"inventory_unavailable"}}"#,
        r#"{"error":{"code":"unknown"}}"#,
        r#"{"error":{"code":"forbidden","private":"data"}}"#,
        r#"{"error":{"code":"forbidden","code":"forbidden"}}"#,
        r#"{"error":{"code":"forbidden"}} {}"#,
    ] {
        assert!(decode_publication_remote(raw.as_bytes(), 503).is_err());
    }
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
