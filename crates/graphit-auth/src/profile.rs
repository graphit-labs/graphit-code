//! Bounded provider/profile data. No document or selector proves authentication.
mod codec;
#[cfg(test)]
mod tests;

use secrecy::{ExposeSecret, SecretString, zeroize::Zeroizing};
use std::{error::Error, fmt, net::IpAddr};
use url::Url;

pub const FORMAT: &str = "rust-auth-v1";
pub const EPOCH: u64 = 1;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProfileError {
    InvalidPolicy,
    InvalidDocument,
    Limit,
    Cancelled,
    Deadline,
    Conflict,
    Missing,
    Stale,
    NoActive,
}
impl fmt::Display for ProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidPolicy => "invalid auth profile policy",
            Self::InvalidDocument => "invalid auth profile document",
            Self::Limit => "auth profile limit exceeded",
            Self::Cancelled => "auth profile request cancelled",
            Self::Deadline => "auth profile request deadline exceeded",
            Self::Conflict => "auth profile already exists or is in use",
            Self::Missing => "auth profile record missing",
            Self::Stale => "auth profile provider changed",
            Self::NoActive => "no active auth profile",
        })
    }
}
impl Error for ProfileError {}
/// Every capacity is explicit and positive; JSON field names count as scalar nodes.
#[derive(Clone, Copy, Debug)]
pub struct ProfileLimits {
    pub bytes: usize,
    pub nodes: usize,
    pub scalar_bytes: usize,
    pub collection_entries: usize,
    pub providers: usize,
    pub profiles: usize,
}
impl Default for ProfileLimits {
    /// Generous limits for a single-user auth.json.
    fn default() -> Self {
        Self {
            bytes: 1 << 20,
            nodes: 1 << 16,
            scalar_bytes: 64 << 10,
            collection_entries: 1024,
            providers: 64,
            profiles: 64,
        }
    }
}
impl ProfileLimits {
    fn validate(self) -> Result<(), ProfileError> {
        if [
            self.bytes,
            self.nodes,
            self.scalar_bytes,
            self.collection_entries,
            self.providers,
            self.profiles,
        ]
        .contains(&0)
            || self.bytes > isize::MAX as usize
            || self.bytes.checked_add(1).is_none()
        {
            Err(ProfileError::InvalidPolicy)
        } else {
            Ok(())
        }
    }
}
/// An explicit secret container, with no automatic cloning, logging or public serde.
pub struct Secret(SecretString);
impl Secret {
    pub fn new(value: SecretString) -> Self {
        Self(value)
    }
    /// Deliberate exposure for a future bounded credential consumer; conveys no authority.
    pub fn expose(&self) -> &str {
        self.0.expose_secret()
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocalDevice {
    Auto,
    Cpu,
    Vulkan,
    Metal,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LocalExecution {
    pub device: LocalDevice,
    pub device_id: u32,
}
impl LocalExecution {
    pub fn validate_platform(self, macos: bool) -> Result<(), ProfileError> {
        if (self.device == LocalDevice::Metal && (!macos || self.device_id != 0))
            || (macos && self.device == LocalDevice::Auto && self.device_id != 0)
        {
            Err(ProfileError::InvalidDocument)
        } else {
            Ok(())
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DirectProtocol {
    OpenAi,
    OpenAiCompatible,
    Cohere,
    CohereV2,
    Voyage,
    VoyageV1,
    GoogleGemini1,
    GoogleGemini2,
    Jina,
    JinaV1,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AiService {
    Local(LocalExecution),
    Disabled,
    Broker,
    Direct {
        protocol: DirectProtocol,
        endpoint: String,
        model: String,
        model_revision: String,
        recipe: String,
        dimensions: u32,
        request_dimensions: Option<u32>,
        batch_endpoint: Option<String>,
    },
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BrokerService {
    pub endpoint: String,
    pub mcp_resource: Option<String>,
    pub allow_anonymous: bool,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderKind {
    Local {
        allow_aws_credential_chain: bool,
        broker: Option<BrokerService>,
    },
    Broker(BrokerService),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum S3Source {
    LocalCredentials,
    AwsChain,
    BrokerScope,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct S3Location {
    pub bucket: Option<String>,
    pub region: Option<String>,
    pub endpoint: Option<String>,
    pub prefix: Option<String>,
    pub source: S3Source,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderConfig {
    pub kind: ProviderKind,
    pub embedding: AiService,
    pub rerank: AiService,
    pub s3: S3Location,
}
impl ProviderConfig {
    /// Validate service capabilities before publishing a provider configuration.
    /// Broker inference is exclusive; Direct rerank requires a native protocol.
    pub fn validate_ai_services(&self) -> Result<(), ProfileError> {
        if matches!(self.kind, ProviderKind::Broker(_))
            && [&self.embedding, &self.rerank]
                .iter()
                .any(|service| !matches!(service, AiService::Broker | AiService::Disabled))
        {
            return Err(ProfileError::InvalidDocument);
        }
        for (embedding, service) in [(true, &self.embedding), (false, &self.rerank)] {
            if let AiService::Direct {
                protocol,
                endpoint,
                model,
                model_revision,
                recipe,
                dimensions,
                request_dimensions,
                batch_endpoint,
            } = service
            {
                validate_direct_identity(model_revision, recipe)?;
                validate_direct(
                    *protocol,
                    endpoint,
                    model,
                    *dimensions,
                    *request_dimensions,
                    batch_endpoint.as_deref(),
                )?;
                let embed_protocol = matches!(
                    protocol,
                    DirectProtocol::OpenAi
                        | DirectProtocol::OpenAiCompatible
                        | DirectProtocol::Cohere
                        | DirectProtocol::Voyage
                        | DirectProtocol::GoogleGemini1
                        | DirectProtocol::GoogleGemini2
                );
                let native_rerank = matches!(
                    protocol,
                    DirectProtocol::Cohere
                        | DirectProtocol::CohereV2
                        | DirectProtocol::Voyage
                        | DirectProtocol::VoyageV1
                        | DirectProtocol::Jina
                        | DirectProtocol::JinaV1
                );
                if (embedding && (!embed_protocol || *dimensions == 0))
                    || (!embedding && (!native_rerank || *dimensions != 0))
                {
                    return Err(ProfileError::InvalidDocument);
                }
            }
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderRecord {
    name: String,
    revision: u64,
    created_at: i64,
    updated_at: i64,
    config: ProviderConfig,
}
impl ProviderRecord {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn created_at(&self) -> i64 {
        self.created_at
    }
    pub fn updated_at(&self) -> i64 {
        self.updated_at
    }
    pub fn config(&self) -> &ProviderConfig {
        &self.config
    }
}
pub struct LocalS3 {
    pub access_key_id: Option<Secret>,
    pub secret_access_key: Option<Secret>,
    pub session_token: Option<Secret>,
    pub expires_at: Option<i64>,
    pub aws_profile: Option<String>,
}
pub struct LocalCredentials {
    /// Explicit local anonymous assertion; never a verified caller or grant.
    pub anonymous: bool,
    pub mcp_key: Option<Secret>,
    pub broker_key: Option<Secret>,
    pub embedding_api_key: Option<Secret>,
    pub rerank_api_key: Option<Secret>,
    pub s3: Option<LocalS3>,
}
pub struct OidcTokens {
    pub access_token: Secret,
    pub refresh_token: Option<Secret>,
    pub id_token: Secret,
    pub expires_at: i64,
}
pub enum ProfileCredentials {
    Local(LocalCredentials),
    Broker {
        issuer: String,
        subject: String,
        tokens: OidcTokens,
        s3_disabled: bool,
    },
}
/// Plain stored data, including untrusted identity assertions. Not a verified identity.
pub struct ProfileData {
    pub name: String,
    pub provider: String,
    pub username: String,
    pub organization: Option<String>,
    pub teams: Vec<String>,
    pub credentials: ProfileCredentials,
}
/// Optional display assertions from a verified Device access JWT, never authority.
#[derive(Default)]
pub struct BrokerDeviceMetadata {
    pub username: Option<String>,
    pub organization: Option<String>,
    pub teams: Option<Vec<String>>,
}
/// Access-only data. A Device grant does not produce an ID or refresh token.
pub struct BrokerDeviceTokens {
    pub access_token: Secret,
    pub expires_at: i64,
}
/// Stored data only; verified identity and permission are separate producers.
/// An access-only Broker sign-in: a Device grant, or a Broker service credential (`gb_sc_`)
/// an administrator issued for this installation. Neither is ever refreshed.
pub struct BrokerDeviceProfileData {
    pub name: String,
    pub provider: String,
    pub issuer: String,
    pub subject: String,
    pub tokens: BrokerDeviceTokens,
    pub s3_disabled: bool,
    pub metadata: BrokerDeviceMetadata,
    /// The access token is a service credential: opaque, verified by the Broker on each call.
    pub service_credential: bool,
}
enum ProfileBody {
    Named(ProfileData),
    BrokerDevice(BrokerDeviceProfileData),
}
impl ProfileBody {
    fn name(&self) -> &str {
        match self {
            Self::Named(data) => &data.name,
            Self::BrokerDevice(data) => &data.name,
        }
    }
    fn provider(&self) -> &str {
        match self {
            Self::Named(data) => &data.provider,
            Self::BrokerDevice(data) => &data.provider,
        }
    }
}
pub(crate) struct BrokerCredentialsRef<'a> {
    pub(crate) issuer: &'a str,
    pub(crate) subject: &'a str,
    pub(crate) access_token: &'a Secret,
    pub(crate) expires_at: i64,
    pub(crate) s3_disabled: bool,
    pub(crate) device: bool,
    /// An opaque service credential, not a JWT this machine can verify.
    pub(crate) service_credential: bool,
}
impl BrokerCredentialsRef<'_> {
    /// Device grants store seconds; interactive logins store microseconds.
    pub(crate) fn expiry(&self) -> std::time::SystemTime {
        let value = u64::try_from(self.expires_at).unwrap_or(0);
        let elapsed = if self.device {
            std::time::Duration::from_secs(value)
        } else {
            std::time::Duration::from_micros(value)
        };
        std::time::UNIX_EPOCH
            .checked_add(elapsed)
            .unwrap_or(std::time::UNIX_EPOCH)
    }
}
pub struct ProfileRecord {
    revision: u64,
    token_revision: u64,
    refresh_uncertain: bool,
    provider_revision: u64,
    created_at: i64,
    updated_at: i64,
    data: ProfileBody,
}
impl ProfileRecord {
    pub(crate) fn refresh_uncertain(&self) -> bool {
        self.refresh_uncertain
    }
    pub fn name(&self) -> &str {
        self.data.name()
    }
    pub fn provider(&self) -> &str {
        self.data.provider()
    }
    pub fn data(&self) -> Option<&ProfileData> {
        match &self.data {
            ProfileBody::Named(data) => Some(data),
            ProfileBody::BrokerDevice(_) => None,
        }
    }
    pub fn broker_device_data(&self) -> Option<&BrokerDeviceProfileData> {
        match &self.data {
            ProfileBody::BrokerDevice(data) => Some(data),
            ProfileBody::Named(_) => None,
        }
    }
    pub(crate) fn broker_credentials(&self) -> Option<BrokerCredentialsRef<'_>> {
        if let Some(data) = self.broker_device_data() {
            return Some(BrokerCredentialsRef {
                issuer: &data.issuer,
                subject: &data.subject,
                access_token: &data.tokens.access_token,
                expires_at: data.tokens.expires_at,
                s3_disabled: data.s3_disabled,
                device: true,
                service_credential: data.service_credential,
            });
        }
        match &self.data()?.credentials {
            ProfileCredentials::Broker {
                issuer,
                subject,
                tokens,
                s3_disabled,
            } => Some(BrokerCredentialsRef {
                issuer,
                subject,
                access_token: &tokens.access_token,
                expires_at: tokens.expires_at,
                s3_disabled: *s3_disabled,
                device: false,
                service_credential: false,
            }),
            ProfileCredentials::Local(_) => None,
        }
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn token_revision(&self) -> u64 {
        self.token_revision
    }
    pub fn provider_revision(&self) -> u64 {
        self.provider_revision
    }
    pub fn created_at(&self) -> i64 {
        self.created_at
    }
    pub fn updated_at(&self) -> i64 {
        self.updated_at
    }
}
/// Profile assertions supplied by the authentication consumer, never a proof.
pub struct ProfileClaimsUpdate {
    pub username: String,
    pub organization: Option<String>,
    pub teams: Vec<String>,
}
/// Keeps a refreshed ID token and its profile assertions inseparable.
/// Authentication and issuer/subject verification belong to the consumer.
pub enum ProfileIdentityUpdate {
    Preserve,
    Replace {
        id_token: Secret,
        claims: ProfileClaimsUpdate,
    },
}
pub struct TokenUpdate {
    pub access_token: Secret,
    pub refresh_token: Secret,
    pub identity: ProfileIdentityUpdate,
    pub expires_at: i64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WebHubScope {
    Project,
    Global,
}
pub(crate) struct WebHubAdministrator {
    pub(crate) provider: String,
    pub(crate) issuer: String,
    pub(crate) subject: String,
    pub(crate) scopes: Vec<WebHubScope>,
}
/// A fresh-format data document. Physical private storage and authentication are separate.
pub struct AuthDocument {
    limits: ProfileLimits,
    revision: u64,
    active_profile: Option<String>,
    providers: Vec<ProviderRecord>,
    profiles: Vec<ProfileRecord>,
    web_hub_administrators: Vec<WebHubAdministrator>,
}
impl AuthDocument {
    pub fn new(limits: ProfileLimits) -> Result<Self, ProfileError> {
        codec::check(limits)?;
        Ok(Self {
            limits,
            revision: 1,
            active_profile: None,
            providers: Vec::new(),
            profiles: Vec::new(),
            web_hub_administrators: Vec::new(),
        })
    }
    pub fn decode(bytes: &[u8], limits: ProfileLimits) -> Result<Self, ProfileError> {
        codec::decode(bytes, limits)
    }
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>, ProfileError> {
        codec::encode(self)
    }
    pub(crate) fn web_hub_administrators(&self) -> &[WebHubAdministrator] {
        &self.web_hub_administrators
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn active_name(&self) -> Option<&str> {
        self.active_profile.as_deref()
    }
    pub fn providers(&self) -> &[ProviderRecord] {
        &self.providers
    }
    pub fn profiles(&self) -> &[ProfileRecord] {
        &self.profiles
    }
    pub fn provider(&self, name: &str) -> Option<&ProviderRecord> {
        self.provider_index(name).ok().map(|i| &self.providers[i])
    }
    pub fn profile(&self, name: &str) -> Option<&ProfileRecord> {
        self.profile_index(name).ok().map(|i| &self.profiles[i])
    }
    fn provider_index(&self, name: &str) -> Result<usize, usize> {
        self.providers
            .binary_search_by(|p| p.name.as_str().cmp(name))
    }
    fn profile_index(&self, name: &str) -> Result<usize, usize> {
        self.profiles.binary_search_by(|p| p.name().cmp(name))
    }
    fn next_revision(&self) -> Result<u64, ProfileError> {
        codec::check(self.limits)?;
        self.revision.checked_add(1).ok_or(ProfileError::Limit)
    }
    /// Configures the installation's one provider. Whatever was configured before (a Broker
    /// or a local provider, under any name, this one included) is replaced, with its sign-in. A local provider is active at
    /// once; a Broker becomes active when it is signed in to.
    pub fn add_provider(
        &mut self,
        name: String,
        config: ProviderConfig,
        now: i64,
    ) -> Result<(), ProfileError> {
        let revision = self.next_revision()?;
        valid_time(now)?;
        codec::validate_provider_input(&name, &config, self.limits)?;
        let record = ProviderRecord {
            name,
            revision,
            created_at: now,
            updated_at: now,
            config,
        };
        codec::validate_change(self, codec::Change::Provider(&record))?;
        self.active_profile = None;
        self.profiles.clear();
        self.providers.clear();
        self.web_hub_administrators.clear();
        self.providers.push(record);
        self.revision = revision;
        self.activate_local(now)?;
        Ok(())
    }
    /// The configured provider, when it is a Broker.
    pub fn broker(&self) -> Option<&ProviderRecord> {
        self.providers
            .iter()
            .find(|p| matches!(p.config.kind, ProviderKind::Broker(_)))
    }
    /// Changes the configured provider. A Broker's sign-in no longer matches it and is
    /// removed (sign in again); a local provider keeps its profile and stays active.
    pub fn update_provider(
        &mut self,
        name: &str,
        config: ProviderConfig,
        now: i64,
    ) -> Result<(), ProfileError> {
        let revision = self.next_revision()?;
        let i = self
            .provider_index(name)
            .map_err(|_| ProfileError::Missing)?;
        let old = &self.providers[i];
        let provider_revision = old.revision.checked_add(1).ok_or(ProfileError::Limit)?;
        valid_time(now)?;
        codec::validate_provider_input(name, &config, self.limits)?;
        let record = ProviderRecord {
            name: old.name.clone(),
            revision: provider_revision,
            created_at: old.created_at,
            updated_at: now.max(old.updated_at),
            config,
        };
        codec::validate_change(self, codec::Change::Provider(&record))?;
        let local = matches!(record.config.kind, ProviderKind::Local { .. });
        self.providers[i] = record;
        self.revision = revision;
        let keep = local
            && self.profiles.iter().all(|profile| {
                profile
                    .data()
                    .is_some_and(|data| matches!(data.credentials, ProfileCredentials::Local(_)))
            });
        if keep {
            for profile in &mut self.profiles {
                profile.provider_revision = provider_revision;
            }
            if let Some(config) = self.providers.first().map(|p| p.config.clone()) {
                for profile in &self.profiles {
                    codec::validate_profile_body_input(&profile.data, &config, self.limits)?;
                }
            }
        } else {
            self.profiles.clear();
            self.active_profile = None;
        }
        self.activate_local(now)?;
        Ok(())
    }
    /// Removes the configured provider and its sign-in; the local provider takes its place and
    /// is active at once.
    pub fn remove_provider(&mut self, name: &str, now: i64) -> Result<(), ProfileError> {
        let revision = self.next_revision()?;
        let i = self
            .provider_index(name)
            .map_err(|_| ProfileError::Missing)?;
        codec::validate_change(self, codec::Change::RemoveProvider(name, true))?;
        self.active_profile = None;
        self.profiles.clear();
        self.web_hub_administrators.clear();
        self.providers.remove(i);
        self.revision = revision;
        self.activate_local(now)?;
        Ok(())
    }
    /// Makes the local provider active when nothing else is: with no provider configured it
    /// adds `local` (local models on the CPU, used only once installed), and a local provider
    /// without a profile gets one named after it. Never downloads a model, never signs in
    /// anywhere, and does nothing while a Broker is configured. Returns whether it activated a
    /// profile.
    pub fn activate_local(&mut self, now: i64) -> Result<bool, ProfileError> {
        codec::check(self.limits)?;
        if self.broker().is_some() || self.active().is_ok() {
            return Ok(false);
        }
        self.ensure_default_local(now)?;
        let Some(provider) = self.providers.first().map(|p| p.name.clone()) else {
            return Err(ProfileError::Missing);
        };
        // A local provider that needs keys (a direct model API, a Broker binding or an S3
        // bucket) stays inactive until `login` supplies them; validation runs before any change.
        match self.replace_profile_data(
            ProfileData {
                name: provider.clone(),
                provider: provider.clone(),
                username: "local".into(),
                organization: None,
                teams: Vec::new(),
                credentials: ProfileCredentials::Local(LocalCredentials {
                    anonymous: false,
                    mcp_key: None,
                    broker_key: None,
                    embedding_api_key: None,
                    rerank_api_key: None,
                    s3: None,
                }),
            },
            now,
        ) {
            Ok(()) => {}
            Err(ProfileError::InvalidDocument) => return Ok(false),
            Err(error) => return Err(error),
        }
        self.activate(&provider)?;
        Ok(true)
    }
    /// Adds the default `local` provider when no provider is configured. Never creates a
    /// profile, key, session or login.
    pub fn ensure_default_local(&mut self, now: i64) -> Result<bool, ProfileError> {
        codec::check(self.limits)?;
        if !self.providers.is_empty() {
            return Ok(false);
        }
        let execution = LocalExecution {
            device: LocalDevice::Cpu,
            device_id: 0,
        };
        let revision = self.next_revision()?;
        valid_time(now)?;
        let record = ProviderRecord {
            name: "local".into(),
            revision,
            created_at: now,
            updated_at: now,
            config: ProviderConfig {
                kind: ProviderKind::Local {
                    allow_aws_credential_chain: false,
                    broker: None,
                },
                embedding: AiService::Local(execution),
                rerank: AiService::Local(execution),
                s3: S3Location {
                    bucket: None,
                    region: None,
                    endpoint: None,
                    prefix: None,
                    source: S3Source::LocalCredentials,
                },
            },
        };
        codec::validate_change(self, codec::Change::Provider(&record))?;
        self.providers.push(record);
        self.revision = revision;
        Ok(true)
    }
    /// Insert or replace a profile; the last write wins.
    pub fn replace_profile_data(
        &mut self,
        data: ProfileData,
        now: i64,
    ) -> Result<(), ProfileError> {
        self.replace_profile_body(ProfileBody::Named(data), now)
    }
    pub fn replace_broker_device_profile(
        &mut self,
        data: BrokerDeviceProfileData,
        now: i64,
    ) -> Result<(), ProfileError> {
        self.replace_profile_body(ProfileBody::BrokerDevice(data), now)
    }
    fn replace_profile_body(&mut self, data: ProfileBody, now: i64) -> Result<(), ProfileError> {
        let document_revision = self.next_revision()?;
        valid_time(now)?;
        let provider = self
            .provider(data.provider())
            .ok_or(ProfileError::Missing)?;
        let provider_revision = provider.revision;
        codec::validate_profile_body_input(&data, &provider.config, self.limits)?;
        let (index, revision, token_revision, created_at, replace) =
            match self.profile_index(data.name()) {
                Ok(i) => {
                    let old = &self.profiles[i];
                    (
                        i,
                        old.revision.checked_add(1).ok_or(ProfileError::Limit)?,
                        old.token_revision
                            .checked_add(1)
                            .ok_or(ProfileError::Limit)?,
                        old.created_at,
                        true,
                    )
                }
                Err(i) => (i, document_revision, document_revision, now, false),
            };
        let record = ProfileRecord {
            revision,
            token_revision,
            refresh_uncertain: false,
            provider_revision,
            created_at,
            updated_at: now.max(created_at),
            data,
        };
        codec::validate_change(self, codec::Change::Profile(&record))?;
        if replace {
            self.profiles[index] = record;
        } else {
            // One sign-in at a time: a new profile replaces the previous one.
            if !self.profiles.is_empty() {
                self.profiles.clear();
                self.active_profile = None;
            }
            let index = 0;
            reserve(
                &mut self.profiles,
                self.limits.profiles.min(self.limits.collection_entries),
            )?;
            self.profiles.insert(index, record);
        }
        self.revision = document_revision;
        Ok(())
    }
    /// `InvalidDocument` unless the document holds one provider with at most one sign-in,
    /// which is the active one: the only document auth.json loads. A mutation may pass
    /// through other states (a new sign-in before it is activated) but must not end in one.
    pub(crate) fn check_one_sign_in(&self) -> Result<(), ProfileError> {
        if codec::one_sign_in(self) {
            Ok(())
        } else {
            Err(ProfileError::InvalidDocument)
        }
    }
    /// The active provider and profile.
    pub fn active(&self) -> Result<(&ProviderRecord, &ProfileRecord), ProfileError> {
        let name = self
            .active_profile
            .as_deref()
            .ok_or(ProfileError::NoActive)?;
        let profile = self.profile(name).ok_or(ProfileError::Missing)?;
        let provider = self
            .provider(profile.provider())
            .ok_or(ProfileError::Missing)?;
        if provider.revision != profile.provider_revision {
            return Err(ProfileError::Stale);
        }
        Ok((provider, profile))
    }
    pub fn activate(&mut self, name: &str) -> Result<(), ProfileError> {
        let revision = self.next_revision()?;
        let profile = self.profile(name).ok_or(ProfileError::Missing)?;
        let provider = self
            .provider(profile.provider())
            .ok_or(ProfileError::Missing)?;
        if provider.revision != profile.provider_revision {
            return Err(ProfileError::Stale);
        }
        let selected_revision = profile
            .revision
            .checked_add(u64::from(self.active_profile.as_deref() != Some(name)))
            .ok_or(ProfileError::Limit)?;
        codec::validate_change(self, codec::Change::Active(name))?;
        let name = name.to_owned();
        let index = self
            .profile_index(&name)
            .map_err(|_| ProfileError::Missing)?;
        self.profiles[index].revision = selected_revision;
        self.active_profile = Some(name);
        self.revision = revision;
        Ok(())
    }
    /// Signs out. Under a Broker nothing is active until the next sign-in; the local
    /// provider gets a fresh profile without stored keys and stays active.
    pub fn logout(&mut self, name: Option<&str>, now: i64) -> Result<(), ProfileError> {
        self.sign_out(name)?;
        self.activate_local(now)?;
        Ok(())
    }
    fn sign_out(&mut self, name: Option<&str>) -> Result<(), ProfileError> {
        let revision = self.next_revision()?;
        let name = name
            .or(self.active_profile.as_deref())
            .ok_or(ProfileError::NoActive)?;
        let i = self
            .profile_index(name)
            .map_err(|_| ProfileError::Missing)?;
        let active = self.active_profile.as_deref() == Some(name);
        codec::validate_change(self, codec::Change::Logout(name))?;
        self.profiles.remove(i);
        if active {
            self.active_profile = None;
        }
        self.revision = revision;
        Ok(())
    }
    pub fn rotate_tokens(
        &mut self,
        name: &str,
        update: TokenUpdate,
        now: i64,
    ) -> Result<(), ProfileError> {
        let revision = self.next_revision()?;
        let i = self
            .profile_index(name)
            .map_err(|_| ProfileError::Missing)?;
        let p = &self.profiles[i];
        let provider = self.provider(p.provider()).ok_or(ProfileError::Missing)?;
        if provider.revision != p.provider_revision {
            return Err(ProfileError::Stale);
        }
        if !p
            .data()
            .is_some_and(|data| matches!(data.credentials, ProfileCredentials::Broker { .. }))
        {
            return Err(ProfileError::InvalidDocument);
        }
        let profile_revision = p.revision.checked_add(1).ok_or(ProfileError::Limit)?;
        let token_revision = p.token_revision.checked_add(1).ok_or(ProfileError::Limit)?;
        let now = now.max(p.updated_at);
        valid_time(now)?;
        codec::validate_token_update(&update, self.limits)?;
        codec::validate_change(self, codec::Change::Tokens(name, &update, now))?;
        let profile = &mut self.profiles[i];
        let ProfileBody::Named(data) = &mut profile.data else {
            return Err(ProfileError::InvalidDocument);
        };
        if let ProfileCredentials::Broker { tokens, .. } = &mut data.credentials {
            tokens.access_token = update.access_token;
            tokens.refresh_token = Some(update.refresh_token);
            if let ProfileIdentityUpdate::Replace { id_token, claims } = update.identity {
                tokens.id_token = id_token;
                data.username = claims.username;
                data.organization = claims.organization;
                data.teams = claims.teams;
            }
            tokens.expires_at = update.expires_at;
        }
        profile.revision = profile_revision;
        profile.token_revision = token_revision;
        profile.refresh_uncertain = false;
        profile.updated_at = now;
        self.revision = revision;
        Ok(())
    }

    /// Persist that a refresh request reached the Broker but its result is unknown.
    pub(crate) fn set_refresh_uncertain(
        &mut self,
        name: &str,
        uncertain: bool,
    ) -> Result<(), ProfileError> {
        let i = self
            .profile_index(name)
            .map_err(|_| ProfileError::Missing)?;
        let p = &self.profiles[i];
        if !p
            .data()
            .is_some_and(|data| matches!(data.credentials, ProfileCredentials::Broker { .. }))
        {
            return Err(ProfileError::InvalidDocument);
        }
        if p.refresh_uncertain == uncertain {
            return Ok(());
        }
        let revision = self.next_revision()?;
        let profile_revision = p.revision.checked_add(1).ok_or(ProfileError::Limit)?;
        codec::validate_change(self, codec::Change::RefreshUncertain(name, uncertain))?;
        self.profiles[i].refresh_uncertain = uncertain;
        self.profiles[i].revision = profile_revision;
        self.revision = revision;
        Ok(())
    }
}
fn reserve<T>(values: &mut Vec<T>, cap: usize) -> Result<(), ProfileError> {
    if values.len() >= cap {
        return Err(ProfileError::Limit);
    }
    if values.len() == values.capacity() {
        values
            .try_reserve_exact(1)
            .map_err(|_| ProfileError::Limit)?;
    }
    Ok(())
}
fn valid_time(value: i64) -> Result<(), ProfileError> {
    if value < 0 {
        Err(ProfileError::InvalidDocument)
    } else {
        Ok(())
    }
}
fn next_time(value: i64, previous: i64) -> Result<(), ProfileError> {
    valid_time(value)?;
    if value < previous {
        Err(ProfileError::InvalidDocument)
    } else {
        Ok(())
    }
}
pub(crate) fn valid_name(value: &str) -> Result<(), ProfileError> {
    if value.is_empty()
        || value.trim() != value
        || value
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\'))
    {
        Err(ProfileError::InvalidDocument)
    } else {
        Ok(())
    }
}
fn valid_text(value: &str) -> Result<(), ProfileError> {
    if value.is_empty() || value.trim() != value || value.chars().any(char::is_control) {
        Err(ProfileError::InvalidDocument)
    } else {
        Ok(())
    }
}
fn valid_url(value: &str, resource: bool) -> Result<(), ProfileError> {
    valid_text(value)?;
    let u = Url::parse(value).map_err(|_| ProfileError::InvalidDocument)?;
    if u.host_str().is_none()
        || !u.username().is_empty()
        || u.password().is_some()
        || !matches!(u.scheme(), "http" | "https")
        || u.fragment().is_some()
        || (resource && u.query().is_some())
    {
        return Err(ProfileError::InvalidDocument);
    }
    if u.scheme() == "http"
        && !matches!(u.host(), Some(url::Host::Domain("localhost")))
        && !u.host_str().is_some_and(|h| {
            h.trim_matches(['[', ']'])
                .parse::<IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
        })
    {
        return Err(ProfileError::InvalidDocument);
    }
    Ok(())
}
pub(crate) fn validate_direct_identity(
    model_revision: &str,
    recipe: &str,
) -> Result<(), ProfileError> {
    valid_text(model_revision)?;
    valid_text(recipe)
}
pub(crate) fn validate_direct(
    protocol: DirectProtocol,
    endpoint: &str,
    model: &str,
    dimensions: u32,
    request_dimensions: Option<u32>,
    batch_endpoint: Option<&str>,
) -> Result<(), ProfileError> {
    valid_url(endpoint, false)?;
    valid_text(model)?;
    if let Some(width) = request_dimensions {
        let native = match (protocol, model) {
            (DirectProtocol::OpenAi, "text-embedding-3-small") => 1536,
            (DirectProtocol::OpenAi, "text-embedding-3-large") => 3072,
            _ => return Err(ProfileError::InvalidDocument),
        };
        if width == 0 || width >= native || width != dimensions {
            return Err(ProfileError::InvalidDocument);
        }
    }
    if matches!(
        protocol,
        DirectProtocol::GoogleGemini1 | DirectProtocol::GoogleGemini2
    ) {
        let batch = batch_endpoint.ok_or(ProfileError::InvalidDocument)?;
        valid_url(endpoint, true)?;
        valid_url(batch, true)?;
        let name = model
            .strip_prefix("models/")
            .ok_or(ProfileError::InvalidDocument)?;
        if dimensions == 0
            || name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            return Err(ProfileError::InvalidDocument);
        }
        let single = Url::parse(endpoint).map_err(|_| ProfileError::InvalidDocument)?;
        let batch = Url::parse(batch).map_err(|_| ProfileError::InvalidDocument)?;
        let coherent = |url: &Url, operation: &str| {
            url.path()
                .strip_suffix(operation)
                .and_then(|p| p.strip_suffix(model))
                .is_some_and(|p| p.ends_with('/'))
        };
        if single.origin() != batch.origin()
            || !coherent(&single, ":embedContent")
            || !coherent(&batch, ":batchEmbedContents")
        {
            return Err(ProfileError::InvalidDocument);
        }
    } else if batch_endpoint.is_some() {
        return Err(ProfileError::InvalidDocument);
    }
    Ok(())
}
fn validate_config(config: &ProviderConfig) -> Result<(), ProfileError> {
    config.validate_ai_services()?;
    let broker = match &config.kind {
        ProviderKind::Local { broker, .. } => broker.as_ref(),
        ProviderKind::Broker(b) => Some(b),
    };
    if let Some(b) = broker {
        valid_url(&b.endpoint, false)?;
        if let Some(resource) = &b.mcp_resource {
            valid_url(resource, true)?;
        }
    }
    match &config.kind {
        ProviderKind::Local {
            allow_aws_credential_chain,
            broker,
        } => {
            if config.s3.source == S3Source::BrokerScope
                || (config.s3.source == S3Source::AwsChain && !allow_aws_credential_chain)
                || broker.as_ref().is_some_and(|b| b.mcp_resource.is_some())
            {
                return Err(ProfileError::InvalidDocument);
            }
        }
        ProviderKind::Broker(b) => {
            if b.allow_anonymous || config.s3.source != S3Source::BrokerScope {
                return Err(ProfileError::InvalidDocument);
            }
        }
    }
    if (matches!(config.embedding, AiService::Broker) || matches!(config.rerank, AiService::Broker))
        && broker.is_none()
    {
        return Err(ProfileError::InvalidDocument);
    }
    for service in [&config.embedding, &config.rerank] {
        if let AiService::Local(execution) = service {
            execution.validate_platform(cfg!(target_os = "macos"))?;
        }
    }
    for v in [&config.s3.bucket, &config.s3.region, &config.s3.prefix]
        .into_iter()
        .flatten()
    {
        valid_text(v)?;
    }
    if let Some(e) = &config.s3.endpoint {
        valid_url(e, false)?;
    }
    Ok(())
}
fn validate_data(data: &ProfileData, config: Option<&ProviderConfig>) -> Result<(), ProfileError> {
    valid_name(&data.name)?;
    valid_name(&data.provider)?;
    valid_profile_claims(&data.username, data.organization.as_deref(), &data.teams)?;
    match &data.credentials {
        ProfileCredentials::Local(c) => {
            if c.anonymous
                && (data.username != "anonymous"
                    || data.organization.is_some()
                    || !data.teams.is_empty()
                    || c.broker_key.is_some())
            {
                return Err(ProfileError::InvalidDocument);
            }
            for secret in [
                &c.mcp_key,
                &c.broker_key,
                &c.embedding_api_key,
                &c.rerank_api_key,
            ]
            .into_iter()
            .flatten()
            {
                valid_text(secret.expose())?;
            }
            if let Some(s3) = &c.s3 {
                if s3.access_key_id.is_some() != s3.secret_access_key.is_some()
                    || (s3.session_token.is_some() && s3.access_key_id.is_none())
                {
                    return Err(ProfileError::InvalidDocument);
                }
                for secret in [&s3.access_key_id, &s3.secret_access_key, &s3.session_token]
                    .into_iter()
                    .flatten()
                {
                    valid_text(secret.expose())?;
                }
                if let Some(t) = s3.expires_at {
                    valid_time(t)?;
                }
                if let Some(v) = &s3.aws_profile {
                    valid_text(v)?;
                }
            }
            if let Some(config) = config {
                let ProviderKind::Local {
                    allow_aws_credential_chain,
                    broker,
                } = &config.kind
                else {
                    return Err(ProfileError::InvalidDocument);
                };
                if c.anonymous && !broker.as_ref().is_some_and(|b| b.allow_anonymous) {
                    return Err(ProfileError::InvalidDocument);
                }
                if (matches!(config.embedding, AiService::Direct { .. })
                    && c.embedding_api_key.is_none())
                    || (matches!(config.rerank, AiService::Direct { .. })
                        && c.rerank_api_key.is_none())
                {
                    return Err(ProfileError::InvalidDocument);
                }
                if broker.is_some()
                    && c.broker_key.is_none()
                    && !broker.as_ref().is_some_and(|b| b.allow_anonymous)
                {
                    return Err(ProfileError::InvalidDocument);
                }
                if config.s3.bucket.is_some()
                    && !allow_aws_credential_chain
                    && !c
                        .s3
                        .as_ref()
                        .is_some_and(|s| s.access_key_id.is_some() || s.aws_profile.is_some())
                {
                    return Err(ProfileError::InvalidDocument);
                }
            }
        }
        ProfileCredentials::Broker {
            issuer,
            subject,
            tokens,
            ..
        } => {
            valid_url(issuer, false)?;
            valid_text(subject)?;
            valid_text(tokens.access_token.expose())?;
            valid_text(tokens.id_token.expose())?;
            if let Some(t) = &tokens.refresh_token {
                valid_text(t.expose())?;
            }
            valid_time(tokens.expires_at)?;
            if config.is_some_and(|c| !matches!(c.kind, ProviderKind::Broker(_))) {
                return Err(ProfileError::InvalidDocument);
            }
        }
    }
    Ok(())
}

fn validate_device_data(
    data: &BrokerDeviceProfileData,
    config: Option<&ProviderConfig>,
) -> Result<(), ProfileError> {
    valid_name(&data.name)?;
    valid_name(&data.provider)?;
    valid_url(&data.issuer, false)?;
    valid_text(&data.subject)?;
    valid_text(data.tokens.access_token.expose())?;
    valid_time(data.tokens.expires_at)?;
    if let Some(username) = &data.metadata.username {
        valid_text(username)?;
    }
    if let Some(organization) = &data.metadata.organization {
        valid_text(organization)?;
    }
    if let Some(teams) = &data.metadata.teams {
        for team in teams {
            valid_text(team)?;
        }
    }
    if let Some(config) = config {
        match &config.kind {
            // A service credential signs the installation in; web MCP clients still bring
            // their own tokens for the provider's MCP resource.
            ProviderKind::Broker(_) if data.service_credential => {}
            ProviderKind::Broker(broker) if broker.mcp_resource.is_none() => {}
            _ => return Err(ProfileError::InvalidDocument),
        }
    }
    Ok(())
}

fn valid_profile_claims(
    username: &str,
    organization: Option<&str>,
    teams: &[String],
) -> Result<(), ProfileError> {
    valid_text(username)?;
    if let Some(organization) = organization {
        valid_text(organization)?;
    }
    for team in teams {
        valid_text(team)?;
    }
    Ok(())
}
