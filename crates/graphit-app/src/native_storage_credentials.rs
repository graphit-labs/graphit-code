//! Broker STSv3 transport. A returned store is data; callers retain their service.
use graphit_auth::{Service, ServiceBinding, ServicePurpose, ServiceUseError};
use graphit_core::project_identity::ProjectId;
use graphit_hub::policy::RequestContext;
use object_store::aws::{AmazonS3, AmazonS3Builder, S3CopyIfNotExists};
use serde::Deserialize;
use std::{
    fmt, io,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};
use zeroize::{Zeroize, Zeroizing};

#[derive(Clone)]
pub(crate) struct BrokerStorage {
    pub(crate) store: Arc<AmazonS3>,
    pub(crate) bucket: String,
    pub(crate) region: String,
    pub(crate) endpoint: Option<String>,
    pub(crate) prefix: String,
    /// The Broker's authorization revision; Hub catalog cursor scopes bind to it.
    pub(crate) revision: u64,
    pub(crate) copy_if_not_exists: S3CopyIfNotExists,
    conditional_delete: bool,
    expires_at: Instant,
}
impl BrokerStorage {
    pub(crate) fn supports_conditional_delete(&self) -> bool {
        self.conditional_delete
    }

    pub(crate) fn expires_at(&self) -> Instant {
        self.expires_at
    }

    pub(crate) fn check(&self) -> Result<(), StorageCredentialsError> {
        if Instant::now() >= self.expires_at {
            Err(StorageCredentialsError::Expired)
        } else {
            Ok(())
        }
    }
}

#[derive(Debug)]
pub(crate) enum StorageCredentialsError {
    Authorization(ServiceUseError),
    Request(io::Error),
    Transport(reqwest::Error),
    Http(reqwest::StatusCode),
    /// The Broker refused the scope (`invalid_scope`): it does not offer this module's
    /// storage, so the module is unavailable rather than broken.
    ModuleUnavailable,
    InvalidResponse(&'static str),
    Storage(object_store::Error),
    Expired,
}
impl fmt::Display for StorageCredentialsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Authorization(cause) => write!(f, "storage authorization: {cause}"),
            Self::Request(cause) => write!(f, "storage credentials request: {cause}"),
            Self::Transport(cause) => write!(f, "storage credentials transport: {cause}"),
            Self::Http(status) => write!(f, "Broker storage credentials returned HTTP {status}"),
            Self::ModuleUnavailable => {
                f.write_str("the Broker does not offer storage for this module")
            }
            Self::InvalidResponse(cause) => {
                write!(f, "invalid Broker storage credentials: {cause}")
            }
            Self::Storage(cause) => write!(f, "storage client: {cause}"),
            Self::Expired => f.write_str("Broker storage credentials expired"),
        }
    }
}
impl std::error::Error for StorageCredentialsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Authorization(e) => Some(e),
            Self::Request(e) => Some(e),
            Self::Transport(e) => Some(e),
            Self::Storage(e) => Some(e),
            _ => None,
        }
    }
}
impl From<ServiceUseError> for StorageCredentialsError {
    fn from(value: ServiceUseError) -> Self {
        Self::Authorization(value)
    }
}

impl From<StorageCredentialsError> for io::Error {
    fn from(error: StorageCredentialsError) -> Self {
        let kind = match &error {
            StorageCredentialsError::Authorization(_) | StorageCredentialsError::Expired => {
                io::ErrorKind::PermissionDenied
            }
            StorageCredentialsError::Request(cause) => cause.kind(),
            StorageCredentialsError::Http(status)
                if matches!(
                    *status,
                    reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN
                ) =>
            {
                io::ErrorKind::PermissionDenied
            }
            StorageCredentialsError::InvalidResponse(_) => io::ErrorKind::InvalidData,
            StorageCredentialsError::ModuleUnavailable => io::ErrorKind::Unsupported,
            StorageCredentialsError::Transport(cause) if cause.is_timeout() => {
                io::ErrorKind::TimedOut
            }
            _ => io::ErrorKind::Other,
        };
        io::Error::new(kind, error)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CredentialsResponse {
    access_key_id: String,
    secret_access_key: String,
    session_token: String,
    expires_at: String,
    bucket: String,
    region: String,
    endpoint: Option<String>,
    prefix: String,
    conditional_delete: bool,
    /// True when the store itself refuses an overwriting copy (`If-None-Match: *`);
    /// false when the client copies with a multipart upload.
    copy_if_not_exists: bool,
    revision: u64,
}
#[derive(Clone, Copy)]
pub(crate) enum StorageScope<'a> {
    Project {
        project_id: ProjectId,
        module: &'a str,
    },
    User {
        installation_id: &'a str,
        /// `"memory"` or `"answer"`.
        module: &'a str,
    },
}
impl StorageScope<'_> {
    fn request(self) -> serde_json::Value {
        match self {
            Self::Project { project_id, module } => {
                serde_json::json!({"scope":"project","project_id":project_id,"module":module})
            }
            Self::User {
                installation_id,
                module,
            } => {
                serde_json::json!({"scope":"user","module":module,"installation_id":installation_id})
            }
        }
    }
}
impl Drop for CredentialsResponse {
    fn drop(&mut self) {
        self.access_key_id.zeroize();
        self.secret_access_key.zeroize();
        self.session_token.zeroize();
    }
}

/// A Broker that does not offer a module's storage answers 400 `invalid_scope`.
async fn refusal(response: reqwest::Response) -> StorageCredentialsError {
    const ERROR_BYTES: usize = 4096;
    let status = response.status();
    if status != reqwest::StatusCode::BAD_REQUEST
        || response
            .content_length()
            .is_some_and(|length| length > ERROR_BYTES as u64)
    {
        return StorageCredentialsError::Http(status);
    }
    match response.bytes().await {
        Ok(body) if body.len() <= ERROR_BYTES && invalid_scope(&body) => {
            StorageCredentialsError::ModuleUnavailable
        }
        _ => StorageCredentialsError::Http(status),
    }
}
fn invalid_scope(body: &[u8]) -> bool {
    #[derive(serde::Deserialize)]
    struct Refusal {
        error: Code,
    }
    #[derive(serde::Deserialize)]
    struct Code {
        code: String,
    }
    serde_json::from_slice::<Refusal>(body)
        .is_ok_and(|refusal| refusal.error.code == "invalid_scope")
}
fn invalid(message: &'static str) -> StorageCredentialsError {
    StorageCredentialsError::InvalidResponse(message)
}
fn origin(value: &str, allow_loopback_http: bool) -> Result<url::Url, StorageCredentialsError> {
    let url = url::Url::parse(value).map_err(|_| invalid("invalid endpoint"))?;
    let loopback = match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        None => false,
    };
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
        || url.host().is_none()
        || !(url.scheme() == "https" || (url.scheme() == "http" && allow_loopback_http && loopback))
    {
        return Err(invalid("endpoint is not an allowed Broker/storage origin"));
    }
    Ok(url)
}
fn prefix(value: &str) -> Result<&str, StorageCredentialsError> {
    let prefix = value.strip_suffix('/').unwrap_or(value);
    if prefix.is_empty()
        || prefix.chars().any(char::is_control)
        || prefix.contains(['\\', ':'])
        || prefix.split('/').any(|s| matches!(s, "" | "." | ".."))
    {
        return Err(invalid("invalid storage prefix"));
    }
    Ok(prefix)
}
fn parse_response(
    bytes: &[u8],
    allow_loopback_http: bool,
    request_timeout: Duration,
) -> Result<BrokerStorage, StorageCredentialsError> {
    let response: CredentialsResponse =
        serde_json::from_slice(bytes).map_err(|_| invalid("malformed response"))?;
    if response.revision == 0
        || [
            &response.access_key_id,
            &response.secret_access_key,
            &response.session_token,
            &response.bucket,
            &response.region,
        ]
        .into_iter()
        .any(|s| s.is_empty() || s.chars().any(char::is_control))
    {
        return Err(invalid("missing credentials, topology or revision"));
    }
    let expires = chrono::DateTime::parse_from_rfc3339(&response.expires_at)
        .map_err(|_| invalid("invalid expiry"))?;
    let remaining = SystemTime::from(expires)
        .duration_since(SystemTime::now())
        .map_err(|_| StorageCredentialsError::Expired)?;
    let expires_at = Instant::now()
        .checked_add(remaining)
        .ok_or_else(|| invalid("expiry is out of range"))?;
    let prefix = prefix(&response.prefix)?.to_owned();
    if let Some(endpoint) = &response.endpoint {
        origin(endpoint, allow_loopback_http)?;
    }
    let endpoint = response.endpoint.clone();
    let copy_if_not_exists = if response.copy_if_not_exists {
        S3CopyIfNotExists::Header("if-none-match".into(), "*".into())
    } else {
        S3CopyIfNotExists::Multipart
    };
    let mut builder = AmazonS3Builder::new()
        .with_client_options(object_store::ClientOptions::new().with_timeout(request_timeout))
        .with_retry(object_store::RetryConfig {
            retry_timeout: request_timeout,
            ..Default::default()
        })
        .with_copy_if_not_exists(copy_if_not_exists.clone())
        .with_bucket_name(&response.bucket)
        .with_region(&response.region)
        .with_access_key_id(&response.access_key_id)
        .with_secret_access_key(&response.secret_access_key)
        .with_token(&response.session_token);
    if let Some(endpoint) = &endpoint {
        builder = builder
            .with_endpoint(endpoint)
            .with_allow_http(endpoint.starts_with("http://"));
    }
    let store = builder.build().map_err(StorageCredentialsError::Storage)?;
    let storage = BrokerStorage {
        store: Arc::new(store),
        bucket: response.bucket.clone(),
        region: response.region.clone(),
        endpoint,
        prefix,
        revision: response.revision,
        copy_if_not_exists,
        conditional_delete: response.conditional_delete,
        expires_at,
    };
    storage.check()?;
    Ok(storage)
}

pub(crate) async fn broker_credentials(
    service: &Service,
    original: &RequestContext<'_>,
    producer: ProjectId,
    client: &reqwest::Client,
    allow_loopback_http: bool,
) -> Result<BrokerStorage, StorageCredentialsError> {
    let deadline = original
        .snapshot()
        .required_deadline()
        .map_err(StorageCredentialsError::Request)?;
    broker_credentials_for(
        service,
        original,
        StorageScope::Project {
            project_id: producer,
            module: "hub",
        },
        client,
        allow_loopback_http,
        deadline,
        deadline.saturating_duration_since(Instant::now()),
    )
    .await
}

pub(crate) async fn broker_credentials_for(
    service: &Service,
    original: &RequestContext<'_>,
    scope: StorageScope<'_>,
    client: &reqwest::Client,
    allow_loopback_http: bool,
    deadline: Instant,
    request_timeout: Duration,
) -> Result<BrokerStorage, StorageCredentialsError> {
    service.check()?;
    let ServiceBinding::Broker {
        purpose, endpoint, ..
    } = service.binding()
    else {
        return Err(invalid("service binding is not HubRead or HubWrite"));
    };
    if !matches!(
        (*purpose, scope),
        (
            ServicePurpose::HubRead | ServicePurpose::HubWrite,
            StorageScope::Project { module: "hub", .. }
        ) | (
            ServicePurpose::RecordStorage,
            StorageScope::Project {
                module: "memory" | "task" | "answer",
                ..
            } | StorageScope::User {
                module: "memory" | "answer",
                ..
            }
        )
    ) {
        return Err(invalid("storage scope differs from service purpose"));
    }
    let mut endpoint = origin(endpoint, allow_loopback_http)?;
    endpoint.set_path("/v1/s3/credentials");
    let credential = service
        .credential()
        .ok_or_else(|| invalid("authenticated Broker credential required"))?;
    let operation = async {
        service.check()?;
        let mut response = client
            .post(endpoint)
            .bearer_auth(credential)
            .json(&scope.request())
            .send()
            .await
            .map_err(|e| StorageCredentialsError::Transport(e.without_url()))?;
        service.check()?;
        if !response.status().is_success() {
            return Err(refusal(response).await);
        }
        let limit = original.content_limits().max_input_bytes;
        if response
            .content_length()
            .is_some_and(|length| length > limit as u64)
        {
            return Err(invalid("response exceeds request input limit"));
        }
        let mut bytes = Zeroizing::new(Vec::new());
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| StorageCredentialsError::Transport(e.without_url()))?
        {
            service.check()?;
            if bytes
                .len()
                .checked_add(chunk.len())
                .is_none_or(|n| n > limit)
            {
                return Err(invalid("response exceeds request input limit"));
            }
            bytes
                .try_reserve(chunk.len())
                .map_err(|_| invalid("response allocation failed"))?;
            bytes.extend_from_slice(&chunk);
        }
        service.check()?;
        let storage = parse_response(&bytes, allow_loopback_http, request_timeout)?;
        service.check()?;
        storage.check()?;
        Ok(storage)
    };
    tokio::select! {
        biased;
        _ = original.cancellation().cancelled() => Err(StorageCredentialsError::Request(io::Error::new(io::ErrorKind::Interrupted, "storage credentials request cancelled"))),
        _ = tokio::time::sleep_until(deadline.into()) => Err(StorageCredentialsError::Request(io::Error::new(io::ErrorKind::TimedOut, "storage credentials request deadline expired"))),
        result = operation => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::time::Duration;

    fn producer() -> ProjectId {
        "01KSH1CRFFG8Z74B5ZS78WW808".parse().unwrap()
    }
    /// The contract's golden credentials response.
    fn response() -> Value {
        json!({
            "access_key_id":"issued-key", "secret_access_key":"issued-secret", "session_token":"issued-session",
            "expires_at": chrono::DateTime::<chrono::Utc>::from(SystemTime::now()+Duration::from_secs(600)).to_rfc3339(),
            "bucket":"native-bucket", "region":"us-east-1", "endpoint":"http://127.0.0.1:9000",
            "prefix":"tenant/ação%2F/hub/", "conditional_delete":true, "copy_if_not_exists":false,
            "revision":7
        })
    }
    fn parse_bytes(
        bytes: &[u8],
        allow_http: bool,
    ) -> Result<BrokerStorage, StorageCredentialsError> {
        parse_response(bytes, allow_http, Duration::from_secs(30))
    }
    fn parse(value: &Value, allow_http: bool) -> Result<BrokerStorage, StorageCredentialsError> {
        parse_bytes(&serde_json::to_vec(value).unwrap(), allow_http)
    }
    #[test]
    fn record_scopes_use_exact_project_and_user_requests() {
        for module in ["memory", "task", "answer"] {
            let scope = StorageScope::Project {
                project_id: producer(),
                module,
            };
            assert_eq!(
                scope.request(),
                json!({"scope":"project","project_id":producer(),"module":module})
            );
        }
        for module in ["memory", "answer"] {
            let scope = StorageScope::User {
                installation_id: "installation-A",
                module,
            };
            assert_eq!(
                scope.request(),
                json!({"scope":"user","module":module,"installation_id":"installation-A"})
            );
        }
    }
    #[test]
    fn invalid_scope_marks_the_module_unavailable() {
        let body = |code: &str| json!({"error":{"code":code,"message":"m"}}).to_string();
        assert!(invalid_scope(body("invalid_scope").as_bytes()));
        for other in [body("invalid_json"), "invalid_scope".into(), "{}".into()] {
            assert!(!invalid_scope(other.as_bytes()));
        }
        assert_eq!(
            io::Error::from(StorageCredentialsError::ModuleUnavailable).kind(),
            io::ErrorKind::Unsupported
        );
    }
    #[test]
    fn project_response_preserves_topology_and_issued_expiry_without_network() {
        let storage = parse(&response(), true).unwrap();
        assert_eq!(storage.bucket, "native-bucket");
        assert_eq!(storage.region, "us-east-1");
        assert_eq!(storage.endpoint.as_deref(), Some("http://127.0.0.1:9000"));
        assert_eq!(storage.prefix, "tenant/ação%2F/hub");
        assert_eq!(storage.revision, 7);
        storage.check().unwrap();
        let _store = Arc::clone(&storage.store);
        let mut default_aws = response();
        default_aws["endpoint"] = Value::Null;
        assert!(parse(&default_aws, false).unwrap().endpoint.is_none());
        // Building the maintained client is not a claim of IAM or successful object IO.
    }
    #[test]
    fn project_response_preserves_issued_conditional_delete_capability() {
        for supported in [false, true] {
            let mut value = response();
            value["conditional_delete"] = json!(supported);
            let storage = parse(&value, true).unwrap();
            assert_eq!(storage.supports_conditional_delete(), supported);
            storage.check().unwrap();
        }
    }
    #[test]
    fn project_response_requires_unambiguous_boolean_conditional_delete() {
        let mut missing = response();
        missing
            .as_object_mut()
            .unwrap()
            .remove("conditional_delete");
        assert!(matches!(
            parse(&missing, true),
            Err(StorageCredentialsError::InvalidResponse(
                "malformed response"
            ))
        ));
        for invalid in [Value::Null, json!("true"), json!(0), json!([]), json!({})] {
            let mut value = response();
            value["conditional_delete"] = invalid;
            assert!(matches!(
                parse(&value, true),
                Err(StorageCredentialsError::InvalidResponse(
                    "malformed response"
                ))
            ));
        }
        let mut duplicate = serde_json::to_string(&response()).unwrap();
        duplicate.insert_str(1, "\"conditional_delete\":false,");
        assert!(matches!(
            parse_bytes(duplicate.as_bytes(), true),
            Err(StorageCredentialsError::InvalidResponse(
                "malformed response"
            ))
        ));
    }
    #[test]
    fn project_response_rejects_ambiguous_scope_topology_secrets_and_expiry() {
        let value = response();
        for (field, replacement) in [
            ("revision", json!(0)),
            ("revision", json!("7")),
            ("prefixes", json!(["tenant/hub/"])),
            ("access_key_id", json!("")),
            ("secret_access_key", json!("")),
            ("session_token", json!("")),
            ("bucket", json!("")),
            ("region", json!("")),
            ("endpoint", json!("http://remote.example")),
            ("endpoint", json!("https://storage.example/path")),
            ("endpoint", json!("https://user:password@storage.example")),
            ("endpoint", json!("https://storage.example?secret=x")),
            ("endpoint", json!("")),
            ("prefix", json!("")),
            ("prefix", json!(["one"])),
            ("prefix", json!("/foreign")),
            ("prefix", json!("a//b")),
            ("prefix", json!("a/../b")),
            ("prefix", json!("a//")),
            ("expires_at", json!("not-a-date")),
            ("expires_at", json!("2000-01-01T00:00:00Z")),
            ("project_id", json!(producer())),
            ("unknown", json!(true)),
        ] {
            let mut invalid = value.clone();
            invalid[field] = replacement;
            assert!(parse(&invalid, true).is_err(), "field {field} must fail");
        }
        assert!(parse(&value, false).is_err());
        let mut expired = value.clone();
        expired["expires_at"] = json!("2000-01-01T00:00:00Z");
        assert!(matches!(
            parse(&expired, true),
            Err(StorageCredentialsError::Expired)
        ));
        let mut text = serde_json::to_string(&value).unwrap();
        text.insert_str(1, "\"revision\":8,");
        assert!(parse_bytes(text.as_bytes(), true).is_err());
    }

    #[test]
    fn project_response_maps_the_copy_capability_to_a_strategy() {
        for (refuses, expected) in [
            (false, S3CopyIfNotExists::Multipart),
            (
                true,
                S3CopyIfNotExists::Header("if-none-match".into(), "*".into()),
            ),
        ] {
            let mut value = response();
            value["copy_if_not_exists"] = json!(refuses);
            let storage = parse(&value, true).unwrap();
            assert_eq!(
                format!("{:?}", storage.copy_if_not_exists),
                format!("{expected:?}")
            );
        }
        let mut missing = response();
        missing
            .as_object_mut()
            .unwrap()
            .remove("copy_if_not_exists");
        assert!(parse(&missing, true).is_err());
        for invalid in [Value::Null, json!("multipart"), json!(0)] {
            let mut value = response();
            value["copy_if_not_exists"] = invalid;
            assert!(parse(&value, true).is_err());
        }
    }
}
