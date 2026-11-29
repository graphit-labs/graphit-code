use aws_lc_rs::{
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use graphit_auth::{
    Principal, Service, ServicePurpose, ServiceUseError,
    broker::{JsonLimits, VerifierLimits},
    profile::{
        AiService, BrokerService, LocalCredentials, OidcTokens, ProfileCredentials, ProfileData,
        ProfileLimits, ProviderConfig, ProviderKind, S3Location, S3Source, Secret,
    },
    store::AuthPublicationEffect,
};
use graphit_core::{brand::Brand, file_lock::Cancellation, project_paths::InstallationPaths};
use graphit_daemon::{
    auth_startup::{DaemonAuth, StartupPolicy},
    broker_verifiers::{BrokerVerifierCache, BrokerVerifierCacheError},
};
use graphit_http::client::Limits as NetworkLimits;
use graphit_hub::{native::ContentLimits, policy::RequestContext};
use secrecy::SecretString;
use serde_json::json;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    task::{JoinHandle, JoinSet},
};

const RESOURCE: &str = "https://mcp.example/graphit";
fn request(cancel: &Cancellation, duration: Duration) -> RequestContext<'_> {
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
        Instant::now() + duration,
    )
    .unwrap()
}
fn network() -> NetworkLimits {
    NetworkLimits {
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
    }
}
fn cache(http: bool) -> BrokerVerifierCache {
    BrokerVerifierCache::new(
        network(),
        VerifierLimits {
            token_bytes: 8192,
            json: JsonLimits {
                bytes: 8192,
                nodes: 256,
                depth: 16,
                scalar_bytes: 2048,
                collection_entries: 32,
            },
            max_keys: 8,
            metadata_ttl: Duration::from_secs(300),
            key_ttl: Duration::from_secs(300),
            unknown_key_cooldown: Duration::from_millis(100),
        },
        http,
        None,
        &[],
    )
}

struct Fixture {
    auth: DaemonAuth,
    native: bool,
    _directory: tempfile::TempDir,
}
impl Fixture {
    fn new(native: bool, ctx: &RequestContext<'_>) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let paths = InstallationPaths::resolve(
            Brand::default(),
            directory.path(),
            None,
            Some(&directory.path().join("installation")),
        )
        .unwrap();
        let policy = StartupPolicy {
            profiles: ProfileLimits::default(),
            authority: Default::default(),
        };
        let auth = DaemonAuth::start(&paths, policy, ctx).unwrap();
        Self {
            auth,
            native,
            _directory: directory,
        }
    }
    fn owner(&self) -> Principal {
        self.auth.issuer().installation_principal()
    }
    fn service(&self, purpose: ServicePurpose) -> Service {
        self.auth.issuer().service(&self.owner(), purpose).unwrap()
    }
    /// Configure `provider` with an active profile holding `token`.
    fn publish(&self, provider: &str, endpoint: &str, resource: Option<&str>, token: &str) {
        let result = self
            .auth
            .issuer()
            .store()
            .mutate(|doc| {
                let service = BrokerService {
                    endpoint: endpoint.into(),
                    mcp_resource: resource.map(str::to_owned),
                    allow_anonymous: false,
                };
                let config = ProviderConfig {
                    kind: if self.native {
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
                        source: if self.native {
                            S3Source::BrokerScope
                        } else {
                            S3Source::LocalCredentials
                        },
                    },
                };
                if let Some(old) = doc.provider(provider) {
                    let now = old.updated_at() + 1;
                    doc.update_provider(provider, config, now)?;
                } else {
                    doc.add_provider(provider.into(), config, 1)?;
                }
                let now = doc.profile(provider).map_or(1, |p| p.updated_at() + 1);
                let data = ProfileData {
                    name: provider.into(),
                    provider: provider.into(),
                    username: "fixture-display".into(),
                    organization: None,
                    teams: vec![],
                    credentials: if self.native {
                        ProfileCredentials::Broker {
                            issuer: endpoint.into(),
                            subject: "fixture-sub".into(),
                            s3_disabled: true,
                            tokens: OidcTokens {
                                access_token: Secret::new(SecretString::from(token)),
                                refresh_token: None,
                                id_token: Secret::new(SecretString::from("historical")),
                                expires_at: Duration::from_secs(now_seconds() + 3600)
                                    .as_micros()
                                    .try_into()
                                    .unwrap(),
                            },
                        }
                    } else {
                        ProfileCredentials::Local(LocalCredentials {
                            anonymous: false,
                            mcp_key: Some(Secret::new(SecretString::from("local-fixture"))),
                            broker_key: Some(Secret::new(SecretString::from(token))),
                            embedding_api_key: None,
                            rerank_api_key: None,
                            s3: None,
                        })
                    },
                };
                doc.replace_profile_data(data, now)?;
                doc.activate(provider)
            })
            .unwrap();
        assert_eq!(result, AuthPublicationEffect::Applied);
    }
}
fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

struct Server {
    origin: String,
    key: Ed25519KeyPair,
    counts: Arc<Mutex<BTreeMap<String, usize>>>,
    task: JoinHandle<()>,
}
impl Server {
    async fn new() -> Self {
        let key = Ed25519KeyPair::from_pkcs8(
            Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
                .unwrap()
                .as_ref(),
        )
        .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let metadata = json!({"version":"1","issuer":origin,"authentication":{
            "type":"oidc","issuer":origin,"client_id":"graphit-cli", "scopes":["openid","profile"],
            "redirect_uri_path":"/callback", "audiences":["broker-api"],
            "access_token_audience":"broker-api","mcp_resources":[RESOURCE]}})
        .to_string();
        let discovery = json!({"issuer":origin,"authorization_endpoint":format!("{origin}/authorize"),
            "token_endpoint":format!("{origin}/token"),"jwks_uri":format!("{origin}/keys"),
            "userinfo_endpoint":format!("{origin}/userinfo"),
            "grant_types_supported":["authorization_code","refresh_token"],
            "code_challenge_methods_supported":["S256"],"token_endpoint_auth_methods_supported":["none"],
            "id_token_signing_alg_values_supported":["EdDSA"]}).to_string();
        let keys = json!({"keys":[{"kty":"OKP","crv":"Ed25519",
            "x":URL_SAFE_NO_PAD.encode(key.public_key().as_ref()),"kid":"actual","alg":"EdDSA",
            "use":"sig","key_ops":["verify"]}]})
        .to_string();
        let counts = Arc::new(Mutex::new(BTreeMap::new()));
        let counted = Arc::clone(&counts);
        let task = tokio::spawn(async move {
            let mut sockets = JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((mut socket, _)) = accepted else { break };
                        let counts = Arc::clone(&counted);
                        let metadata = metadata.clone(); let discovery = discovery.clone();
                        let keys = keys.clone();
                        sockets.spawn(async move {
                            let mut input = Vec::new(); let mut buffer = [0; 1024];
                            while !input.windows(4).any(|b| b == b"\r\n\r\n") {
                                let Ok(n) = socket.read(&mut buffer).await else { return };
                                if n == 0 || input.len() + n > 16384 { return }
                                input.extend_from_slice(&buffer[..n]);
                            }
                            let request = std::str::from_utf8(&input).unwrap();
                            let path = request.split_whitespace().nth(1).unwrap();
                            *counts.lock().unwrap().entry(path.to_owned()).or_default() += 1;
                            let (status, body) = match path {
                                "/.well-known/graphit-broker" => (200, metadata),
                                "/.well-known/openid-configuration" => (200, discovery),
                                "/keys" => (200, keys),
                                _ => (503, "{}".into()),
                            };
                            let response = format!("HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{body}", body.len());
                            let _ = socket.write_all(response.as_bytes()).await;
                        });
                    }
                    _ = sockets.join_next(), if !sockets.is_empty() => {}
                }
            }
        });
        Self {
            origin,
            key,
            counts,
            task,
        }
    }
    fn token(&self, resource: bool) -> String {
        let header =
            URL_SAFE_NO_PAD.encode(json!({"alg":"EdDSA","kid":"actual","typ":"JWT"}).to_string());
        let claims = json!({"iss":self.origin,"sub":"fixture-sub", "aud":if resource {
            json!(["broker-api",RESOURCE]) } else { json!(["broker-api"]) },
            "client_id":"graphit-cli","jti":"native-cache-test","token_use":"access",
            "iat":now_seconds().saturating_sub(1),"exp":now_seconds()+3600});
        let message = format!("{header}.{}", URL_SAFE_NO_PAD.encode(claims.to_string()));
        format!(
            "{message}.{}",
            URL_SAFE_NO_PAD.encode(self.key.sign(message.as_bytes()).as_ref())
        )
    }
    fn count(&self, path: &str) -> usize {
        self.counts.lock().unwrap().get(path).copied().unwrap_or(0)
    }
    async fn shutdown(self) {
        self.task.abort();
        assert!(self.task.await.unwrap_err().is_cancelled());
    }
}

#[tokio::test]
async fn presence_and_inventory_share_real_native_verifier_and_warm_keys() {
    let server = Server::new().await;
    let cancel = Cancellation::default();
    let ctx = request(&cancel, Duration::from_secs(30));
    let f = Fixture::new(true, &ctx);
    let raw = server.token(false);
    f.publish("a", &server.origin, None, &raw);
    let presence = f.service(ServicePurpose::PresenceRead);
    let inventory = f.service(ServicePurpose::InventoryRead);
    assert_eq!(presence.credential(), Some(raw.as_str()));
    assert_eq!(inventory.credential(), Some(raw.as_str()));
    let cache = cache(true);
    let a = cache.get(&presence).unwrap();
    let b = cache.get(&inventory).unwrap();
    assert!(Arc::ptr_eq(&a, &b));
    let issuer = f.auth.issuer();
    issuer
        .authenticate_native(&f.owner(), &a, &ctx)
        .await
        .unwrap();
    let warm = cache.get(&f.service(ServicePurpose::PresenceRead)).unwrap();
    assert!(Arc::ptr_eq(&a, &warm));
    issuer
        .authenticate_native(&f.owner(), &warm, &ctx)
        .await
        .unwrap();
    assert_eq!(server.count("/.well-known/graphit-broker"), 1);
    assert_eq!(server.count("/.well-known/openid-configuration"), 1);
    assert_eq!(server.count("/keys"), 1);
    assert_eq!(server.count("/userinfo"), 0);
    assert_eq!(server.count("/token"), 0);
    server.shutdown().await;
}

#[tokio::test]
async fn provider_revision_and_resource_replace_the_verifier_per_provider() {
    let server = Server::new().await;
    let cancel = Cancellation::default();
    let ctx = request(&cancel, Duration::from_secs(30));
    let f = Fixture::new(true, &ctx);
    let cache = cache(true);
    f.publish("a", &server.origin, None, &server.token(false));
    let mut old = cache
        .get(&f.service(ServicePurpose::InventoryRead))
        .unwrap();
    for (resource, raw) in [
        (None, server.token(false)),
        (Some(RESOURCE), server.token(true)),
    ] {
        f.publish("a", &server.origin, resource, &raw);
        // A verifier of the previous provider revision no longer authenticates.
        assert!(
            f.auth
                .issuer()
                .authenticate_native(&f.owner(), &old, &ctx)
                .await
                .is_err()
        );
        let new = cache
            .get(&f.service(ServicePurpose::InventoryRead))
            .unwrap();
        assert!(!Arc::ptr_eq(&old, &new));
        f.auth
            .issuer()
            .authenticate_native(&f.owner(), &new, &ctx)
            .await
            .unwrap();
        let weak = Arc::downgrade(&old);
        drop(old);
        assert!(weak.upgrade().is_none());
        old = new;
    }
    f.publish("b", &server.origin, Some(RESOURCE), &server.token(true));
    let other_provider = cache
        .get(&f.service(ServicePurpose::InventoryRead))
        .unwrap();
    assert!(!Arc::ptr_eq(&old, &other_provider));
    f.auth
        .issuer()
        .authenticate_native(&f.owner(), &other_provider, &ctx)
        .await
        .unwrap();
    server.shutdown().await;
}

#[test]
fn explicit_network_policy_is_checked_and_verifiers_are_reused() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel, Duration::from_secs(30));
    let endpoint = "http://127.0.0.1:9";
    let f = Fixture::new(true, &ctx);
    f.publish("a", endpoint, None, "invalid");
    let service = f.service(ServicePurpose::PresenceRead);
    assert!(matches!(
        cache(false).get(&service),
        Err(BrokerVerifierCacheError::Broker(_))
    ));
    let cache = cache(true);
    let verifier = cache.get(&service).unwrap();
    assert!(Arc::ptr_eq(
        &verifier,
        &cache.get(&f.service(ServicePurpose::PresenceRead)).unwrap()
    ));
}

#[tokio::test]
async fn opaque_broker_key_service_reuses_discovery_and_never_becomes_native() {
    let cancel = Cancellation::default();
    let ctx = request(&cancel, Duration::from_secs(30));
    let endpoint = "http://127.0.0.1:9";
    let f = Fixture::new(false, &ctx);
    f.publish("a", endpoint, None, "opaque-key");
    let service = f.service(ServicePurpose::PresenceRead);
    let discovery = cache(true);
    let metadata_owner = discovery.get(&service).unwrap();
    assert!(Arc::ptr_eq(
        &metadata_owner,
        &discovery.get(&service).unwrap()
    ));
    assert_eq!(service.credential(), Some("opaque-key"));
    assert!(matches!(
        f.auth
            .issuer()
            .authenticate_native(&f.owner(), &metadata_owner, &ctx)
            .await,
        Err(ServiceUseError::WrongMode)
    ));
}
