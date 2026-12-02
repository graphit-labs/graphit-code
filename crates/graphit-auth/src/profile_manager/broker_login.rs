//! Broker login: Authorization Code with PKCE through a loopback redirect, or the device flow.
use super::{NativeProfileManager, ProfileManagerError};
use crate::{
    broker::{
        BrokerRequestContext, VerifiedNativeLogin,
        oauth::{
            FinalNativeTokens, NativeError, NativeErrorKind, NativeOAuth, PendingLogin,
            RemoteEffect,
            device::{DeviceInstructions, FinalDeviceTokens, PendingDeviceLogin},
        },
    },
    profile::{
        BrokerDeviceMetadata, BrokerDeviceProfileData, BrokerDeviceTokens, OidcTokens,
        ProfileCredentials, ProfileData, ProfileError, ProviderKind, Secret, valid_name,
    },
    store::{AuthPublicationEffect, AuthStoreError},
};
use graphit_core::file_io::SnapshotContext;
use hyper::{Request, Response, StatusCode, body::Incoming, header, server::conn::http1};
use secrecy::{SecretString, zeroize::Zeroizing};
use std::{
    convert::Infallible,
    fmt,
    future::Future,
    io,
    net::SocketAddr,
    sync::{Arc, Mutex},
};
use tokio::net::TcpListener;

/// Which profile to create or replace, on which Broker provider.
pub struct BrokerLoginSelection<'a> {
    pub profile: &'a str,
    pub provider: &'a str,
    pub s3_disabled: bool,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BrokerLoginErrorKind {
    Manager(ProfileManagerError),
    OAuth(NativeErrorKind),
    ServiceMismatch,
    IdentityMismatch,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BrokerLoginError {
    kind: BrokerLoginErrorKind,
    remote: RemoteEffect,
}
impl BrokerLoginError {
    pub fn kind(self) -> BrokerLoginErrorKind {
        self.kind
    }
    pub fn remote_effect(self) -> RemoteEffect {
        self.remote
    }
    fn native(error: NativeError) -> Self {
        Self {
            kind: BrokerLoginErrorKind::OAuth(error.kind()),
            remote: error.effect(),
        }
    }
}
impl fmt::Display for BrokerLoginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            BrokerLoginErrorKind::Manager(error) => error.fmt(f),
            BrokerLoginErrorKind::OAuth(kind) => write!(f, "native Broker login failed: {kind:?}"),
            BrokerLoginErrorKind::ServiceMismatch => f.write_str("Broker login service mismatch"),
            BrokerLoginErrorKind::IdentityMismatch => f.write_str("Broker login identity mismatch"),
        }
    }
}
impl std::error::Error for BrokerLoginError {}
fn before(kind: BrokerLoginErrorKind) -> BrokerLoginError {
    BrokerLoginError {
        kind,
        remote: RemoteEffect::NotSent,
    }
}
fn after(kind: BrokerLoginErrorKind) -> BrokerLoginError {
    BrokerLoginError {
        kind,
        remote: RemoteEffect::MayHaveApplied,
    }
}
fn profile(error: ProfileError) -> BrokerLoginErrorKind {
    BrokerLoginErrorKind::Manager(ProfileManagerError::Store(AuthStoreError::Profile(error)))
}
fn store(error: AuthStoreError) -> BrokerLoginErrorKind {
    BrokerLoginErrorKind::Manager(ProfileManagerError::Store(error))
}

impl<'a> NativeProfileManager<'a> {
    /// The selected provider must be a Broker provider served by `oauth`'s verifier.
    fn check_selection(
        &self,
        oauth: &NativeOAuth<'_>,
        selection: &BrokerLoginSelection<'_>,
        device: bool,
    ) -> Result<(), BrokerLoginError> {
        for name in [selection.profile, selection.provider] {
            valid_name(name).map_err(|e| before(profile(e)))?;
        }
        let snapshot = self.issuer.store().load().map_err(|e| before(store(e)))?;
        let provider = snapshot
            .document()
            .provider(selection.provider)
            .ok_or_else(|| before(profile(ProfileError::Missing)))?;
        let ProviderKind::Broker(config) = &provider.config().kind else {
            return Err(before(profile(ProfileError::InvalidDocument)));
        };
        if device && config.mcp_resource.is_some() {
            return Err(before(profile(ProfileError::InvalidDocument)));
        }
        let resource = if device {
            None
        } else {
            config.mcp_resource.as_deref()
        };
        if !oauth.matches_provider(&config.endpoint, resource, provider.revision()) {
            return Err(before(BrokerLoginErrorKind::ServiceMismatch));
        }
        Ok(())
    }
    fn context(&self) -> BrokerRequestContext<'a> {
        BrokerRequestContext::new(self.request.snapshot())
    }
    fn provider_revision(&self, provider: &str) -> Result<u64, BrokerLoginErrorKind> {
        let snapshot = self.issuer.store().load().map_err(store)?;
        snapshot
            .document()
            .provider(provider)
            .map(|p| p.revision())
            .ok_or_else(|| profile(ProfileError::Missing))
    }

    /// Start a login whose browser redirect returns to `redirect`.
    pub async fn begin_broker_login(
        &self,
        oauth: &'a NativeOAuth<'a>,
        selection: BrokerLoginSelection<'a>,
        redirect: &str,
    ) -> Result<ManagedBrokerLogin<'a>, BrokerLoginError> {
        self.check_selection(oauth, &selection, false)?;
        let pending = oauth
            .begin(redirect, self.context())
            .await
            .map_err(BrokerLoginError::native)?;
        Ok(ManagedBrokerLogin {
            pending,
            oauth,
            selection,
            context: self.context(),
        })
    }

    /// Exchange the callback, verify the tokens and store the active profile.
    pub async fn finish_broker_login(
        &self,
        login: ManagedBrokerLogin<'a>,
        callback: &str,
        now: i64,
    ) -> Result<AuthPublicationEffect, BrokerLoginError> {
        let ManagedBrokerLogin {
            pending,
            oauth,
            selection,
            ..
        } = login;
        let context = self.context();
        let tokens = oauth
            .exchange(pending, callback, context)
            .await
            .map_err(BrokerLoginError::native)?;
        let revision = self.provider_revision(selection.provider).map_err(after)?;
        let data = login_profile(&tokens, &selection, revision, context).map_err(after)?;
        let name = selection.profile;
        self.issuer
            .store()
            .mutate(|doc| {
                doc.replace_profile_data(data, now)?;
                doc.activate(name)
            })
            .map_err(|e| after(store(e)))
    }

    /// Start a login whose redirect is received by a local listener bound to `config.bind`.
    pub async fn begin_interactive_broker_login(
        &self,
        oauth: &'a NativeOAuth<'a>,
        selection: BrokerLoginSelection<'a>,
        config: InteractiveLoginConfig<'_>,
    ) -> Result<ManagedInteractiveBrokerLogin<'a>, InteractiveLoginError> {
        if !config.bind.ip().is_loopback()
            || !config.callback_path.starts_with('/')
            || config.callback_path.starts_with("//")
            || config.callback_path.contains(['?', '#'])
            || config.callback_path.len() > config.limits.target_bytes
        {
            return Err(InteractiveTransportError::InvalidPolicy.into());
        }
        self.check_selection(oauth, &selection, false)?;
        let original = self.request.snapshot();
        let listener = within(original, TcpListener::bind(config.bind)).await?;
        let address = listener
            .local_addr()
            .map_err(|_| InteractiveTransportError::Io)?;
        let origin = format!("http://{address}");
        let redirect = format!("{origin}{}", config.callback_path);
        if redirect.len() > config.limits.callback_bytes {
            return Err(InteractiveTransportError::Limit.into());
        }
        let login = self.begin_broker_login(oauth, selection, &redirect).await?;
        Ok(ManagedInteractiveBrokerLogin {
            listener,
            authority: if address.port() == 80 {
                origin
                    .trim_start_matches("http://")
                    .trim_end_matches(":80")
                    .into()
            } else {
                address.to_string()
            },
            origin,
            path: config.callback_path.to_owned(),
            limits: config.limits,
            original,
            manager: self.clone_ref(),
            login,
        })
    }
    fn clone_ref(&self) -> NativeProfileManager<'a> {
        NativeProfileManager {
            issuer: self.issuer,
            request: self.request,
        }
    }

    /// Start a device-flow login; show [`ManagedDeviceBrokerLogin::instructions`] to the user.
    pub async fn begin_device_broker_login(
        &self,
        oauth: &'a NativeOAuth<'a>,
        selection: BrokerLoginSelection<'a>,
    ) -> Result<ManagedDeviceBrokerLogin<'a>, BrokerLoginError> {
        self.check_selection(oauth, &selection, true)?;
        let pending = oauth
            .begin_device(self.context())
            .await
            .map_err(BrokerLoginError::native)?;
        Ok(ManagedDeviceBrokerLogin {
            pending,
            oauth,
            selection,
            manager: self.clone_ref(),
        })
    }
}

/// One pending redirect login.
pub struct ManagedBrokerLogin<'a> {
    pending: PendingLogin<'a>,
    oauth: &'a NativeOAuth<'a>,
    selection: BrokerLoginSelection<'a>,
    context: BrokerRequestContext<'a>,
}
impl ManagedBrokerLogin<'_> {
    /// The URL to open in the browser.
    pub fn authorization_url(&mut self) -> Result<&str, BrokerLoginError> {
        self.pending
            .authorization_url(self.context)
            .map_err(BrokerLoginError::native)
    }
}

fn identity_text(
    identity: &VerifiedNativeLogin,
    provider_revision: u64,
) -> Result<(), BrokerLoginErrorKind> {
    if identity.provider_revision() != provider_revision {
        return Err(BrokerLoginErrorKind::IdentityMismatch);
    }
    Ok(())
}
fn secret(value: &str) -> Secret {
    Secret::new(SecretString::from(value.to_owned()))
}
fn login_profile(
    tokens: &FinalNativeTokens<'_>,
    selection: &BrokerLoginSelection<'_>,
    provider_revision: u64,
    context: BrokerRequestContext<'_>,
) -> Result<ProfileData, BrokerLoginErrorKind> {
    let native = |e: NativeError| BrokerLoginErrorKind::OAuth(e.kind());
    let identity = tokens.identity(context).map_err(native)?;
    identity_text(identity, provider_revision)?;
    let claims = identity
        .profile_claims()
        .ok_or(BrokerLoginErrorKind::IdentityMismatch)?;
    let id = tokens
        .id_token(context)
        .map_err(native)?
        .ok_or(BrokerLoginErrorKind::IdentityMismatch)?;
    Ok(ProfileData {
        name: selection.profile.to_owned(),
        provider: selection.provider.to_owned(),
        username: claims.username().to_owned(),
        organization: claims.organization().map(str::to_owned),
        teams: claims.teams().to_vec(),
        credentials: ProfileCredentials::Broker {
            issuer: identity.issuer().to_owned(),
            subject: identity.subject().to_owned(),
            tokens: OidcTokens {
                access_token: secret(tokens.access_token(context).map_err(native)?),
                refresh_token: tokens.refresh_token(context).map_err(native)?.map(secret),
                id_token: secret(id),
                expires_at: tokens.expires_at_micros(context).map_err(native)?,
            },
            s3_disabled: selection.s3_disabled,
        },
    })
}

/// Size limits for the local callback listener.
#[derive(Clone, Copy)]
pub struct InteractiveLoginLimits {
    pub head_bytes: usize,
    pub header_entries: usize,
    pub target_bytes: usize,
    pub callback_bytes: usize,
}
pub struct InteractiveLoginConfig<'a> {
    pub bind: SocketAddr,
    pub callback_path: &'a str,
    pub limits: InteractiveLoginLimits,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InteractiveTransportError {
    InvalidPolicy,
    Limit,
    Io,
    Cancelled,
    Deadline,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InteractiveLoginError {
    Transport(InteractiveTransportError),
    Broker(BrokerLoginError),
}
impl fmt::Display for InteractiveLoginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Broker(error) => error.fmt(f),
            Self::Transport(_) => f.write_str("native Broker callback transport failed"),
        }
    }
}
impl std::error::Error for InteractiveLoginError {}
impl From<InteractiveTransportError> for InteractiveLoginError {
    fn from(value: InteractiveTransportError) -> Self {
        Self::Transport(value)
    }
}
impl From<BrokerLoginError> for InteractiveLoginError {
    fn from(value: BrokerLoginError) -> Self {
        Self::Broker(value)
    }
}

/// Run `future` within the request's cancellation and deadline.
async fn within<T>(
    original: &SnapshotContext,
    future: impl Future<Output = io::Result<T>>,
) -> Result<T, InteractiveTransportError> {
    let deadline = original
        .required_deadline()
        .map_err(|_| InteractiveTransportError::InvalidPolicy)?;
    tokio::select! {
        biased;
        _ = original.cancellation().cancelled() => Err(InteractiveTransportError::Cancelled),
        _ = tokio::time::sleep_until(deadline.into()) => Err(InteractiveTransportError::Deadline),
        result = future => result.map_err(|_| InteractiveTransportError::Io),
    }
}

/// A redirect login plus the loopback listener that receives its callback.
pub struct ManagedInteractiveBrokerLogin<'a> {
    listener: TcpListener,
    origin: String,
    authority: String,
    path: String,
    limits: InteractiveLoginLimits,
    original: &'a SnapshotContext,
    manager: NativeProfileManager<'a>,
    login: ManagedBrokerLogin<'a>,
}
/// The received callback URL, not yet exchanged.
pub struct ReceivedInteractiveBrokerLogin<'a> {
    callback: Zeroizing<String>,
    manager: NativeProfileManager<'a>,
    login: ManagedBrokerLogin<'a>,
}
impl ReceivedInteractiveBrokerLogin<'_> {
    pub async fn publish(self, now: i64) -> Result<AuthPublicationEffect, BrokerLoginError> {
        self.manager
            .finish_broker_login(self.login, &self.callback, now)
            .await
    }
}
impl<'a> ManagedInteractiveBrokerLogin<'a> {
    pub fn authorization_url(&mut self) -> Result<&str, BrokerLoginError> {
        self.login.authorization_url()
    }
    /// Serve the loopback listener until a well-formed callback arrives; reject anything else.
    pub async fn receive(
        self,
    ) -> Result<ReceivedInteractiveBrokerLogin<'a>, InteractiveLoginError> {
        let callback = loop {
            let (stream, _) = within(self.original, self.listener.accept()).await?;
            let found = Arc::new(Mutex::new(None));
            let service = {
                let found = Arc::clone(&found);
                let (origin, authority, path, limits) =
                    (&self.origin, &self.authority, &self.path, self.limits);
                hyper::service::service_fn(move |request: Request<Incoming>| {
                    let accepted = callback_target(&request, authority, path, limits)
                        .map(|target| Zeroizing::new(format!("{origin}{target}")))
                        .filter(|callback| callback.len() <= limits.callback_bytes);
                    let status = if accepted.is_some() {
                        StatusCode::NO_CONTENT
                    } else {
                        StatusCode::BAD_REQUEST
                    };
                    if let (Some(callback), Ok(mut slot)) = (accepted, found.lock()) {
                        *slot = Some(callback);
                    }
                    let mut response = Response::new(String::new());
                    *response.status_mut() = status;
                    response.headers_mut().insert(
                        header::CONNECTION,
                        header::HeaderValue::from_static("close"),
                    );
                    async move { Ok::<_, Infallible>(response) }
                })
            };
            let connection = http1::Builder::new()
                .keep_alive(false)
                .max_headers(self.limits.header_entries)
                .max_buf_size(self.limits.head_bytes.max(8192))
                .serve_connection(hyper_util::rt::TokioIo::new(stream), service);
            // A malformed or oversized request just ends this connection.
            let _ = within(self.original, async { Ok(connection.await) }).await?;
            let received = found.lock().ok().and_then(|mut slot| slot.take());
            if let Some(callback) = received {
                break callback;
            }
        };
        Ok(ReceivedInteractiveBrokerLogin {
            callback,
            manager: self.manager,
            login: self.login,
        })
    }
}
/// The callback's path and query when the request is a bodiless GET to the callback path
/// on the listener's own Host, within the size limits.
fn callback_target<'r>(
    request: &'r Request<Incoming>,
    authority: &str,
    path: &str,
    limits: InteractiveLoginLimits,
) -> Option<&'r str> {
    let target = request.uri().path_and_query()?.as_str();
    let head: usize = target.len()
        + request
            .headers()
            .iter()
            .map(|(name, value)| name.as_str().len() + value.len() + 4)
            .sum::<usize>();
    let mut hosts = request.headers().get_all(header::HOST).iter();
    let host_ok = hosts.next().is_some_and(|host| host == authority) && hosts.next().is_none();
    let body_free = !request.headers().contains_key(header::TRANSFER_ENCODING)
        && !request.headers().contains_key(header::EXPECT)
        && request
            .headers()
            .get(header::CONTENT_LENGTH)
            .is_none_or(|length| length.as_bytes().iter().all(|b| *b == b'0'));
    (request.method() == hyper::Method::GET
        && request.version() == hyper::Version::HTTP_11
        && request.uri().authority().is_none()
        && request.uri().path() == path
        && target.len() <= limits.target_bytes
        && head <= limits.head_bytes
        && host_ok
        && body_free)
        .then_some(target)
}

/// One pending device-flow login.
pub struct ManagedDeviceBrokerLogin<'a> {
    pending: PendingDeviceLogin<'a>,
    oauth: &'a NativeOAuth<'a>,
    selection: BrokerLoginSelection<'a>,
    manager: NativeProfileManager<'a>,
}
/// Verified device tokens, not yet stored.
pub struct ReceivedDeviceBrokerLogin<'a> {
    tokens: FinalDeviceTokens<'a>,
    selection: BrokerLoginSelection<'a>,
    manager: NativeProfileManager<'a>,
}
impl ManagedDeviceBrokerLogin<'_> {
    /// The verification URL and user code to show.
    pub fn instructions(&mut self) -> Result<&DeviceInstructions, BrokerLoginError> {
        self.pending
            .instructions(self.manager.context())
            .map_err(BrokerLoginError::native)
    }
}
impl<'a> ManagedDeviceBrokerLogin<'a> {
    /// Poll until the user approves (or the grant expires).
    pub async fn receive(self) -> Result<ReceivedDeviceBrokerLogin<'a>, BrokerLoginError> {
        let tokens = self
            .oauth
            .receive_device(self.pending, self.manager.context())
            .await
            .map_err(BrokerLoginError::native)?;
        Ok(ReceivedDeviceBrokerLogin {
            tokens,
            selection: self.selection,
            manager: self.manager,
        })
    }
}
impl ReceivedDeviceBrokerLogin<'_> {
    pub async fn publish(self, now: i64) -> Result<AuthPublicationEffect, BrokerLoginError> {
        let context = self.manager.context();
        let native = |e: NativeError| after(BrokerLoginErrorKind::OAuth(e.kind()));
        let revision = self
            .manager
            .provider_revision(self.selection.provider)
            .map_err(after)?;
        let identity = self.tokens.identity(context).map_err(native)?;
        identity_text(identity, revision).map_err(after)?;
        let data = BrokerDeviceProfileData {
            service_credential: false,
            name: self.selection.profile.to_owned(),
            provider: self.selection.provider.to_owned(),
            issuer: identity.issuer().to_owned(),
            subject: identity.subject().to_owned(),
            tokens: BrokerDeviceTokens {
                access_token: secret(self.tokens.access_token(context).map_err(native)?),
                expires_at: self.tokens.expires_at(context).map_err(native)?,
            },
            s3_disabled: self.selection.s3_disabled,
            metadata: BrokerDeviceMetadata {
                username: identity.username().map(str::to_owned),
                organization: identity.organization().map(str::to_owned),
                teams: identity.access_teams().map(<[String]>::to_vec),
            },
        };
        let name = self.selection.profile;
        self.manager
            .issuer
            .store()
            .mutate(|doc| {
                doc.replace_broker_device_profile(data, now)?;
                doc.activate(name)
            })
            .map_err(|e| after(store(e)))
    }
}
