//! Broker policy documents (instructions, required artifacts) come only from the active
//! Broker's fixed routes.
use crate::{
    Principal, PrincipalKind, RoleIssuer,
    profile::{ProfileError, ProviderKind},
};
use graphit_http::client::{
    BoundedClient, ClientPolicy, Limits, NetworkRequest, NetworkRequestContext,
};
use graphit_hub::policy::RequestContext;
use std::{io, time::Duration};

const INSTRUCTIONS: &str = "/v1/agent-instructions";
const REQUIRED_ARTIFACTS: &str = "/v1/hub/required-artifacts";

impl RoleIssuer {
    /// Public configuration only. Reading the active origin grants no permissions.
    pub fn instruction_broker_origin(&self) -> io::Result<Option<String>> {
        broker_origin(&self.store().load().map_err(io::Error::other)?)
    }
}

/// The active Broker's endpoint, or `None` with a local provider or no active profile.
pub fn broker_origin(snapshot: &crate::store::AuthSnapshot) -> io::Result<Option<String>> {
    match snapshot.document().active() {
        Ok((provider, _)) => match &provider.config().kind {
            ProviderKind::Broker(service) => Ok(Some(service.endpoint.clone())),
            ProviderKind::Local { .. } => Ok(None),
        },
        Err(ProfileError::NoActive) => Ok(None),
        Err(error) => Err(io::Error::other(error)),
    }
}

impl RoleIssuer {
    /// Fetch the active deployment's published templates without exposing its bearer.
    /// The caller supplies the origin captured before the sync, never an alternate URL.
    pub async fn fetch_broker_instructions(
        &self,
        owner: &Principal,
        original: &RequestContext<'_>,
        origin: &str,
        max_bytes: usize,
        allow_loopback_http: bool,
    ) -> io::Result<Option<secrecy::zeroize::Zeroizing<Vec<u8>>>> {
        self.fetch_broker_document(
            owner,
            original,
            (origin, INSTRUCTIONS),
            max_bytes,
            allow_loopback_http,
        )
        .await
    }

    /// Fetch the artifacts the active deployment requires every project to keep installed.
    pub async fn fetch_broker_required_artifacts(
        &self,
        owner: &Principal,
        original: &RequestContext<'_>,
        origin: &str,
        max_bytes: usize,
        allow_loopback_http: bool,
    ) -> io::Result<Option<secrecy::zeroize::Zeroizing<Vec<u8>>>> {
        self.fetch_broker_document(
            owner,
            original,
            (origin, REQUIRED_ARTIFACTS),
            max_bytes,
            allow_loopback_http,
        )
        .await
    }

    /// A 404 (a Broker without the route) is `None`.
    async fn fetch_broker_document(
        &self,
        owner: &Principal,
        original: &RequestContext<'_>,
        (origin, path): (&str, &str),
        max_bytes: usize,
        allow_loopback_http: bool,
    ) -> io::Result<Option<secrecy::zeroize::Zeroizing<Vec<u8>>>> {
        use http::{HeaderMap, HeaderValue, Method, StatusCode, header};

        if !matches!(
            owner.kind(),
            PrincipalKind::Runtime | PrincipalKind::Native { .. }
        ) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let snapshot = self.store().load().map_err(io::Error::other)?;
        let (provider, profile) = snapshot.document().active().map_err(io::Error::other)?;
        let ProviderKind::Broker(service) = &provider.config().kind else {
            return Err(io::ErrorKind::PermissionDenied.into());
        };
        let credential = profile
            .broker_credentials()
            .ok_or(io::ErrorKind::PermissionDenied)?;
        if service.endpoint != origin || credential.issuer != origin {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let encoded = secrecy::zeroize::Zeroizing::new(format!(
            "Bearer {}",
            credential.access_token.expose()
        ));
        let mut authorization = HeaderValue::from_str(&encoded).map_err(io::Error::other)?;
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
                response_body_bytes: max_bytes,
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
        .map_err(io::Error::other)?;
        let url = format!("{}{path}", origin.trim_end_matches('/'));
        let response = client
            .execute(
                NetworkRequest {
                    method: Method::GET,
                    url: &url,
                    headers: &headers,
                    body: &[],
                },
                NetworkRequestContext::new(
                    original.snapshot().required_deadline()?,
                    original.cancellation(),
                ),
            )
            .await
            .map_err(io::Error::other)?;
        match response.status() {
            StatusCode::OK => Ok(Some(response.into_body())),
            StatusCode::NOT_FOUND => Ok(None),
            status => Err(io::Error::new(
                if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
                    io::ErrorKind::PermissionDenied
                } else {
                    io::ErrorKind::Other
                },
                format!("Broker {path} returned HTTP {status}"),
            )),
        }
    }
}
