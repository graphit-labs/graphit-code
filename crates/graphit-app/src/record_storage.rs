//! Authoritative record tables use the selected provider and Broker-issued scopes.
use crate::native_storage_credentials::{StorageScope, broker_credentials_for};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use graphit_auth::{
    Principal, PrincipalKind, RecordStorageScope, RemoteRecordStorage, RoleIssuer, S3Credential,
    Service, ServiceBinding, ServiceMode, ServicePurpose, ServiceUseError,
    broker::{BrokerVerifier, oauth::NativeOAuth},
    profile::{ProfileCredentials, ProfileError, ProviderKind},
    profile_manager::{BrokerRefreshError, NativeProfileManager},
};
use graphit_core::file_lock::Cancellation;
use graphit_daemon::{auth_startup::DaemonAuth, broker_verifiers::BrokerVerifierCache};
use graphit_hub::policy::RequestContext;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    future::Future,
    io,
    pin::Pin,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    provider: String,
    revision: u64,
    standalone: bool,
    identity: [u8; 32],
    scope: String,
}
struct SessionEntry {
    storage: RemoteRecordStorage,
    refresh_at: Option<Instant>,
}
impl SessionEntry {
    fn new(storage: RemoteRecordStorage, margin: Duration) -> Self {
        let now = Instant::now();
        let refresh_at = storage
            .expires_at
            .map(|expiry| expiry - margin.min(expiry.saturating_duration_since(now) / 10));
        Self {
            storage,
            refresh_at,
        }
    }
    fn reusable(&self) -> bool {
        self.storage.check().is_ok() && self.refresh_at.is_none_or(|at| Instant::now() < at)
    }
}
type Session = Arc<tokio::sync::Mutex<Option<SessionEntry>>>;

pub(crate) struct RecordStorageResolver {
    client: reqwest::Client,
    verifiers: Option<Arc<BrokerVerifierCache>>,
    allow_loopback_http: bool,
    request_timeout: Duration,
    sessions: Mutex<BTreeMap<Key, Session>>,
    auth: Weak<DaemonAuth>,
    content: graphit_hub::native::ContentLimits,
    refresh: tokio::sync::Mutex<()>,
    #[cfg(test)]
    pub(crate) refresh_waiter: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
}
impl RecordStorageResolver {
    pub(crate) fn new(
        client: reqwest::Client,
        verifiers: Option<Arc<BrokerVerifierCache>>,
        allow_loopback_http: bool,
        request_timeout: Duration,
        auth: Weak<DaemonAuth>,
        content: graphit_hub::native::ContentLimits,
    ) -> Self {
        Self {
            client,
            verifiers,
            allow_loopback_http,
            request_timeout,
            sessions: Mutex::new(BTreeMap::new()),
            auth,
            content,
            refresh: tokio::sync::Mutex::new(()),
            #[cfg(test)]
            refresh_waiter: Mutex::new(None),
        }
    }

    /// The record storage service of `principal`, or `None` when its records stay local.
    fn service(
        &self,
        auth: &DaemonAuth,
        principal: &Principal,
        scope: &RecordStorageScope,
    ) -> Result<Option<Service>, ServiceUseError> {
        let broker_user = matches!(
            principal.kind(),
            PrincipalKind::Web { .. } | PrincipalKind::Incoming { .. }
        );
        // The private local USER namespace never leaves the installation.
        if matches!(scope, RecordStorageScope::User { .. })
            && matches!(
                principal.kind(),
                PrincipalKind::Runtime | PrincipalKind::Local { .. }
            )
        {
            return Ok(None);
        }
        let snapshot = auth.issuer().store().load()?;
        let document = snapshot.document();
        let provider = if broker_user {
            document
                .provider(principal.provider().ok_or(ServiceUseError::WrongMode)?)
                .ok_or(ProfileError::Missing)?
        } else {
            match document.active() {
                Ok((provider, _)) => provider,
                Err(ProfileError::NoActive) => return Ok(None),
                Err(error) => return Err(error.into()),
            }
        };
        let remote = match provider.config().kind {
            ProviderKind::Local { .. } => provider.config().s3.bucket.is_some(),
            ProviderKind::Broker(_) => true,
        };
        if !remote {
            return Ok(None);
        }
        auth.issuer()
            .service(principal, ServicePurpose::RecordStorage)
            .map(Some)
    }

    async fn open(
        &self,
        principal: &Principal,
        scope: &RecordStorageScope,
        request: &RequestContext<'_>,
        deadline: Instant,
    ) -> io::Result<Option<RemoteRecordStorage>> {
        let auth = self.auth.upgrade().ok_or(io::ErrorKind::NotConnected)?;
        let service = match self.service(&auth, principal, scope) {
            Ok(Some(service)) => service,
            Ok(None) => return Ok(None),
            Err(ServiceUseError::NeedsRefresh) => {
                self.renew(&auth, principal, scope, request, deadline)
                    .await?;
                match self.service(&auth, principal, scope) {
                    Ok(Some(service)) => service,
                    Ok(None) => return Ok(None),
                    Err(error) => return Err(io::Error::other(error)),
                }
            }
            Err(error) => return Err(io::Error::other(error)),
        };
        service.check().map_err(io::Error::other)?;
        let standalone = match service.binding() {
            ServiceBinding::Broker { .. } => false,
            ServiceBinding::StandaloneS3 { .. } => true,
            _ => return Err(io::ErrorKind::PermissionDenied.into()),
        };
        // A valid descriptor explicitly disabling S3 is the sole Broker-to-local path.
        if matches!(
            service.mode(),
            ServiceMode::BrokerNative | ServiceMode::BrokerIncoming | ServiceMode::BrokerKey
        ) {
            let verifier = self
                .verifiers
                .as_ref()
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::NotConnected,
                        "record storage Broker discovery is not configured",
                    )
                })?
                .get(&service)
                .map_err(io::Error::other)?;
            let metadata = verifier
                .metadata(graphit_auth::broker::BrokerRequestContext::new(
                    request.snapshot(),
                ))
                .await
                .map_err(io::Error::other)?;
            if !metadata.storage_enabled() {
                return Ok(None);
            }
        }
        let user_namespace = match scope {
            RecordStorageScope::User { .. } => Some(
                principal
                    .user_identity()
                    .map_err(io::Error::other)?
                    .namespace_key(),
            ),
            RecordStorageScope::Project { .. } => None,
        };
        let explicit_expiry = if standalone {
            standalone_expiry(&auth, &service)?
        } else {
            None
        };
        let key = Key {
            provider: service.provider().to_owned(),
            revision: service.provider_revision(),
            standalone,
            identity: identity(&service, explicit_expiry)?,
            scope: scope_key(scope, user_namespace.as_deref())?,
        };
        let session = {
            let mut sessions = self
                .sessions
                .lock()
                .map_err(|_| io::Error::other("record storage session cache poisoned"))?;
            if let Some(session) = sessions.get(&key) {
                Arc::clone(session)
            } else {
                // Only a new scope needs cache maintenance. Active callers keep
                // their Arc; no background polling or per-operation corpus work.
                sessions.retain(|observed, session| {
                    (observed.provider != key.provider
                        || (observed.revision == key.revision
                            && !(key.standalone
                                && observed.standalone
                                && observed.identity != key.identity)))
                        && session.try_lock().map_or(true, |entry| {
                            entry
                                .as_ref()
                                .is_none_or(|entry| entry.storage.check().is_ok())
                        })
                });
                let session = Arc::new(tokio::sync::Mutex::new(None));
                sessions.insert(key, Arc::clone(&session));
                session
            }
        };
        let mut cached = session.lock().await;
        if let Some(entry) = cached.as_ref().filter(|entry| entry.reusable()) {
            return Ok(Some(entry.storage.clone()));
        }
        let remote = if standalone {
            self.standalone(
                &service,
                scope,
                user_namespace.as_deref(),
                explicit_expiry.map(expiry_instant).transpose()?,
                deadline,
            )
            .await?
        } else {
            let request_scope = match scope {
                RecordStorageScope::Project { project_id, module } => StorageScope::Project {
                    project_id: *project_id,
                    module,
                },
                RecordStorageScope::User {
                    installation_id,
                    module,
                } => StorageScope::User {
                    installation_id: installation_id.as_str(),
                    module,
                },
            };
            let storage = broker_credentials_for(
                &service,
                request,
                request_scope,
                &self.client,
                self.allow_loopback_http,
                deadline,
                self.request_timeout,
            )
            .await
            .map_err(io::Error::from)?;
            // The Broker answers with the route's base prefix; the scope root lies below it.
            let prefix = format!(
                "{}/{}",
                storage.prefix,
                broker_root(scope, user_namespace.as_deref())?
            );
            RemoteRecordStorage {
                corpus_key: corpus_key(
                    storage.endpoint.as_deref(),
                    &table_uri(&storage.bucket, &prefix)?,
                ),
                uri: table_uri(&storage.bucket, &prefix)?,
                credentials: Arc::clone(storage.store.credentials()),
                storage_options: storage_options(
                    &storage.region,
                    storage.endpoint.as_deref(),
                    &storage.copy_if_not_exists,
                    self.request_timeout,
                ),
                expires_at: Some(storage.expires_at()),
            }
        };
        remote.check()?;
        *cached = Some(SessionEntry::new(remote.clone(), service.refresh_margin()));
        Ok(Some(remote))
    }

    /// Rotate the active Native Broker profile's tokens once; concurrent callers wait and
    /// reuse a rotation another caller already published.
    async fn renew(
        &self,
        auth: &DaemonAuth,
        principal: &Principal,
        scope: &RecordStorageScope,
        request: &RequestContext<'_>,
        deadline: Instant,
    ) -> io::Result<()> {
        let _refresh = self.lock_refresh(request, deadline).await?;
        if !matches!(
            self.service(auth, principal, scope),
            Err(ServiceUseError::NeedsRefresh)
        ) {
            return Ok(());
        }
        let snapshot = auth.issuer().store().load().map_err(io::Error::other)?;
        let (provider, _) = snapshot.document().active().map_err(io::Error::other)?;
        let ProviderKind::Broker(binding) = &provider.config().kind else {
            return Err(io::Error::other(ServiceUseError::WrongMode));
        };
        let verifier = self
            .verifiers
            .as_ref()
            .ok_or(io::ErrorKind::NotConnected)?
            .get_native(binding, provider.revision())
            .map_err(io::Error::other)?;
        refresh_native(auth.issuer(), &verifier, request).await
    }

    async fn lock_refresh(
        &self,
        request: &RequestContext<'_>,
        deadline: Instant,
    ) -> io::Result<tokio::sync::MutexGuard<'_, ()>> {
        request.check().map_err(io::Error::other)?;
        #[cfg(test)]
        if let Some(waiter) = self.refresh_waiter.lock().unwrap().take() {
            assert!(self.refresh.try_lock().is_err(), "another renewal is held");
            waiter.send(()).expect("refresh waiter observed");
        }
        let guard = tokio::select! {
            state = self.refresh.lock() => state,
            () = request.cancellation().cancelled() => return Err(io::ErrorKind::Interrupted.into()),
            () = tokio::time::sleep_until(deadline.into()) => return Err(io::ErrorKind::TimedOut.into()),
        };
        request.check().map_err(io::Error::other)?;
        Ok(guard)
    }

    async fn standalone(
        &self,
        service: &Service,
        scope: &RecordStorageScope,
        user_namespace: Option<&str>,
        explicit_expiry: Option<Instant>,
        deadline: Instant,
    ) -> io::Result<RemoteRecordStorage> {
        let s3 = service
            .standalone_s3()
            .ok_or(io::ErrorKind::PermissionDenied)?;
        if matches!(s3.credential, S3Credential::Anonymous) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "record storage requires authenticated S3 credentials",
            ));
        }
        let bucket = s3
            .location
            .bucket
            .as_deref()
            .ok_or(io::ErrorKind::InvalidInput)?
            .to_owned();
        let storage = crate::remote_file_install::storage::open(
            service,
            self.allow_loopback_http,
            deadline,
            self.request_timeout,
        )
        .await?;
        let suffix = match scope {
            RecordStorageScope::Project { project_id, module } => {
                format!("projects/{project_id}/{module}")
            }
            RecordStorageScope::User {
                installation_id,
                module,
            } => format!(
                "users/{}/{}/{module}",
                installation_id.as_str(),
                user_namespace.ok_or(io::ErrorKind::PermissionDenied)?
            ),
        };
        let prefix = if storage.prefix.is_empty() {
            suffix
        } else {
            format!("{}/{suffix}", storage.prefix)
        };
        Ok(RemoteRecordStorage {
            corpus_key: corpus_key(
                s3.location.endpoint.as_deref(),
                &table_uri(&bucket, &prefix)?,
            ),
            uri: table_uri(&bucket, &prefix)?,
            credentials: Arc::clone(storage.store.credentials()),
            storage_options: storage_options(
                &storage.region,
                s3.location.endpoint.as_deref(),
                &object_store::aws::S3CopyIfNotExists::Multipart,
                self.request_timeout,
            ),
            expires_at: storage.expires_at.or(explicit_expiry),
        })
    }
}

/// The configured expiry (Unix seconds) of the Local S3 keys a standalone service uses.
fn standalone_expiry(auth: &DaemonAuth, service: &Service) -> io::Result<Option<i64>> {
    let Some(profile) = service.profile() else {
        return Ok(None);
    };
    let snapshot = auth.issuer().store().load().map_err(io::Error::other)?;
    let Some(ProfileCredentials::Local(keys)) = snapshot
        .document()
        .profile(profile)
        .and_then(|profile| profile.data())
        .map(|data| &data.credentials)
    else {
        return Ok(None);
    };
    Ok(keys.s3.as_ref().and_then(|s3| s3.expires_at))
}
fn expiry_instant(seconds: i64) -> io::Result<Instant> {
    let seconds = u64::try_from(seconds).map_err(|_| io::ErrorKind::InvalidData)?;
    let remaining = UNIX_EPOCH
        .checked_add(Duration::from_secs(seconds))
        .ok_or(io::ErrorKind::InvalidData)?
        .duration_since(SystemTime::now())
        .map_err(|_| io::ErrorKind::PermissionDenied)?;
    Ok(Instant::now()
        .checked_add(remaining)
        .ok_or(io::ErrorKind::InvalidData)?)
}

/// Rotate the active Native Broker profile's tokens through its `verifier`.
pub(crate) async fn refresh_native(
    issuer: &RoleIssuer,
    verifier: &BrokerVerifier,
    request: &RequestContext<'_>,
) -> io::Result<()> {
    let oauth = NativeOAuth::new(
        verifier,
        crate::admin_auth::oauth_limits(request.content_limits()),
    )
    .map_err(io::Error::other)?;
    let owner = issuer.installation_principal();
    let manager = NativeProfileManager::new(issuer, &owner, request).map_err(io::Error::other)?;
    let now = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_secs(),
    )
    .map_err(io::Error::other)?;
    manager
        .refresh_broker(&oauth, now)
        .await
        .map_err(refresh_error)?;
    request.check().map_err(io::Error::other)
}

fn refresh_error(error: BrokerRefreshError) -> io::Error {
    use graphit_auth::{
        broker::{BrokerError, oauth::NativeErrorKind},
        profile_manager::BrokerRefreshErrorKind,
    };
    let kind = match error.kind() {
        BrokerRefreshErrorKind::OAuth(NativeErrorKind::Broker(BrokerError::Cancelled)) => {
            io::ErrorKind::Interrupted
        }
        BrokerRefreshErrorKind::OAuth(NativeErrorKind::Broker(BrokerError::Deadline)) => {
            io::ErrorKind::TimedOut
        }
        _ => io::ErrorKind::PermissionDenied,
    };
    io::Error::new(kind, error)
}

impl graphit_auth::RecordStorageResolver for RecordStorageResolver {
    fn resolve<'a>(
        &'a self,
        principal: &'a Principal,
        scope: RecordStorageScope,
    ) -> Pin<Box<dyn Future<Output = io::Result<Option<RemoteRecordStorage>>> + Send + 'a>> {
        Box::pin(async move {
            let cancellation = Cancellation::default();
            let deadline = Instant::now()
                .checked_add(self.request_timeout)
                .filter(|_| !self.request_timeout.is_zero())
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "invalid record storage request timeout",
                    )
                })?;
            let request = RequestContext::new(self.content, &cancellation, deadline)
                .map_err(io::Error::other)?;
            wait_storage(
                &request,
                deadline,
                self.open(principal, &scope, &request, deadline),
            )
            .await
        })
    }
}

/// Expiration stops only this borrowing operation, never its caller's service.
/// A dropped native rotation keeps the issuer's actual uncertain token epoch.
async fn wait_storage<T>(
    request: &RequestContext<'_>,
    deadline: Instant,
    operation: impl Future<Output = io::Result<T>>,
) -> io::Result<T> {
    tokio::pin!(operation);
    tokio::select! {
        biased;
        () = request.cancellation().cancelled() => Err(io::Error::new(
            io::ErrorKind::Interrupted, "record storage request cancelled",
        )),
        () = tokio::time::sleep_until(deadline.into()) => Err(io::Error::new(
            io::ErrorKind::TimedOut, "record storage request deadline expired",
        )),
        result = &mut operation => result,
    }
}

fn scope_key(scope: &RecordStorageScope, user_namespace: Option<&str>) -> io::Result<String> {
    Ok(match scope {
        RecordStorageScope::Project { project_id, module } => {
            format!("project/{project_id}/{module}")
        }
        RecordStorageScope::User {
            installation_id,
            module,
        } => format!(
            "user/{}/{}/{module}",
            installation_id.as_str(),
            user_namespace.ok_or(io::ErrorKind::PermissionDenied)?
        ),
    })
}

/// The credential a cached session was issued under. Rotating a standalone key evicts
/// its obsolete clients; one Broker subject can hold tokens for different clients.
fn identity(service: &Service, explicit_expiry: Option<i64>) -> io::Result<[u8; 32]> {
    let mut hash = Sha256::new();
    if let Some(s3) = service.standalone_s3() {
        match &s3.credential {
            S3Credential::Keys {
                access_key_id,
                secret_access_key,
                session_token,
            } => {
                use secrecy::ExposeSecret;
                for part in [
                    Some(access_key_id),
                    Some(secret_access_key),
                    session_token.as_ref(),
                ] {
                    if let Some(part) = part {
                        hash.update((part.expose_secret().len() as u64).to_be_bytes());
                        hash.update(part.expose_secret().as_bytes());
                    } else {
                        hash.update(0_u64.to_be_bytes());
                    }
                }
                hash.update(explicit_expiry.unwrap_or_default().to_be_bytes());
            }
            S3Credential::AwsChain { profile } => {
                if let Some(profile) = profile {
                    hash.update(profile.as_bytes());
                }
            }
            S3Credential::Anonymous => return Err(io::ErrorKind::PermissionDenied.into()),
        }
    } else {
        let credential = service
            .credential()
            .ok_or(io::ErrorKind::PermissionDenied)?;
        hash.update((credential.len() as u64).to_be_bytes());
        hash.update(credential.as_bytes());
    }
    Ok(hash.finalize().into())
}
fn storage_options(
    region: &str,
    endpoint: Option<&str>,
    copy: &object_store::aws::S3CopyIfNotExists,
    timeout: Duration,
) -> Arc<std::collections::HashMap<String, String>> {
    // Match the SDK's ordinary path-style AWS endpoint when none was announced.
    // Set both endpoint keys: its service-specific key takes precedence and must
    // not be inherited from the machine's AWS environment or profile.
    let endpoint = endpoint
        .map(str::to_owned)
        .unwrap_or_else(|| format!("https://s3.{region}.amazonaws.com"));
    let allow_http = endpoint.starts_with("http://").to_string();
    Arc::new(std::collections::HashMap::from([
        ("aws_region".into(), region.into()),
        ("aws_endpoint".into(), endpoint.clone()),
        ("aws_endpoint_url_s3".into(), endpoint),
        ("aws_allow_http".into(), allow_http.clone()),
        ("allow_http".into(), allow_http),
        ("aws_skip_signature".into(), "false".into()),
        ("aws_unsigned_payload".into(), "false".into()),
        ("aws_virtual_hosted_style_request".into(), "false".into()),
        ("aws_s3_express".into(), "false".into()),
        ("aws_conditional_put".into(), "etag".into()),
        ("aws_copy_if_not_exists".into(), copy.to_string()),
        ("aws_timeout".into(), format!("{}ms", timeout.as_millis())),
        ("client_retry_timeout".into(), timeout.as_secs().to_string()),
    ]))
}
fn corpus_key(endpoint: Option<&str>, uri: &str) -> String {
    let mut hash = Sha256::new();
    for value in [endpoint.unwrap_or(""), uri] {
        hash.update((value.len() as u64).to_be_bytes());
        hash.update(value.as_bytes());
    }
    URL_SAFE_NO_PAD.encode(hash.finalize())
}
/// The object root the Broker grants for a record scope, below its base prefix.
fn broker_root(scope: &RecordStorageScope, user_namespace: Option<&str>) -> io::Result<String> {
    Ok(match scope {
        RecordStorageScope::Project { project_id, module } => {
            format!("v1/projects/{project_id}/corpora/{module}")
        }
        RecordStorageScope::User {
            installation_id,
            module,
        } => format!(
            "v1/installations/{}/users/{}/corpora/{module}",
            installation_id.as_str(),
            user_namespace.ok_or(io::ErrorKind::PermissionDenied)?
        ),
    })
}
fn table_uri(bucket: &str, prefix: &str) -> io::Result<String> {
    let mut uri =
        url::Url::parse(&format!("s3://{bucket}/")).map_err(|_| io::ErrorKind::InvalidData)?;
    if uri.host_str() != Some(bucket)
        || !uri.username().is_empty()
        || uri.password().is_some()
        || uri.port().is_some()
        || uri.path() != "/"
        || uri.query().is_some()
        || uri.fragment().is_some()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid S3 bucket",
        ));
    }
    uri.path_segments_mut()
        .map_err(|_| io::ErrorKind::InvalidData)?
        .clear()
        .extend(prefix.split('/').filter(|segment| !segment.is_empty()))
        .push("index.lance");
    Ok(uri.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn content() -> graphit_hub::native::ContentLimits {
        graphit_hub::policy::HubResourcePolicy::resolve(
            &graphit_core::config::ConfigSnapshot::new(&graphit_core::brand::Brand::default(), [])
                .unwrap(),
        )
        .unwrap()
        .content()
    }

    #[tokio::test]
    async fn storage_deadline_drops_operation_without_cancelling_service_or_sibling() {
        let cancel = graphit_core::file_lock::Cancellation::default();
        let request = graphit_hub::policy::RequestContext::service(content(), &cancel).unwrap();
        let (held, mut dropped) = tokio::sync::oneshot::channel::<()>();
        let mut operation = Box::pin(async move {
            let _held = held;
            std::future::pending::<io::Result<()>>().await
        });
        // Start this same future before expiring its observer; no clock race or sleep.
        std::future::poll_fn(|cx| {
            assert!(operation.as_mut().poll(cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        let error = tokio::time::timeout(
            Duration::from_secs(1),
            wait_storage(&request, Instant::now(), operation),
        )
        .await
        .expect("storage expiration must not drain an indefinitely pending operation")
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(
            matches!(
                dropped.try_recv(),
                Err(tokio::sync::oneshot::error::TryRecvError::Closed)
            ),
            "the pending operation must be dropped"
        );
        assert!(!cancel.is_cancelled());
        request.check().unwrap();
        let sibling = wait_storage(&request, Instant::now() + Duration::from_secs(1), async {
            request.check().map_err(io::Error::other)?;
            Ok(42)
        })
        .await
        .unwrap();
        assert_eq!(sibling, 42);
    }

    #[tokio::test]
    async fn storage_observes_original_cancellation_without_draining_pending_operation() {
        let cancel = graphit_core::file_lock::Cancellation::default();
        let request = graphit_hub::policy::RequestContext::service(content(), &cancel).unwrap();
        let (held, mut dropped) = tokio::sync::oneshot::channel::<()>();
        let operation = async move {
            let _held = held;
            std::future::pending::<io::Result<()>>().await
        };
        cancel.cancel();
        let error = tokio::time::timeout(
            Duration::from_secs(1),
            wait_storage(&request, Instant::now() + Duration::from_secs(1), operation),
        )
        .await
        .expect("original cancellation must not drain a pending operation")
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert!(matches!(
            dropped.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed)
        ));
        assert!(cancel.is_cancelled());
        assert!(request.check().is_err());
    }

    #[test]
    fn sdk_options_pin_authorized_transport_and_conditional_commits() {
        for (endpoint, expected) in [
            (None, "https://s3.eu-west-1.amazonaws.com"),
            (Some("http://127.0.0.1:9999"), "http://127.0.0.1:9999"),
        ] {
            let options = storage_options(
                "eu-west-1",
                endpoint,
                &object_store::aws::S3CopyIfNotExists::Multipart,
                Duration::from_secs(17),
            );
            assert_eq!(options["aws_endpoint"], expected);
            assert_eq!(options["aws_endpoint_url_s3"], expected);
            let mut effective = lance_io::object_store::StorageOptions(options.as_ref().clone());
            effective.with_env_s3();
            let effective = effective.as_s3_options();
            use object_store::aws::AmazonS3ConfigKey as Key;
            assert_eq!(effective[&Key::S3Endpoint], expected);
            assert_eq!(effective[&Key::SkipSignature], "false");
            assert_eq!(effective[&Key::ConditionalPut], "etag");
            assert_eq!(effective[&Key::Region], "eu-west-1");
        }
    }
    #[test]
    fn broker_roots_match_the_scopes_the_broker_grants() {
        let project_id: graphit_core::project_identity::ProjectId =
            "01ARZ3NDEKTSV4RRFFQ69G5FAV".parse().unwrap();
        let project = RecordStorageScope::Project {
            project_id,
            module: "task",
        };
        assert_eq!(
            broker_root(&project, None).unwrap(),
            "v1/projects/01ARZ3NDEKTSV4RRFFQ69G5FAV/corpora/task"
        );
        let answers = RecordStorageScope::Project {
            project_id,
            module: "answer",
        };
        assert_eq!(
            broker_root(&answers, None).unwrap(),
            "v1/projects/01ARZ3NDEKTSV4RRFFQ69G5FAV/corpora/answer"
        );
        assert_eq!(
            scope_key(&answers, None).unwrap(),
            "project/01ARZ3NDEKTSV4RRFFQ69G5FAV/answer"
        );
        let installation =
            graphit_core::installation_identity::InstallationId::new("laptop-1").unwrap();
        for module in ["memory", "answer"] {
            let user = RecordStorageScope::User {
                installation_id: installation.clone(),
                module,
            };
            assert_eq!(
                broker_root(&user, Some("ab12")).unwrap(),
                format!("v1/installations/laptop-1/users/ab12/corpora/{module}")
            );
            assert_eq!(
                scope_key(&user, Some("ab12")).unwrap(),
                format!("user/laptop-1/ab12/{module}")
            );
            assert_eq!(
                broker_root(&user, None).unwrap_err().kind(),
                io::ErrorKind::PermissionDenied
            );
        }
        // One USER namespace holds one cached session per corpus.
        let memory = RecordStorageScope::User {
            installation_id: installation.clone(),
            module: "memory",
        };
        let answer = RecordStorageScope::User {
            installation_id: installation,
            module: "answer",
        };
        assert_ne!(
            scope_key(&memory, Some("ab12")).unwrap(),
            scope_key(&answer, Some("ab12")).unwrap()
        );
    }
    #[test]
    fn table_uri_preserves_literal_unicode_percent_and_segments() {
        let uri = table_uri("record-bucket", "tenant/a%2Fb/ação space/task").unwrap();
        assert_eq!(
            uri,
            "s3://record-bucket/tenant/a%252Fb/a%C3%A7%C3%A3o%20space/task/index.lance"
        );
        assert!(table_uri("other/path", "x").is_err());
        assert!(table_uri("user@other", "x").is_err());
        let table = "s3://record-bucket/module/index.lance";
        assert_eq!(
            corpus_key(Some("https://s3.example"), table),
            corpus_key(Some("https://s3.example"), table)
        );
        assert_ne!(
            corpus_key(Some("https://s3-a.example"), table),
            corpus_key(Some("https://s3-b.example"), table)
        );
        assert_ne!(
            corpus_key(None, table),
            corpus_key(None, "s3://record-bucket/other/index.lance")
        );
    }
    #[test]
    fn cached_session_refreshes_before_issued_expiry_without_inventing_ttl() {
        let expires = Instant::now() + Duration::from_secs(10);
        let storage = RemoteRecordStorage {
            corpus_key: corpus_key(None, "s3://bucket/module/index.lance"),
            uri: "s3://bucket/module/index.lance".into(),
            credentials: Arc::new(object_store::StaticCredentialProvider::new(
                object_store::aws::AwsCredential {
                    key_id: "test".into(),
                    secret_key: "test".into(),
                    token: None,
                },
            )),
            storage_options: storage_options(
                "us-east-1",
                None,
                &object_store::aws::S3CopyIfNotExists::Multipart,
                Duration::from_secs(30),
            ),
            expires_at: Some(expires),
        };
        let entry = SessionEntry::new(storage, Duration::from_secs(30));
        let refresh = entry.refresh_at.unwrap();
        assert!(refresh < expires);
        assert!(refresh >= expires - Duration::from_secs(1));
        assert!(entry.reusable());
        let permanent = SessionEntry::new(
            RemoteRecordStorage {
                expires_at: None,
                ..entry.storage.clone()
            },
            Duration::from_secs(30),
        );
        assert!(permanent.refresh_at.is_none());
        assert!(permanent.reusable());
        let expired = SessionEntry::new(
            RemoteRecordStorage {
                expires_at: Some(Instant::now() - Duration::from_secs(1)),
                ..entry.storage
            },
            Duration::from_secs(30),
        );
        assert!(!expired.reusable());
    }
}
