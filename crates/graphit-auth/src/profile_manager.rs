//! Manage auth.json providers and profiles, and Broker login and refresh.
//! Every manager holds a principal with `ManageAuthProfiles`.
mod broker_login;
mod broker_refresh;
mod broker_service;
use crate::{
    AuthError, Permission, Principal, RoleIssuer,
    profile::{
        AuthDocument, LocalCredentials, ProfileCredentials, ProfileData, ProfileError,
        ProfileRecord, ProviderConfig, ProviderRecord,
    },
    store::{AuthPublicationEffect, AuthSnapshot, AuthStoreError},
};
pub use broker_login::{
    BrokerLoginError, BrokerLoginErrorKind, BrokerLoginSelection, InteractiveLoginConfig,
    InteractiveLoginError, InteractiveLoginLimits, InteractiveTransportError, ManagedBrokerLogin,
    ManagedDeviceBrokerLogin, ManagedInteractiveBrokerLogin, ReceivedDeviceBrokerLogin,
    ReceivedInteractiveBrokerLogin,
};
pub use broker_refresh::{BrokerRefreshError, BrokerRefreshErrorKind};
pub use broker_service::{BrokerServiceLogin, BrokerServiceLoginError};
use graphit_hub::policy::RequestContext;
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileManagerError {
    Authority(AuthError),
    Store(AuthStoreError),
}
impl fmt::Display for ProfileManagerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Authority(e) => e.fmt(f),
            Self::Store(e) => e.fmt(f),
        }
    }
}
impl std::error::Error for ProfileManagerError {}
impl From<AuthError> for ProfileManagerError {
    fn from(e: AuthError) -> Self {
        Self::Authority(e)
    }
}
impl From<AuthStoreError> for ProfileManagerError {
    fn from(e: AuthStoreError) -> Self {
        Self::Store(e)
    }
}
impl From<ProfileError> for ProfileManagerError {
    fn from(e: ProfileError) -> Self {
        Self::Store(AuthStoreError::Profile(e))
    }
}

pub struct NativeProfileManager<'a> {
    issuer: &'a RoleIssuer,
    request: &'a RequestContext<'a>,
}
impl<'a> NativeProfileManager<'a> {
    /// `request` bounds the Broker network calls of logins and refreshes.
    pub fn new(
        issuer: &'a RoleIssuer,
        principal: &Principal,
        request: &'a RequestContext<'a>,
    ) -> Result<Self, AuthError> {
        crate::authorize(principal, Permission::ManageAuthProfiles)?;
        Ok(Self { issuer, request })
    }

    pub fn snapshot(&self) -> Result<ManagedAuthSnapshot, ProfileManagerError> {
        Ok(ManagedAuthSnapshot {
            snapshot: self.issuer.store().load()?,
        })
    }

    fn publish(
        &self,
        mutation: impl FnOnce(&mut AuthDocument) -> Result<(), ProfileError>,
    ) -> Result<AuthPublicationEffect, ProfileManagerError> {
        Ok(self.issuer.store().mutate(mutation)?)
    }

    pub fn add_provider(
        &self,
        name: String,
        config: ProviderConfig,
        now: i64,
    ) -> Result<AuthPublicationEffect, ProfileManagerError> {
        self.publish(|doc| doc.add_provider(name, config, now))
    }
    pub fn update_provider(
        &self,
        name: &str,
        config: ProviderConfig,
        now: i64,
    ) -> Result<AuthPublicationEffect, ProfileManagerError> {
        self.publish(|doc| doc.update_provider(name, config, now))
    }
    pub fn remove_provider(
        &self,
        name: &str,
        now: i64,
    ) -> Result<AuthPublicationEffect, ProfileManagerError> {
        self.publish(|doc| doc.remove_provider(name, now))
    }
    /// Makes the local provider active when no Broker is configured and nothing is active.
    pub fn activate_local(&self, now: i64) -> Result<AuthPublicationEffect, ProfileManagerError> {
        self.publish(|doc| doc.activate_local(now).map(|_| ()))
    }
    pub fn logout(
        &self,
        name: Option<&str>,
        now: i64,
    ) -> Result<AuthPublicationEffect, ProfileManagerError> {
        self.publish(|doc| doc.logout(name, now))
    }
    /// Store the supplied Local credentials and activate the profile.
    pub fn install_local(
        &self,
        input: LocalProfileInput,
        now: i64,
    ) -> Result<AuthPublicationEffect, ProfileManagerError> {
        if input.name.len() > self.issuer.store().maximum_encoded_bytes() {
            return Err(ProfileError::Limit.into());
        }
        self.publish(|doc| {
            let name = input.name.clone();
            doc.replace_profile_data(
                ProfileData {
                    name: input.name,
                    provider: input.provider,
                    username: input.username,
                    organization: input.organization,
                    teams: input.teams,
                    credentials: ProfileCredentials::Local(input.credentials),
                },
                now,
            )?;
            doc.activate(&name)
        })
    }
}

/// Owned unverified Local data; optional keys are replaced, never automatically minted.
pub struct LocalProfileInput {
    pub name: String,
    pub provider: String,
    pub username: String,
    pub organization: Option<String>,
    pub teams: Vec<String>,
    pub credentials: LocalCredentials,
}

/// A read-only view of auth.json for listing providers and profiles.
pub struct ManagedAuthSnapshot {
    snapshot: AuthSnapshot,
}
impl ManagedAuthSnapshot {
    pub fn revision(&self) -> u64 {
        self.snapshot.document().revision()
    }
    pub fn was_present(&self) -> bool {
        self.snapshot.was_present()
    }
    pub fn active_name(&self) -> Option<&str> {
        self.snapshot.document().active_name()
    }
    pub fn providers(&self) -> impl ExactSizeIterator<Item = ProviderView<'_>> {
        self.snapshot
            .document()
            .providers()
            .iter()
            .map(|record| ProviderView { record })
    }
    pub fn profiles(&self) -> impl ExactSizeIterator<Item = ProfileView<'_>> {
        self.snapshot
            .document()
            .profiles()
            .iter()
            .map(|record| ProfileView { record })
    }
}
pub struct ProviderView<'a> {
    record: &'a ProviderRecord,
}
impl ProviderView<'_> {
    pub fn name(&self) -> &str {
        self.record.name()
    }
    pub fn revision(&self) -> u64 {
        self.record.revision()
    }
    pub fn created_at(&self) -> i64 {
        self.record.created_at()
    }
    pub fn updated_at(&self) -> i64 {
        self.record.updated_at()
    }
    pub fn config(&self) -> &ProviderConfig {
        self.record.config()
    }
}
pub struct ProfileView<'a> {
    record: &'a ProfileRecord,
}
impl ProfileView<'_> {
    pub fn name(&self) -> &str {
        self.record.name()
    }
    pub fn provider(&self) -> &str {
        self.record.provider()
    }
    pub fn username(&self) -> Option<&str> {
        match self.record.data() {
            Some(data) => Some(&data.username),
            None => self
                .record
                .broker_device_data()
                .and_then(|data| data.metadata.username.as_deref()),
        }
    }
    /// Stored identity assertions only, never a verified Broker identity.
    pub fn broker_identity(&self) -> Option<(&str, &str)> {
        if let Some(data) = self.record.broker_device_data() {
            return Some((&data.issuer, &data.subject));
        }
        match &self.record.data()?.credentials {
            ProfileCredentials::Broker {
                issuer, subject, ..
            } => Some((issuer, subject)),
            ProfileCredentials::Local(_) => None,
        }
    }
    pub fn broker_s3_disabled(&self) -> Option<bool> {
        if let Some(data) = self.record.broker_device_data() {
            return Some(data.s3_disabled);
        }
        match &self.record.data()?.credentials {
            ProfileCredentials::Broker { s3_disabled, .. } => Some(*s3_disabled),
            ProfileCredentials::Local(_) => None,
        }
    }
    /// Signed in with a Broker service credential.
    pub fn broker_service_credential(&self) -> bool {
        self.record
            .broker_device_data()
            .is_some_and(|data| data.service_credential)
    }
    pub fn local_anonymous(&self) -> Option<bool> {
        match &self.record.data()?.credentials {
            ProfileCredentials::Local(credentials) => Some(credentials.anonymous),
            ProfileCredentials::Broker { .. } => None,
        }
    }
    pub fn organization(&self) -> Option<&str> {
        match self.record.data() {
            Some(data) => data.organization.as_deref(),
            None => self
                .record
                .broker_device_data()
                .and_then(|data| data.metadata.organization.as_deref()),
        }
    }
    pub fn teams(&self) -> Option<impl ExactSizeIterator<Item = &str>> {
        let teams = match self.record.data() {
            Some(data) => Some(data.teams.as_slice()),
            None => self
                .record
                .broker_device_data()
                .and_then(|data| data.metadata.teams.as_deref()),
        };
        teams.map(|teams| teams.iter().map(String::as_str))
    }
    pub fn revision(&self) -> u64 {
        self.record.revision()
    }
    pub fn token_revision(&self) -> u64 {
        self.record.token_revision()
    }
    pub fn provider_revision(&self) -> u64 {
        self.record.provider_revision()
    }
    pub fn created_at(&self) -> i64 {
        self.record.created_at()
    }
    pub fn updated_at(&self) -> i64 {
        self.record.updated_at()
    }
}

#[cfg(test)]
mod tests;
