//! Which embedding, rerank, Hub, presence, inventory or storage service a principal uses,
//! and with which credential, read straight from the cached auth.json.
use crate::{
    AuthError, ExternalEffect, Permission, RoleIssuer,
    broker::BrokerError,
    principal::{Principal, PrincipalKind},
    profile::{
        AiService, BrokerService, DirectProtocol, LocalExecution, ProfileCredentials, ProfileError,
        ProfileRecord, ProviderConfig, ProviderKind, ProviderRecord, S3Location, S3Source,
    },
    store::AuthStoreError,
};
use secrecy::{ExposeSecret, SecretString};
use std::{
    fmt,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ServicePurpose {
    Embedding,
    Rerank,
    RecordStorage,
    InventoryPublish,
    HubRead,
    HubWrite,
    PresenceRead,
    PresencePublish,
    /// Keeping signed-in people's AI keys on their Broker, as this installation.
    AiKeys,
}
impl ServicePurpose {
    fn inference(self) -> bool {
        matches!(self, Self::Embedding | Self::Rerank)
    }
    fn inventory(self) -> bool {
        self == Self::InventoryPublish
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ServiceMode {
    StandaloneS3,
    LocalAuthorized,
    Direct,
    BrokerNative,
    BrokerKey,
    BrokerIncoming,
    BrokerAnonymous,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceUseError {
    Auth(AuthError),
    Profile(ProfileError),
    Broker(BrokerError),
    Disabled,
    LoginRequired,
    NeedsRefresh,
    WrongMode,
}
impl fmt::Display for ServiceUseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Auth(e) => e.fmt(f),
            Self::Profile(e) => e.fmt(f),
            Self::Broker(e) => e.fmt(f),
            Self::Disabled => f.write_str("service disabled"),
            Self::LoginRequired => f.write_str("login required"),
            Self::NeedsRefresh => f.write_str("credential needs refresh"),
            Self::WrongMode => f.write_str("service mode does not support this use"),
        }
    }
}
impl std::error::Error for ServiceUseError {}
impl From<AuthError> for ServiceUseError {
    fn from(e: AuthError) -> Self {
        Self::Auth(e)
    }
}
impl From<BrokerError> for ServiceUseError {
    fn from(e: BrokerError) -> Self {
        Self::Broker(e)
    }
}
impl From<ProfileError> for ServiceUseError {
    fn from(e: ProfileError) -> Self {
        Self::Profile(e)
    }
}
impl From<AuthStoreError> for ServiceUseError {
    fn from(e: AuthStoreError) -> Self {
        match e {
            AuthStoreError::Profile(e) => Self::Profile(e),
            AuthStoreError::Io(_) => Self::Auth(AuthError::Unavailable),
        }
    }
}

/// Where a service runs and what it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServiceBinding {
    StandaloneS3 {
        provider: String,
        profile: Option<String>,
    },
    BrokerInventory {
        provider: String,
        purpose: ServicePurpose,
        endpoint: String,
    },
    Local {
        provider: String,
        purpose: ServicePurpose,
        execution: LocalExecution,
    },
    Direct {
        provider: String,
        purpose: ServicePurpose,
        protocol: DirectProtocol,
        endpoint: String,
        model: String,
        model_revision: String,
        recipe: String,
        dimensions: u32,
        request_dimensions: Option<u32>,
        batch_endpoint: Option<String>,
    },
    Broker {
        provider: String,
        purpose: ServicePurpose,
        endpoint: String,
        resource: Option<String>,
    },
}

/// Credentials for a standalone S3 provider.
pub enum S3Credential {
    Keys {
        access_key_id: SecretString,
        secret_access_key: SecretString,
        session_token: Option<SecretString>,
    },
    AwsChain {
        profile: Option<String>,
    },
    Anonymous,
}
pub struct StandaloneS3 {
    pub location: S3Location,
    pub credential: S3Credential,
}

/// One selected service with its credential.
pub struct Service {
    mode: ServiceMode,
    binding: ServiceBinding,
    config: ProviderConfig,
    provider_revision: u64,
    profile: Option<String>,
    credential: Option<SecretString>,
    s3: Option<StandaloneS3>,
    expires_at: Option<SystemTime>,
    refresh_margin: Duration,
}
impl Service {
    pub fn mode(&self) -> ServiceMode {
        self.mode
    }
    pub fn binding(&self) -> &ServiceBinding {
        &self.binding
    }
    pub fn provider(&self) -> &str {
        match &self.binding {
            ServiceBinding::StandaloneS3 { provider, .. }
            | ServiceBinding::BrokerInventory { provider, .. }
            | ServiceBinding::Local { provider, .. }
            | ServiceBinding::Direct { provider, .. }
            | ServiceBinding::Broker { provider, .. } => provider,
        }
    }
    pub fn provider_config(&self) -> &ProviderConfig {
        &self.config
    }
    pub fn provider_revision(&self) -> u64 {
        self.provider_revision
    }
    /// The auth profile whose credential this service uses.
    pub fn profile(&self) -> Option<&str> {
        self.profile.as_deref()
    }
    /// API key or bearer token; `None` for local execution and anonymous use.
    pub fn credential(&self) -> Option<&str> {
        self.credential.as_ref().map(ExposeSecret::expose_secret)
    }
    pub fn standalone_s3(&self) -> Option<&StandaloneS3> {
        self.s3.as_ref()
    }
    pub fn execution(&self) -> Option<LocalExecution> {
        match &self.binding {
            ServiceBinding::Local { execution, .. } => Some(*execution),
            _ => None,
        }
    }
    pub fn refresh_margin(&self) -> Duration {
        self.refresh_margin
    }
    /// `NeedsRefresh` once the credential has expired.
    pub fn check(&self) -> Result<(), ServiceUseError> {
        match self.expires_at {
            Some(expiry) if expiry <= SystemTime::now() => Err(ServiceUseError::NeedsRefresh),
            _ => Ok(()),
        }
    }
}

impl RoleIssuer {
    /// The service `principal` uses for `purpose`: its own Broker provider for Web/Incoming
    /// users, otherwise the active profile's provider.
    pub fn service(
        &self,
        principal: &Principal,
        purpose: ServicePurpose,
    ) -> Result<Service, ServiceUseError> {
        self.select(principal, purpose, None, None)
    }

    /// The service of an explicitly named provider (and optionally profile), e.g. a
    /// standalone S3 Hub or a publication provider.
    pub fn service_for(
        &self,
        principal: &Principal,
        purpose: ServicePurpose,
        provider: &str,
        profile: Option<&str>,
    ) -> Result<Service, ServiceUseError> {
        self.select(principal, purpose, Some(provider), Some(profile))
    }

    /// The service of a named provider, using the active profile when that provider is
    /// active (e.g. the Hub provider that installed an artifact).
    pub fn provider_service(
        &self,
        principal: &Principal,
        purpose: ServicePurpose,
        provider: &str,
    ) -> Result<Service, ServiceUseError> {
        self.select(principal, purpose, Some(provider), None)
    }

    fn select(
        &self,
        principal: &Principal,
        purpose: ServicePurpose,
        provider_name: Option<&str>,
        profile_name: Option<Option<&str>>,
    ) -> Result<Service, ServiceUseError> {
        let broker_user = matches!(
            principal.kind(),
            PrincipalKind::Web { .. } | PrincipalKind::Incoming { .. }
        );
        if (purpose.inventory() || purpose == ServicePurpose::PresencePublish)
            && (broker_user || matches!(principal.kind(), PrincipalKind::Role { .. }))
        {
            return Err(AuthError::Denied.into());
        }
        // Remote record storage (Broker discovery, STS, S3) is a remote request the
        // installation's own callers make only with that external permission. Broker users
        // reach it through their bearer and the Broker's PROJECT admission instead.
        if purpose == ServicePurpose::RecordStorage && !broker_user {
            crate::authorize(
                principal,
                Permission::External(ExternalEffect::RemoteRequest),
            )?;
        }
        let snapshot = self.store().load()?;
        let document = snapshot.document();
        let (provider, profile): (&ProviderRecord, Option<&ProfileRecord>) = if broker_user {
            let own = principal.provider().ok_or(AuthError::Denied)?;
            if provider_name.is_some_and(|name| name != own) {
                return Err(AuthError::Denied.into());
            }
            // A Broker session uses only its own Broker: its embedding and rerank are the
            // Broker's (or disabled), never this machine's local models.
            (document.provider(own).ok_or(ProfileError::Missing)?, None)
        } else if let Some(name) = provider_name {
            let provider = document.provider(name).ok_or(ProfileError::Missing)?;
            let profile = match profile_name.flatten() {
                Some(profile) => {
                    let record = document.profile(profile).ok_or(ProfileError::Missing)?;
                    if record.provider() != name {
                        return Err(AuthError::Denied.into());
                    }
                    Some(record)
                }
                None if profile_name.is_some() => None,
                None => document
                    .active()
                    .ok()
                    .filter(|(active, _)| active.name() == name)
                    .map(|(_, profile)| profile),
            };
            (provider, profile)
        } else {
            let (provider, profile) = document.active()?;
            (provider, Some(profile))
        };
        if profile.is_some_and(|p| p.provider_revision() != provider.revision()) {
            return Err(ProfileError::Stale.into());
        }
        let config = provider.config();
        let name = provider.name().to_owned();
        let margin = self.policy().native_refresh_margin;
        let mut service = Service {
            mode: ServiceMode::LocalAuthorized,
            binding: ServiceBinding::StandaloneS3 {
                provider: name.clone(),
                profile: None,
            },
            config: config.clone(),
            provider_revision: provider.revision(),
            profile: profile.map(|p| p.name().to_owned()),
            credential: None,
            s3: None,
            expires_at: None,
            refresh_margin: margin,
        };
        // The one place embedding and rerank pick where they run. Under a Broker (a Broker
        // provider or a Broker session) only the Broker serves them; nothing falls back to
        // local models or a direct API.
        let brokered = broker_user || matches!(config.kind, ProviderKind::Broker(_));
        if purpose.inference() {
            match inference(config, purpose) {
                AiService::Disabled => return Err(ServiceUseError::Disabled),
                AiService::Local(_) | AiService::Direct { .. } if brokered => {
                    return Err(ServiceUseError::WrongMode);
                }
                AiService::Local(execution) => {
                    service.binding = ServiceBinding::Local {
                        provider: name,
                        purpose,
                        execution: *execution,
                    };
                    return Ok(service);
                }
                AiService::Direct {
                    protocol,
                    endpoint,
                    model,
                    model_revision,
                    recipe,
                    dimensions,
                    request_dimensions,
                    batch_endpoint,
                } => {
                    let keys = local_credentials(profile)?;
                    let key = match purpose {
                        ServicePurpose::Embedding => keys.embedding_api_key.as_ref(),
                        _ => keys.rerank_api_key.as_ref(),
                    }
                    .map(|key| key.expose())
                    .filter(|key| !key.is_empty())
                    .ok_or(ServiceUseError::LoginRequired)?;
                    service.mode = ServiceMode::Direct;
                    service.credential = Some(secret(key));
                    service.binding = ServiceBinding::Direct {
                        provider: name,
                        purpose,
                        protocol: *protocol,
                        endpoint: endpoint.clone(),
                        model: model.clone(),
                        model_revision: model_revision.clone(),
                        recipe: recipe.clone(),
                        dimensions: *dimensions,
                        request_dimensions: *request_dimensions,
                        batch_endpoint: batch_endpoint.clone(),
                    };
                    return Ok(service);
                }
                AiService::Broker => {}
            }
        } else if (purpose == ServicePurpose::RecordStorage
            || (purpose == ServicePurpose::HubRead
                && matches!(config.kind, ProviderKind::Local { broker: None, .. })))
            && let ProviderKind::Local { .. } = config.kind
            && config.s3.source != S3Source::BrokerScope
            && (purpose == ServicePurpose::HubRead || config.s3.bucket.is_some())
        {
            if broker_user {
                return Err(AuthError::Denied.into());
            }
            let (credential, expires_at) = standalone_credential(&config.s3, profile, purpose)?;
            service.mode = ServiceMode::StandaloneS3;
            service.binding = ServiceBinding::StandaloneS3 {
                provider: name,
                profile: profile.map(|p| p.name().to_owned()),
            };
            service.expires_at = expires_at;
            service.s3 = Some(StandaloneS3 {
                location: config.s3.clone(),
                credential,
            });
            return Ok(service);
        }
        // Every remaining purpose is a Broker service.
        let broker = match &config.kind {
            ProviderKind::Broker(broker) => broker,
            ProviderKind::Local {
                broker: Some(broker),
                ..
            } => broker,
            ProviderKind::Local { broker: None, .. } => return Err(ServiceUseError::WrongMode),
        };
        service.binding = if purpose.inventory() {
            ServiceBinding::BrokerInventory {
                provider: name,
                purpose,
                endpoint: broker.endpoint.clone(),
            }
        } else {
            ServiceBinding::Broker {
                provider: name,
                purpose,
                endpoint: broker.endpoint.clone(),
                resource: broker.mcp_resource.clone(),
            }
        };
        if broker_user {
            let identity = principal.identity().ok_or(AuthError::Denied)?;
            service.mode = ServiceMode::BrokerIncoming;
            service.credential = Some(secret(identity.bearer_for_broker()));
            service.expires_at = Some(identity.expires_at);
            service.profile = None;
            return Ok(service);
        }
        match &config.kind {
            ProviderKind::Broker(_) => {
                let Some(credentials) = profile.and_then(ProfileRecord::broker_credentials) else {
                    if purpose == ServicePurpose::HubRead {
                        service.mode = ServiceMode::BrokerAnonymous;
                        return Ok(service);
                    }
                    return Err(ServiceUseError::LoginRequired);
                };
                if credentials.s3_disabled
                    && matches!(purpose, ServicePurpose::HubRead | ServicePurpose::HubWrite)
                {
                    return Err(ServiceUseError::Disabled);
                }
                let margin = if credentials.device {
                    Duration::ZERO
                } else {
                    margin
                };
                let expiry = credentials.expiry();
                if expiry
                    .duration_since(SystemTime::now())
                    .is_ok_and(|left| left > margin)
                {
                    service.mode = ServiceMode::BrokerNative;
                    service.credential = Some(secret(credentials.access_token.expose()));
                    service.expires_at = Some(expiry);
                    Ok(service)
                } else if credentials.device {
                    Err(ServiceUseError::LoginRequired)
                } else {
                    Err(ServiceUseError::NeedsRefresh)
                }
            }
            ProviderKind::Local { .. } => {
                let keys = local_credentials(profile)?;
                match keys.broker_key.as_ref().map(|key| key.expose()) {
                    Some(key) if !key.is_empty() => {
                        service.mode = ServiceMode::BrokerKey;
                        service.credential = Some(secret(key));
                        Ok(service)
                    }
                    _ if allows_anonymous(broker) => {
                        service.mode = ServiceMode::BrokerAnonymous;
                        Ok(service)
                    }
                    _ => Err(ServiceUseError::LoginRequired),
                }
            }
        }
    }
}

fn inference(config: &ProviderConfig, purpose: ServicePurpose) -> &AiService {
    if purpose == ServicePurpose::Embedding {
        &config.embedding
    } else {
        &config.rerank
    }
}
fn allows_anonymous(broker: &BrokerService) -> bool {
    broker.allow_anonymous
}
fn secret(value: &str) -> SecretString {
    SecretString::from(value.to_owned())
}
fn local_credentials(
    profile: Option<&ProfileRecord>,
) -> Result<&crate::profile::LocalCredentials, ServiceUseError> {
    match profile
        .and_then(ProfileRecord::data)
        .map(|d| &d.credentials)
    {
        Some(ProfileCredentials::Local(keys)) => Ok(keys),
        _ => Err(ServiceUseError::LoginRequired),
    }
}
fn standalone_credential(
    location: &S3Location,
    profile: Option<&ProfileRecord>,
    purpose: ServicePurpose,
) -> Result<(S3Credential, Option<SystemTime>), ServiceUseError> {
    let Some(profile) = profile else {
        return Ok((S3Credential::Anonymous, None));
    };
    let keys = local_credentials(Some(profile))?;
    if keys.anonymous {
        return Err(AuthError::Denied.into());
    }
    match location.source {
        S3Source::LocalCredentials => {
            // The local provider is always signed in; without stored keys a Hub bucket is
            // read anonymously, as a public catalog.
            let Some(s3) = keys.s3.as_ref() else {
                return if purpose == ServicePurpose::HubRead {
                    Ok((S3Credential::Anonymous, None))
                } else {
                    Err(ServiceUseError::LoginRequired)
                };
            };
            let key = |value: &Option<crate::profile::Secret>| {
                value
                    .as_ref()
                    .map(|v| v.expose())
                    .filter(|v| !v.is_empty())
                    .map(secret)
            };
            let expires_at = s3
                .expires_at
                .map(|seconds| {
                    u64::try_from(seconds)
                        .ok()
                        .and_then(|s| UNIX_EPOCH.checked_add(Duration::from_secs(s)))
                        .ok_or(ProfileError::InvalidDocument)
                })
                .transpose()?;
            if expires_at.is_some_and(|expiry| expiry <= SystemTime::now()) {
                return Err(ServiceUseError::NeedsRefresh);
            }
            Ok((
                S3Credential::Keys {
                    access_key_id: key(&s3.access_key_id).ok_or(ServiceUseError::LoginRequired)?,
                    secret_access_key: key(&s3.secret_access_key)
                        .ok_or(ServiceUseError::LoginRequired)?,
                    session_token: key(&s3.session_token),
                },
                expires_at,
            ))
        }
        S3Source::AwsChain => Ok((
            S3Credential::AwsChain {
                profile: keys.s3.as_ref().and_then(|s3| s3.aws_profile.clone()),
            },
            None,
        )),
        S3Source::BrokerScope => Err(ServiceUseError::WrongMode),
    }
}
