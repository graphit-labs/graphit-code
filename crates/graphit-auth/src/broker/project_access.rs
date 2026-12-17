//! Fresh PROJECT authorization, separate from locally verified Broker identity.
use super::BrokerError;
use crate::{AuthError, BrokerIdentity};
use graphit_core::{module_settings::Module, project_identity::ProjectId};
use graphit_http::client::{
    BoundedClient, ClientPolicy, Limits, NetworkError, NetworkRequest, NetworkRequestContext,
};
use graphit_hub::policy::RequestContext;
use http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use secrecy::zeroize::Zeroizing;
use serde::Serialize;

/// The endpoint is configured independently of the OAuth issuer and resource.
pub struct ProjectAccessPolicy<'a> {
    pub endpoint: &'a str,
    pub network: ClientPolicy<'a>,
}

pub struct BrokerProjectAccess {
    endpoint: String,
    client: BoundedClient,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrokerProjectError {
    Authentication(BrokerError),
    Authority(AuthError),
    Network(NetworkError),
    Denied,
    InvalidResponse,
    Http(StatusCode),
}
impl std::fmt::Display for BrokerProjectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Authentication(e) => e.fmt(f),
            Self::Authority(e) => e.fmt(f),
            Self::Network(e) => e.fmt(f),
            Self::Denied => f.write_str("Broker PROJECT access denied"),
            Self::InvalidResponse => f.write_str("invalid Broker PROJECT response"),
            Self::Http(status) => write!(f, "Broker PROJECT HTTP status {status}"),
        }
    }
}
impl std::error::Error for BrokerProjectError {}
impl From<BrokerError> for BrokerProjectError {
    fn from(error: BrokerError) -> Self {
        Self::Authentication(error)
    }
}
impl From<AuthError> for BrokerProjectError {
    fn from(error: AuthError) -> Self {
        Self::Authority(error)
    }
}
impl From<NetworkError> for BrokerProjectError {
    fn from(error: NetworkError) -> Self {
        Self::Network(error)
    }
}

#[derive(Serialize)]
struct AccessRequest<'a> {
    project_id: ProjectId,
    module: &'a str,
    action: &'static str,
}
fn module_name(module: Module) -> Option<&'static str> {
    Some(match module {
        Module::Task => "task",
        Module::Memory => "memory",
        Module::Knowledge => "knowledge",
        Module::Ast => "ast",
        Module::Hub => "hub",
        Module::Answer => "answer",
        _ => return None,
    })
}
impl BrokerProjectAccess {
    pub fn new(
        policy: ProjectAccessPolicy<'_>,
        limits: Limits,
    ) -> Result<Self, BrokerProjectError> {
        let endpoint = super::checked_url(policy.endpoint, limits.url_bytes)?;
        let origin = super::checked_url(policy.network.origin, limits.url_bytes)?;
        if endpoint.origin() != origin.origin()
            || endpoint.path() != "/v1/project/access/authorize"
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
        {
            return Err(BrokerError::InvalidPolicy.into());
        }
        Ok(Self {
            endpoint: policy.endpoint.into(),
            client: BoundedClient::new(policy.network, limits)?,
        })
    }

    pub(super) fn client(&self) -> &BoundedClient {
        &self.client
    }
    /// The Broker's base URL, without a trailing slash.
    pub(super) fn base(&self) -> Option<&str> {
        self.endpoint.strip_suffix("/v1/project/access/authorize")
    }

    /// Ask the Broker whether `caller` may read (or write) `module` in `project_id`.
    pub(crate) async fn authorize(
        &self,
        caller: &BrokerIdentity,
        project_id: ProjectId,
        module: Module,
        write: bool,
        original: &RequestContext<'_>,
    ) -> Result<(), BrokerProjectError> {
        let action = if write { "write" } else { "read" };
        let module = module_name(module).ok_or(BrokerProjectError::Denied)?;
        let body = Zeroizing::new(
            serde_json::to_vec(&AccessRequest {
                project_id,
                module,
                action,
            })
            .map_err(|_| BrokerProjectError::InvalidResponse)?,
        );
        let authorization_text = Zeroizing::new(format!("Bearer {}", caller.bearer_for_broker()));
        let mut authorization =
            HeaderValue::from_str(&authorization_text).map_err(|_| BrokerError::InvalidToken)?;
        authorization.set_sensitive(true);
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, authorization);
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        let response = self
            .client
            .execute(
                NetworkRequest {
                    method: Method::POST,
                    url: &self.endpoint,
                    headers: &headers,
                    body: &body,
                },
                NetworkRequestContext::with_deadline(original.deadline(), original.cancellation()),
            )
            .await?;
        // A grant is 204 with no body; a denial carries the `forbidden` code.
        match response.status() {
            StatusCode::NO_CONTENT => Ok(()),
            _ if super::error_code(response.body()).as_deref() == Some("forbidden") => {
                Err(BrokerProjectError::Denied)
            }
            status => Err(BrokerProjectError::Http(status)),
        }
    }

    /// The caller's view of the Broker's service mesh: `GET /v1/mesh…` (`path_and_query`
    /// starts with `/v1/mesh`) with the caller's Broker token. The Broker anonymises every
    /// system the caller may not read. Returns the status and the JSON body as sent.
    pub async fn mesh(
        &self,
        caller: &BrokerIdentity,
        path_and_query: &str,
        original: &RequestContext<'_>,
    ) -> Result<(StatusCode, Vec<u8>), BrokerProjectError> {
        if !path_and_query.starts_with("/v1/mesh") {
            return Err(BrokerProjectError::Denied);
        }
        if caller.expires_at <= std::time::SystemTime::now() {
            return Err(BrokerError::InvalidToken.into());
        }
        let base = self.base().ok_or(BrokerProjectError::InvalidResponse)?;
        let url = format!("{base}{path_and_query}");
        let authorization_text = Zeroizing::new(format!("Bearer {}", caller.bearer_for_broker()));
        let mut authorization =
            HeaderValue::from_str(&authorization_text).map_err(|_| BrokerError::InvalidToken)?;
        authorization.set_sensitive(true);
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, authorization);
        let response = self
            .client
            .execute(
                NetworkRequest {
                    method: Method::GET,
                    url: &url,
                    headers: &headers,
                    body: &[],
                },
                NetworkRequestContext::with_deadline(original.deadline(), original.cancellation()),
            )
            .await?;
        Ok((response.status(), response.body().to_vec()))
    }
}
