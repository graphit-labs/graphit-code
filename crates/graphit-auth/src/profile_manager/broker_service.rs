//! Sign the installation in to its Broker with a service credential (`gb_sc_…`).
//!
//! An administrator issues the credential to a service identity in the Broker console and
//! grants that identity what the installation uses (embeddings, rerank, storage, Hub,
//! presence). The credential is opaque and never refreshed: the Broker verifies it on every
//! call, and it lasts until it expires or is revoked. Signing in checks it once against
//! `GET /v1/identity` and stores it as the provider's one profile.
use super::NativeProfileManager;
use crate::{
    profile::{
        BrokerDeviceMetadata, BrokerDeviceProfileData, BrokerDeviceTokens, ProfileError,
        ProviderKind, Secret,
    },
    store::{AuthPublicationEffect, AuthStoreError},
};
use graphit_http::client::{
    BoundedClient, ClientPolicy, Limits, NetworkRequest, NetworkRequestContext,
};
use http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use secrecy::{ExposeSecret, SecretString, zeroize::Zeroizing};
use serde::Deserialize;
use std::{fmt, time::Duration};

/// The Broker route that names the caller of a bearer.
pub const IDENTITY_PATH: &str = "/v1/identity";

/// `GET /v1/identity`, mirrored from the Broker (`broker-presence/src/identity.rs`).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IdentityWire {
    issuer: String,
    subject: String,
    username: Option<String>,
    #[serde(rename = "name")]
    _name: Option<String>,
    organization: Option<String>,
    teams: Vec<String>,
    kind: String,
    expires_in: u64,
}

pub struct BrokerServiceLogin<'a> {
    pub provider: &'a str,
    pub profile: &'a str,
    pub credential: SecretString,
    pub allow_loopback_http: bool,
}

#[derive(Debug)]
pub enum BrokerServiceLoginError {
    /// The provider is missing or is not a Broker.
    NotBroker,
    /// The value is not a service credential.
    InvalidCredential,
    /// The Broker refused it: unknown, revoked or expired.
    Refused,
    /// It is a valid bearer, but not of a service identity.
    NotService,
    Network(graphit_http::client::NetworkError),
    Broker(StatusCode),
    Response,
    Store(AuthStoreError),
}
impl fmt::Display for BrokerServiceLoginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotBroker => f.write_str("a service credential signs in to a Broker provider"),
            Self::InvalidCredential => f.write_str(
                "not a Broker service credential (gb_sc_…); issue one in the Broker console",
            ),
            Self::Refused => f.write_str(
                "the Broker refused the service credential: it is unknown, revoked or expired",
            ),
            Self::NotService => f.write_str("the credential does not belong to a service identity"),
            Self::Network(error) => write!(f, "could not reach the Broker: {error}"),
            Self::Broker(status) => write!(f, "the Broker answered HTTP {status}"),
            Self::Response => f.write_str("the Broker's identity answer is invalid"),
            Self::Store(error) => error.fmt(f),
        }
    }
}
impl std::error::Error for BrokerServiceLoginError {}

impl NativeProfileManager<'_> {
    /// Verify `login.credential` with the Broker and store it as the active profile.
    pub async fn install_broker_service(
        &self,
        login: BrokerServiceLogin<'_>,
        now: i64,
    ) -> Result<AuthPublicationEffect, BrokerServiceLoginError> {
        let token = login.credential.expose_secret().trim();
        // A service credential, or an indexing job's token (the bot, until the job ends):
        // a Graphit Code worker signs each job's installation in with it.
        if !(token.starts_with("gb_sc_") || token.starts_with("gb_ij_"))
            || token.len() > 512
            || !token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(BrokerServiceLoginError::InvalidCredential);
        }
        let snapshot = self
            .issuer
            .store()
            .load()
            .map_err(BrokerServiceLoginError::Store)?;
        let endpoint = match snapshot
            .document()
            .provider(login.provider)
            .map(|p| &p.config().kind)
        {
            Some(ProviderKind::Broker(broker)) => broker.endpoint.clone(),
            _ => return Err(BrokerServiceLoginError::NotBroker),
        };
        let identity =
            fetch_identity(&endpoint, token, login.allow_loopback_http, self.request).await?;
        if identity.kind != "service" {
            return Err(BrokerServiceLoginError::NotService);
        }
        let expires_at = now
            .checked_add(
                i64::try_from(identity.expires_in)
                    .map_err(|_| BrokerServiceLoginError::Response)?,
            )
            .ok_or(BrokerServiceLoginError::Response)?;
        let data = BrokerDeviceProfileData {
            service_credential: true,
            name: login.profile.to_owned(),
            provider: login.provider.to_owned(),
            // The Broker is the namespace; its own issuer qualifies the subject.
            issuer: endpoint,
            subject: format!("{}|{}", identity.issuer, identity.subject),
            tokens: BrokerDeviceTokens {
                access_token: Secret::new(SecretString::from(token.to_owned())),
                expires_at,
            },
            s3_disabled: false,
            metadata: BrokerDeviceMetadata {
                username: identity.username,
                organization: identity.organization,
                teams: Some(identity.teams),
            },
        };
        let name = login.profile;
        self.issuer
            .store()
            .mutate(|doc| {
                doc.replace_broker_device_profile(data, now)?;
                doc.activate(name)
            })
            .map_err(|error| match error {
                AuthStoreError::Profile(ProfileError::InvalidDocument) => {
                    BrokerServiceLoginError::Response
                }
                error => BrokerServiceLoginError::Store(error),
            })
    }
}

async fn fetch_identity(
    endpoint: &str,
    token: &str,
    allow_loopback_http: bool,
    request: &graphit_hub::policy::RequestContext<'_>,
) -> Result<IdentityWire, BrokerServiceLoginError> {
    let origin = endpoint.trim_end_matches('/');
    let mut authorization = HeaderValue::from_str(&Zeroizing::new(format!("Bearer {token}")))
        .map_err(|_| BrokerServiceLoginError::InvalidCredential)?;
    authorization.set_sensitive(true);
    let mut headers = HeaderMap::new();
    headers.insert(header::AUTHORIZATION, authorization);
    headers.insert(header::ACCEPT, HeaderValue::from_static("application/json"));
    let client = BoundedClient::new(
        ClientPolicy {
            origin,
            allow_loopback_http,
            proxy: None,
            additional_roots: &[],
        },
        Limits {
            request_body_bytes: 1,
            response_body_bytes: 16 * 1024,
            url_bytes: 4096,
            header_bytes: 16 * 1024,
            header_count: 64,
            max_in_flight: 1,
            max_idle_per_host: 1,
            idle_timeout: Duration::from_secs(30),
            max_certificates: 1,
            max_certificate_bytes: 64 * 1024,
        },
    )
    .map_err(BrokerServiceLoginError::Network)?;
    let deadline = request.snapshot().required_deadline().map_err(|_| {
        BrokerServiceLoginError::Network(graphit_http::client::NetworkError::Deadline)
    })?;
    let url = format!("{origin}{IDENTITY_PATH}");
    let response = client
        .execute(
            NetworkRequest {
                method: Method::GET,
                url: &url,
                headers: &headers,
                body: &[],
            },
            NetworkRequestContext::new(deadline, request.cancellation()),
        )
        .await
        .map_err(BrokerServiceLoginError::Network)?;
    match response.status() {
        StatusCode::OK => serde_json::from_slice::<IdentityWire>(&response.into_body())
            .map_err(|_| BrokerServiceLoginError::Response),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(BrokerServiceLoginError::Refused),
        status => Err(BrokerServiceLoginError::Broker(status)),
    }
}
