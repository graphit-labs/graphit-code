//! People's own AI credentials (API keys, subscription tokens and login files), kept encrypted
//! by the Broker they signed in to (`/v1/ai-keys`, broker `broker-presence/src/ai_keys.rs`).
//!
//! The Broker wants two credentials together: this installation's service credential, whose
//! identity holds the `ai_keys` capability, and the person's own access token.
use super::project_access::BrokerProjectAccess;
use crate::{Principal, RoleIssuer, ServiceBinding, ServiceMode, ServicePurpose};
use graphit_http::client::{NetworkRequest, NetworkRequestContext};
use graphit_hub::{agents::CredentialKind, policy::RequestContext};
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use secrecy::{SecretString, zeroize::Zeroizing};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

const USER_TOKEN: HeaderName = HeaderName::from_static("x-graphit-user-token");

/// A saved credential as its owner sees it: never the secret.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AiKeyView {
    pub provider: String,
    pub kind: CredentialKind,
    /// The key's or token's last characters; for a login file, the end of its SHA-256.
    pub hint: String,
    pub updated_at: String,
}
/// A person's credential for one provider or agent account.
#[derive(Clone, Deserialize)]
pub struct AiKey {
    pub provider: String,
    pub kind: CredentialKind,
    pub key: SecretString,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AiKeysError {
    /// The Broker is older than 0.10.0, which keeps the kind of each credential.
    Unsupported,
    /// This installation has no service credential for the Broker.
    ServerCredential,
    /// The Broker refused the installation's service credential.
    ServerRefused,
    /// The installation's service identity lacks the `ai_keys` capability.
    ServerNotAllowed,
    /// A saved key was encrypted under another Broker pepper; its owner saves it again.
    Unreadable,
    InvalidKey,
    /// The person's token was refused.
    User,
    Unavailable,
}
impl AiKeysError {
    pub fn code(self) -> &'static str {
        match self {
            Self::Unsupported => "ai_keys_unsupported",
            Self::ServerCredential => "ai_keys_server_credential",
            Self::ServerRefused => "ai_keys_server_refused",
            Self::ServerNotAllowed => "ai_keys_server_not_allowed",
            Self::Unreadable => "ai_key_unreadable",
            Self::InvalidKey => "invalid_ai_key",
            Self::User => "authentication_or_permission_denied",
            Self::Unavailable => "ai_keys_unavailable",
        }
    }
    /// The server is not set up to keep people's keys, so nobody has one.
    pub fn not_set_up(self) -> bool {
        matches!(
            self,
            Self::Unsupported | Self::ServerCredential | Self::ServerNotAllowed
        )
    }
}
impl std::fmt::Display for AiKeysError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unsupported => {
                "this Broker keeps no AI credentials of every kind (it needs Graphit Broker 0.10.0)"
            }
            Self::ServerCredential => {
                "this server is not signed in to the Broker with a service credential"
            }
            Self::ServerRefused => "the Broker refused this server's service credential",
            Self::ServerNotAllowed => "this server's service identity lacks `ai_keys`",
            Self::Unreadable => "the saved AI credential cannot be decrypted; save it again",
            Self::InvalidKey => "not a valid credential of that kind",
            Self::User => "the Broker refused the person's token",
            Self::Unavailable => "AI keys are unavailable",
        })
    }
}
impl std::error::Error for AiKeysError {}

#[derive(Deserialize)]
struct Keys<T> {
    keys: Vec<T>,
}
#[derive(Serialize)]
struct Save<'a> {
    kind: CredentialKind,
    key: &'a str,
}

/// `user`'s keys on their Broker, asked for by this installation.
pub struct AiKeys<'a> {
    pub backend: &'a BrokerProjectAccess,
    pub issuer: &'a RoleIssuer,
    /// The signed-in Web user.
    pub user: &'a Principal,
}
impl AiKeys<'_> {
    pub async fn list(&self, original: &RequestContext<'_>) -> Result<Vec<AiKeyView>, AiKeysError> {
        self.read("/v1/ai-keys", original).await
    }
    /// The keys themselves, for one agent run.
    pub async fn secrets(&self, original: &RequestContext<'_>) -> Result<Vec<AiKey>, AiKeysError> {
        self.read("/v1/ai-key-secrets", original).await
    }
    pub async fn save(
        &self,
        provider: &str,
        kind: CredentialKind,
        key: &str,
        original: &RequestContext<'_>,
    ) -> Result<(), AiKeysError> {
        let body = serde_json::to_vec(&Save { kind, key }).map_err(|_| AiKeysError::InvalidKey)?;
        self.call(
            Method::PUT,
            &key_path(provider)?,
            &Zeroizing::new(body),
            original,
        )
        .await
        .map(drop)
    }
    pub async fn delete(
        &self,
        provider: &str,
        original: &RequestContext<'_>,
    ) -> Result<(), AiKeysError> {
        self.call(Method::DELETE, &key_path(provider)?, &[], original)
            .await
            .map(drop)
    }

    async fn read<T: DeserializeOwned>(
        &self,
        path: &str,
        original: &RequestContext<'_>,
    ) -> Result<Vec<T>, AiKeysError> {
        let body = self.call(Method::GET, path, &[], original).await?;
        // A Broker before 0.10.0 answers without each credential's kind.
        serde_json::from_slice::<Keys<T>>(&body)
            .map(|keys| keys.keys)
            .map_err(|_| AiKeysError::Unsupported)
    }
    async fn call(
        &self,
        method: Method,
        path: &str,
        body: &[u8],
        original: &RequestContext<'_>,
    ) -> Result<Zeroizing<Vec<u8>>, AiKeysError> {
        let identity = self.user.identity().ok_or(AiKeysError::User)?;
        let provider = self.user.provider().ok_or(AiKeysError::User)?;
        let server = self
            .issuer
            .provider_service(
                &self.issuer.installation_principal(),
                ServicePurpose::AiKeys,
                provider,
            )
            .map_err(|_| AiKeysError::ServerCredential)?;
        let (ServiceMode::BrokerNative, Some(credential), ServiceBinding::Broker { endpoint, .. }) =
            (server.mode(), server.credential(), server.binding())
        else {
            return Err(AiKeysError::ServerCredential);
        };
        // Both credentials go to the Broker they belong to, and nowhere else.
        let base = self.backend.base().ok_or(AiKeysError::Unavailable)?;
        if endpoint.trim_end_matches('/') != base {
            return Err(AiKeysError::ServerCredential);
        }
        let mut headers = HeaderMap::new();
        let mut secret = |name: HeaderName, text: String| -> Result<(), AiKeysError> {
            let text = Zeroizing::new(text);
            let mut value = HeaderValue::from_str(&text).map_err(|_| AiKeysError::Unavailable)?;
            value.set_sensitive(true);
            headers.insert(name, value);
            Ok(())
        };
        secret(header::AUTHORIZATION, format!("Bearer {credential}"))?;
        secret(USER_TOKEN, identity.bearer_for_broker().to_owned())?;
        if !body.is_empty() {
            headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
        }
        let response = self
            .backend
            .client()
            .execute(
                NetworkRequest {
                    method,
                    url: &format!("{base}{path}"),
                    headers: &headers,
                    body,
                },
                NetworkRequestContext::with_deadline(original.deadline(), original.cancellation()),
            )
            .await
            .map_err(|_| AiKeysError::Unavailable)?;
        let status = response.status();
        if status.is_success() {
            return Ok(Zeroizing::new(response.body().to_vec()));
        }
        Err(
            match (status, super::error_code(response.body()).as_deref()) {
                (StatusCode::NOT_FOUND, _) => AiKeysError::Unsupported,
                (_, Some("forbidden")) => AiKeysError::ServerNotAllowed,
                (_, Some("user_unauthenticated")) => AiKeysError::User,
                (_, Some("ai_key_unreadable")) => AiKeysError::Unreadable,
                (StatusCode::UNAUTHORIZED, _) => AiKeysError::ServerRefused,
                (StatusCode::BAD_REQUEST, _) => AiKeysError::InvalidKey,
                _ => AiKeysError::Unavailable,
            },
        )
    }
}
fn key_path(provider: &str) -> Result<String, AiKeysError> {
    if graphit_hub::agents::AI_PROVIDERS
        .iter()
        .any(|known| known.id == provider)
    {
        Ok(format!("/v1/ai-keys/{provider}"))
    } else {
        Err(AiKeysError::InvalidKey)
    }
}
