//! A published release resolved from a fake provider: a Broker that issues storage credentials
//! and an S3 endpoint that serves only the provider's catalogue entry.
use super::*;
use axum::{
    Json, Router,
    extract::{Path as UrlPath, State},
    http::{HeaderMap, StatusCode, header},
    response::IntoResponse,
    routing::{get, post},
};
use graphit_auth::{
    Permission,
    profile::{
        AiService, BrokerDeviceMetadata, BrokerDeviceProfileData, BrokerDeviceTokens,
        BrokerService, ProviderConfig, ProviderKind, S3Location, S3Source, Secret,
    },
};
use graphit_core::{brand::Brand, file_lock::Cancellation, module_settings::Module};
use graphit_hub::{
    NativeBinding,
    remote_metadata::{ManifestInput, VersionInput},
};
use secrecy::SecretString;
use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const PREFIX: &str = "tenant/hub";
const HASH: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[derive(Default)]
struct Catalogue {
    origin: String,
    objects: Mutex<BTreeMap<String, Vec<u8>>>,
    reads: Mutex<Vec<String>>,
}

async fn credentials(State(state): State<Arc<Catalogue>>) -> impl IntoResponse {
    let expires =
        chrono::DateTime::<chrono::Utc>::from(SystemTime::now() + Duration::from_secs(600));
    Json(serde_json::json!({
        "access_key_id": "fake-key", "secret_access_key": "fake-secret", "session_token": "fake-session",
        "expires_at": expires.to_rfc3339(), "bucket": "hub", "region": "us-east-1",
        "endpoint": state.origin, "prefix": format!("{PREFIX}/"), "conditional_delete": true,
        "copy_if_not_exists": false, "revision": 1
    }))
}

async fn object(
    State(state): State<Arc<Catalogue>>,
    UrlPath(key): UrlPath<String>,
) -> impl IntoResponse {
    state.reads.lock().unwrap().push(key.clone());
    let Some(key) = key.strip_prefix("hub/") else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match state.objects.lock().unwrap().get(key) {
        Some(bytes) => {
            let mut headers = HeaderMap::new();
            headers.insert(header::ETAG, "\"catalogue\"".parse().unwrap());
            headers.insert(
                header::LAST_MODIFIED,
                "Tue, 01 Dec 2026 00:00:00 GMT".parse().unwrap(),
            );
            (headers, bytes.clone()).into_response()
        }
        None => (
            StatusCode::NOT_FOUND,
            "<?xml version=\"1.0\"?><Error><Code>NoSuchKey</Code></Error>",
        )
            .into_response(),
    }
}

#[tokio::test]
async fn published_live_context_resolves_from_the_provider_catalogue() {
    let fixture = crate::source_server::test_fixture::fixture(
        &[
            Permission::Read(Module::Ast),
            Permission::Read(Module::Knowledge),
        ],
        Brand::default(),
        NativeBinding::KiroV3,
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let catalogue = Arc::new(Catalogue {
        origin: origin.clone(),
        ..Catalogue::default()
    });
    let router = Router::new()
        .route("/v1/s3/credentials", post(credentials))
        .route("/{*key}", get(object))
        .with_state(Arc::clone(&catalogue));
    let serving = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    // The user's own Broker login on provider "company".
    let issuer = fixture.auth.issuer();
    issuer
        .store()
        .mutate(|doc| {
            doc.add_provider(
                "company".into(),
                ProviderConfig {
                    kind: ProviderKind::Broker(BrokerService {
                        endpoint: origin.clone(),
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
            )?;
            doc.replace_broker_device_profile(
                BrokerDeviceProfileData {
                    service_credential: false,
                    name: "company-user".into(),
                    provider: "company".into(),
                    issuer: origin.clone(),
                    subject: "user".into(),
                    tokens: BrokerDeviceTokens {
                        access_token: Secret::new(SecretString::from("header.claims.signature")),
                        expires_at: (SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .unwrap()
                            .as_secs()
                            + 3600) as i64,
                    },
                    s3_disabled: false,
                    metadata: BrokerDeviceMetadata::default(),
                },
                1,
            )?;
            doc.activate("company-user")
        })
        .unwrap();

    let policy = fixture.server.policy();
    let registry = &policy.registry;
    let projection = registry.limits().projection();
    let before = std::fs::read(registry.path()).ok();
    let cancel = Cancellation::default();
    let original = RequestContext::new(
        policy.content,
        &cancel,
        Instant::now() + Duration::from_secs(30),
    )
    .unwrap();
    let caller = issuer.authenticate_runtime(&fixture.raw).unwrap();
    let limits = crate::native_publication::metadata_limits(policy.content, projection);
    let producer = fixture.projects[0].1;
    let id = ArtifactId::new("payments/docs", projection).unwrap();
    let version = ConcreteVersion::new("2026.11.1", projection).unwrap();
    let manifest = RemoteArtifactManifest::encode(
        &ManifestInput {
            producer,
            artifact_type: ArtifactType::Knowledge,
            id: id.as_str(),
            name: "Payments docs",
            description: None,
            tags: &[],
            author: None,
            latest: Some(version.as_str()),
            versions: &[VersionInput {
                version: version.as_str(),
                hash: HASH,
            }],
            dependencies: &[],
        },
        limits,
        &original,
    )
    .unwrap();
    let key = format!(
        "{PREFIX}/{}",
        registry_key(producer, ArtifactType::Knowledge, &id).unwrap()
    );
    catalogue
        .objects
        .lock()
        .unwrap()
        .insert(key.clone(), manifest);

    // A Live selection names the provider and the producing project.
    let wire = crate::knowledge_live::ArtifactSelection {
        source: "published".into(),
        project_id: Some(producer.to_string()),
        instance_id: Some("company".into()),
        project_kind: None,
        artifact_type: "knowledge".into(),
        id: id.as_str().into(),
        version: version.as_str().into(),
    };
    let published = Published::from_selection(&wire).unwrap();
    let select = |version: ConcreteVersion, published: Option<Published>| {
        let (caller, original, id) = (&caller, &original, &id);
        async move {
            Selection::select(
                caller,
                ArtifactType::Knowledge,
                original,
                registry,
                id,
                &version,
                published.as_ref(),
                issuer,
                &reqwest::Client::builder().no_proxy().build().unwrap(),
                true,
                limits,
            )
            .await
            .map(|selection| selection.map(|s| (s.record().clone(), s.source().clone())))
        }
    };

    // Not installed: without `published` there is nothing to read.
    assert!(select(version.clone(), None).await.unwrap().is_none());
    // Published: resolved from the catalogue, bound to the provider and the release digest.
    let (record, source) = select(version.clone(), Some(published.clone()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.provider_name(), "company");
    assert_eq!(hex::encode(record.root_digest()), HASH);
    assert!(crate::live_agent_catalog::names(&wire, &source));
    assert!(
        catalogue
            .reads
            .lock()
            .unwrap()
            .contains(&format!("hub/{key}"))
    );
    // A version the catalogue does not list, or another provider, is never read.
    let missing = ConcreteVersion::new("2026.12.1", projection).unwrap();
    assert!(select(missing, Some(published.clone())).await.is_err());
    let elsewhere = Published {
        provider: "other".into(),
        ..published
    };
    assert!(select(version, Some(elsewhere)).await.is_err());
    // Nothing was installed.
    assert_eq!(std::fs::read(registry.path()).ok(), before);
    serving.abort();
    fixture.server.shutdown().await.unwrap();
}

#[test]
fn live_selections_name_a_published_release_only_with_provider_and_producer() {
    let producer: ProjectId = "01KSH1CRFFG8Z74B5ZS78WW808".parse().unwrap();
    let wire = |source: &str, provider: Option<&str>, project: Option<&str>| {
        crate::knowledge_live::ArtifactSelection {
            source: source.into(),
            project_id: project.map(str::to_owned),
            instance_id: provider.map(str::to_owned),
            project_kind: None,
            artifact_type: "ast".into(),
            id: "payments/code".into(),
            version: "1.0.0".into(),
        }
    };
    let producer_text = producer.to_string();
    assert_eq!(
        Published::from_selection(&wire("published", Some("company"), Some(&producer_text))),
        Some(Published {
            provider: "company".into(),
            producer
        })
    );
    for invalid in [
        wire("hub", Some("company"), Some(&producer_text)),
        wire("published", None, Some(&producer_text)),
        wire("published", Some("company"), None),
        wire("published", Some("company"), Some("not-a-project")),
        wire("published", Some(" company"), Some(&producer_text)),
    ] {
        assert!(Published::from_selection(&invalid).is_none());
    }
}
