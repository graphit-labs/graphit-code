//! OAuth discovery for web MCP clients (MCP authorization, RFC 9728).
//!
//! When a Broker provider names the public MCP resource, `/mcp` callers that are not native
//! (no `x-graphit-auth-origin` header) must present a Broker access token issued for that
//! resource. Without one they get `401` with a `WWW-Authenticate` challenge that points to
//! the protected resource metadata, which names the Broker as the authorization server.
//!
//! The resource follows the installation's Broker: [`WebAccessSlot`] holds the current one and
//! the daemon replaces it when the provider changes, so tokens of a replaced Broker get `401`
//! from then on and the metadata names the new Broker.
use axum::{
    Json,
    extract::{Request, State},
    http::{HeaderValue, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use graphit_auth::broker::{
    BrokerRequestContext, BrokerVerifier, project_access::BrokerProjectAccess,
};
use graphit_core::file_lock::Cancellation;
use graphit_hub::{native::ContentLimits, policy::RequestContext};
use serde_json::{Value, json};
use std::{
    io,
    sync::{Arc, PoisonError, RwLock},
    time::{Duration, Instant},
};

const WELL_KNOWN: &str = "/.well-known/oauth-protected-resource";
/// Scopes the Broker grants to dynamically registered clients.
const SCOPES: [&str; 4] = ["openid", "profile", "email", "offline_access"];

#[derive(Clone)]
pub(crate) struct McpOAuth(Arc<Inner>);
struct Inner {
    resource: String,
    metadata: Value,
    metadata_path: String,
    challenge: HeaderValue,
    invalid: HeaderValue,
    verifier: Arc<BrokerVerifier>,
    /// The Broker provider name and its project-access backend: tool calls admit each
    /// project through the same Broker decision the web UI uses.
    provider: String,
    backend: Arc<BrokerProjectAccess>,
    content: ContentLimits,
    timeout: Duration,
}

/// The verified Broker user of one web MCP request, set by [`guard`], with the Broker
/// resource that verified it.
#[derive(Clone)]
pub(crate) struct BrokerCaller {
    pub identity: graphit_auth::BrokerIdentity,
    pub oauth: McpOAuth,
}

/// The web access of the installation's current Broker: the public MCP resource and the
/// Knowledge conversation clients. Empty without a Broker.
#[derive(Clone, Default)]
pub(crate) struct WebAccess {
    pub mcp_oauth: Option<McpOAuth>,
    pub conversations: Option<Arc<crate::knowledge_conversation::ConversationAccess>>,
}

/// Where the daemon publishes the current [`WebAccess`]; each request reads it once.
#[derive(Clone)]
pub(crate) struct WebAccessSlot {
    current: Arc<RwLock<WebAccess>>,
    content: ContentLimits,
    timeout: Duration,
}
impl WebAccessSlot {
    pub(crate) fn new(content: ContentLimits, timeout: Duration) -> Self {
        Self {
            current: Arc::default(),
            content,
            timeout,
        }
    }
    pub(crate) fn current(&self) -> WebAccess {
        self.current
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
    /// The MCP resource `resource` of the Broker at `issuer`, with this server's limits.
    pub(crate) fn oauth(
        &self,
        resource: &str,
        issuer: &str,
        verifier: Arc<BrokerVerifier>,
        provider: &str,
        backend: Arc<BrokerProjectAccess>,
    ) -> io::Result<McpOAuth> {
        McpOAuth::new(
            resource,
            issuer,
            verifier,
            provider,
            backend,
            self.content,
            self.timeout,
        )
    }
    /// Replace the current web access; callers of the previous one are refused from now on.
    pub(crate) fn publish(&self, access: WebAccess) -> io::Result<()> {
        if let Some(conversations) = &access.conversations {
            let providers = &conversations.providers;
            if providers.is_empty()
                || providers.iter().enumerate().any(|(i, (name, _))| {
                    name.is_empty() || providers[..i].iter().any(|(previous, _)| previous == name)
                })
            {
                return Err(io::ErrorKind::InvalidInput.into());
            }
        }
        *self.current.write().unwrap_or_else(PoisonError::into_inner) = access;
        Ok(())
    }
}

impl McpOAuth {
    /// `resource` is the public MCP URL (`https://graphit.example.com/mcp`); `issuer` is the
    /// Broker endpoint whose tokens the verifier accepts for that resource.
    pub(crate) fn new(
        resource: &str,
        issuer: &str,
        verifier: Arc<BrokerVerifier>,
        provider: &str,
        backend: Arc<BrokerProjectAccess>,
        content: ContentLimits,
        timeout: Duration,
    ) -> io::Result<Self> {
        let url = url::Url::parse(resource).map_err(|_| invalid("MCP resource URL"))?;
        if !matches!(url.scheme(), "https" | "http")
            || url.host_str().is_none()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(invalid("MCP resource URL"));
        }
        let path = url.path().trim_end_matches('/');
        let metadata_path = format!("{WELL_KNOWN}{path}");
        let metadata_url = format!("{}{metadata_path}", url.origin().ascii_serialization());
        let challenge = |error: &str| {
            HeaderValue::from_str(&format!(
                "Bearer {error}resource_metadata=\"{metadata_url}\", scope=\"{}\"",
                SCOPES.join(" ")
            ))
            .map_err(|_| invalid("MCP resource URL"))
        };
        Ok(Self(Arc::new(Inner {
            resource: resource.to_owned(),
            metadata: json!({
                "resource": resource,
                "authorization_servers": [issuer.trim_end_matches('/')],
                "bearer_methods_supported": ["header"],
                "scopes_supported": SCOPES,
            }),
            metadata_path,
            challenge: challenge("")?,
            invalid: challenge("error=\"invalid_token\", ")?,
            verifier,
            provider: provider.to_owned(),
            backend,
            content,
            timeout,
        })))
    }

    /// The incoming Broker principal for a verified caller, with this provider's web rights.
    pub(crate) fn principal(
        &self,
        issuer: &graphit_auth::RoleIssuer,
        caller: &BrokerCaller,
    ) -> Result<graphit_auth::Principal, graphit_auth::AuthError> {
        issuer.incoming_principal(caller.identity.clone(), &self.0.verifier, &self.0.provider)
    }

    pub(crate) fn backend(&self) -> &BrokerProjectAccess {
        &self.0.backend
    }

    pub(crate) fn resource(&self) -> &str {
        &self.0.resource
    }

    /// Protected resource metadata, served at the path-specific and the root well-known URL.
    fn metadata(&self, request: &Request) -> Option<Response> {
        let path = request.uri().path();
        (request.method() == Method::GET && (path == WELL_KNOWN || path == self.0.metadata_path))
            .then(|| Json(self.0.metadata.clone()).into_response())
    }

    fn reject(&self, invalid_token: bool) -> Response {
        let challenge = if invalid_token {
            &self.0.invalid
        } else {
            &self.0.challenge
        };
        let mut response = (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":{"code":"authentication_required","message":"Broker sign-in required"}})),
        )
            .into_response();
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, challenge.clone());
        response
    }

    async fn verified(&self, raw: &str) -> Option<graphit_auth::BrokerIdentity> {
        if raw.len() > self.0.content.max_scalar_bytes {
            return None;
        }
        let cancel = Cancellation::default();
        let original =
            RequestContext::new(self.0.content, &cancel, Instant::now() + self.0.timeout).ok()?;
        self.0
            .verifier
            .verify(raw, BrokerRequestContext::new(original.snapshot()))
            .await
            .ok()
    }
}

/// `host` and `host:port` of each URL, for the MCP transport's Host check.
pub(super) fn public_hosts<'a>(urls: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut hosts = Vec::new();
    for url in urls.filter_map(|url| url::Url::parse(url).ok()) {
        let Some(host) = url.host_str() else { continue };
        hosts.push(host.trim_matches(['[', ']']).to_owned());
        if let Some(port) = url.port() {
            hosts.push(format!("{host}:{port}"));
        }
    }
    hosts
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, format!("invalid {what}"))
}

/// Admits native callers unchanged and web callers with a valid Broker token for the current
/// Broker's resource, and serves that resource's metadata. Without a Broker resource it
/// passes every request on.
pub(super) async fn guard(
    State(slot): State<WebAccessSlot>,
    mut request: Request,
    next: Next,
) -> Response {
    let Some(oauth) = slot.current().mcp_oauth else {
        return next.run(request).await;
    };
    if let Some(metadata) = oauth.metadata(&request) {
        return metadata;
    }
    let path = request.uri().path();
    if !(path == "/mcp" || path.starts_with("/mcp/"))
        || request.headers().contains_key("x-graphit-auth-origin")
    {
        return next.run(request).await;
    }
    let Some(raw) = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|v| !v.is_empty())
        .map(|v| zeroize::Zeroizing::new(v.to_owned()))
    else {
        return oauth.reject(false);
    };
    match oauth.verified(&raw).await {
        Some(identity) => {
            request
                .extensions_mut()
                .insert(BrokerCaller { identity, oauth });
            next.run(request).await
        }
        None => oauth.reject(true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::{
        rand::SystemRandom,
        signature::{Ed25519KeyPair, KeyPair},
    };
    use axum::{
        Router,
        body::Body,
        routing::{get, post},
    };
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use std::time::{SystemTime, UNIX_EPOCH};
    use tower::ServiceExt;

    const RESOURCE: &str = "https://graphit.example/mcp";

    struct Broker {
        origin: String,
        key: Ed25519KeyPair,
    }
    impl Broker {
        async fn start() -> Arc<Self> {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let origin = format!("http://{}", listener.local_addr().unwrap());
            let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
            let broker = Arc::new(Self {
                origin,
                key: Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap(),
            });
            let metadata = json!({
                "issuer": broker.origin,
                "authorization_endpoint": format!("{}/oauth/authorize", broker.origin),
                "token_endpoint": format!("{}/oauth/token", broker.origin),
                "jwks_uri": format!("{}/keys", broker.origin),
                "scopes_supported": SCOPES,
                "response_types_supported": ["code"],
                "grant_types_supported": ["authorization_code", "refresh_token"],
                "code_challenge_methods_supported": ["S256"],
                "token_endpoint_auth_methods_supported": ["none"],
                "id_token_signing_alg_values_supported": ["EdDSA"],
                "graphit": {"client_id": "graphit-cli", "audience": "graphit-broker",
                    "redirect_path": "/oauth/callback", "resources": [RESOURCE],
                    "services": {"storage": false}},
            });
            let keys = json!({"keys": [{"kty": "OKP", "crv": "Ed25519", "kid": "one",
                "alg": "EdDSA", "use": "sig",
                "x": URL_SAFE_NO_PAD.encode(broker.key.public_key().as_ref())}]});
            let router = Router::new()
                .route(
                    "/.well-known/openid-configuration",
                    get(move || async move { Json(metadata) }),
                )
                .route("/keys", get(move || async move { Json(keys) }));
            tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
            broker
        }
        fn token(&self, audience: &str) -> String {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs();
            let claims = json!({"iss": self.origin, "sub": "ana", "aud": audience,
                "iat": now, "exp": now + 300, "client_id": "web-connector",
                "jti": "t1", "token_use": "access"});
            let message = format!(
                "{}.{}",
                URL_SAFE_NO_PAD.encode(br#"{"alg":"EdDSA","kid":"one","typ":"JWT"}"#),
                URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).unwrap())
            );
            let signature = URL_SAFE_NO_PAD.encode(self.key.sign(message.as_bytes()).as_ref());
            format!("{message}.{signature}")
        }
        fn oauth(&self) -> McpOAuth {
            self.oauth_for(RESOURCE).unwrap()
        }
        fn oauth_for(&self, resource: &str) -> io::Result<McpOAuth> {
            let content = content();
            let verifier = crate::admin_auth::verifier(
                content,
                &graphit_auth::profile::BrokerService {
                    endpoint: self.origin.clone(),
                    mcp_resource: Some(RESOURCE.into()),
                    allow_anonymous: false,
                },
                1,
            );
            let access = format!("{}/v1/project/access/authorize", self.origin);
            let backend = crate::browser_auth::tests::task::backend(&access);
            McpOAuth::new(
                resource,
                &self.origin,
                Arc::new(verifier?),
                "broker",
                Arc::new(backend),
                content,
                Duration::from_secs(5),
            )
        }
    }

    fn content() -> ContentLimits {
        ContentLimits {
            max_input_bytes: 65536,
            max_output_bytes: 65536,
            max_depth: 32,
            max_nodes: 1024,
            max_scalar_bytes: 8192,
            max_collection_entries: 64,
        }
    }
    fn slot(oauth: Option<McpOAuth>) -> WebAccessSlot {
        let slot = WebAccessSlot::new(content(), Duration::from_secs(5));
        slot.publish(WebAccess {
            mcp_oauth: oauth,
            ..WebAccess::default()
        })
        .unwrap();
        slot
    }
    fn app_with(slot: &WebAccessSlot) -> Router {
        Router::new()
            .route("/mcp", post(|| async { "served" }))
            .route("/api/other", get(|| async { "other" }))
            .layer(axum::middleware::from_fn_with_state(slot.clone(), guard))
    }
    fn app(oauth: &McpOAuth) -> Router {
        app_with(&slot(Some(oauth.clone())))
    }
    async fn send(
        app: &Router,
        request: axum::http::Request<Body>,
    ) -> (StatusCode, Option<String>, String) {
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let challenge = response
            .headers()
            .get(header::WWW_AUTHENTICATE)
            .map(|v| v.to_str().unwrap().to_owned());
        let body = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        (status, challenge, String::from_utf8(body.to_vec()).unwrap())
    }
    fn mcp(bearer: Option<&str>, origin: Option<&str>) -> axum::http::Request<Body> {
        let mut request = axum::http::Request::post("/mcp");
        if let Some(bearer) = bearer {
            request = request.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
        }
        if let Some(origin) = origin {
            request = request.header("x-graphit-auth-origin", origin);
        }
        request.body(Body::empty()).unwrap()
    }

    #[tokio::test]
    async fn metadata_names_the_resource_and_the_broker() {
        let broker = Broker::start().await;
        let app = app(&broker.oauth());
        for path in [WELL_KNOWN, "/.well-known/oauth-protected-resource/mcp"] {
            let (status, _, body) = send(
                &app,
                axum::http::Request::get(path).body(Body::empty()).unwrap(),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{path}");
            let body: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(body["resource"], RESOURCE);
            assert_eq!(body["authorization_servers"], json!([broker.origin]));
            assert_eq!(body["bearer_methods_supported"], json!(["header"]));
        }
    }

    #[tokio::test]
    async fn web_callers_get_a_challenge_until_they_present_a_resource_token() {
        let broker = Broker::start().await;
        let app = app(&broker.oauth());
        let metadata = "resource_metadata=\"https://graphit.example/.well-known/oauth-protected-resource/mcp\"";

        let (status, challenge, _) = send(&app, mcp(None, None)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let challenge = challenge.unwrap();
        assert!(challenge.starts_with("Bearer ") && challenge.contains(metadata));
        assert!(!challenge.contains("invalid_token"));

        for bad in ["not-a-jwt".to_owned(), broker.token("graphit-broker")] {
            let (status, challenge, _) = send(&app, mcp(Some(&bad), None)).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
            let challenge = challenge.unwrap();
            assert!(challenge.contains("error=\"invalid_token\"") && challenge.contains(metadata));
        }

        let (status, _, body) = send(&app, mcp(Some(&broker.token(RESOURCE)), None)).await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, "served"));
    }

    #[tokio::test]
    async fn native_callers_and_other_routes_pass_unchanged() {
        let broker = Broker::start().await;
        let app = app(&broker.oauth());
        let (status, _, body) = send(&app, mcp(Some("runtime-key"), Some("runtime"))).await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, "served"));
        let (status, _, body) = send(
            &app,
            axum::http::Request::get("/api/other")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, "other"));
    }

    #[tokio::test]
    async fn a_replaced_broker_refuses_its_tokens_and_the_metadata_follows() {
        let (first, second) = (Broker::start().await, Broker::start().await);
        let slot = slot(Some(first.oauth()));
        let app = app_with(&slot);
        let metadata = || async {
            let (status, _, body) = send(
                &app,
                axum::http::Request::get(WELL_KNOWN)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await;
            (status, body)
        };
        let old = first.token(RESOURCE);
        let (status, _, body) = send(&app, mcp(Some(&old), None)).await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, "served"));

        // The provider changes to another Broker: the old Broker's token is refused with a
        // fresh challenge, the metadata names the new Broker, and its tokens are accepted.
        slot.publish(WebAccess {
            mcp_oauth: Some(second.oauth()),
            ..WebAccess::default()
        })
        .unwrap();
        let (status, challenge, _) = send(&app, mcp(Some(&old), None)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(challenge.unwrap().contains("error=\"invalid_token\""));
        let (status, body) = metadata().await;
        assert_eq!(status, StatusCode::OK);
        let body: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body["authorization_servers"], json!([second.origin]));
        let (status, _, body) = send(&app, mcp(Some(&second.token(RESOURCE)), None)).await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, "served"));

        // The provider becomes local: no Broker resource, no metadata, and /mcp is left to
        // the native credentials.
        slot.publish(WebAccess::default()).unwrap();
        assert_eq!(metadata().await.0, StatusCode::NOT_FOUND);
        let (status, challenge, _) = send(&app, mcp(Some(&old), None)).await;
        assert_eq!((status, challenge), (StatusCode::OK, None));
    }

    #[test]
    fn public_hosts_name_each_url_with_and_without_its_port() {
        assert_eq!(
            public_hosts(
                [
                    "https://graphit.example.com/mcp",
                    "https://code.localhost:8443/ui",
                    "not a url",
                    "http://[::1]:9000/",
                ]
                .into_iter()
            ),
            [
                "graphit.example.com",
                "code.localhost",
                "code.localhost:8443",
                "::1",
                "[::1]:9000"
            ]
        );
    }

    #[tokio::test]
    async fn resource_must_be_an_absolute_http_url_without_query() {
        let broker = Broker::start().await;
        for resource in [
            "mcp",
            "https://graphit.example/mcp?x=1",
            "ftp://graphit.example/mcp",
        ] {
            assert!(broker.oauth_for(resource).is_err(), "{resource}");
        }
    }
}
