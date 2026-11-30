//! Refresh the active Broker profile's tokens (refresh-token rotation).
use super::{NativeProfileManager, ProfileManagerError};
use crate::{
    broker::{
        BrokerMetadata, BrokerRequestContext,
        oauth::{
            FinalNativeTokens, GuardedNativeError, NativeError, NativeErrorKind, NativeFlowGate,
            NativeOAuth, RemoteEffect,
        },
    },
    profile::{
        ProfileClaimsUpdate, ProfileCredentials, ProfileError, ProfileIdentityUpdate, ProviderKind,
        Secret, TokenUpdate,
    },
    store::{AuthPublicationEffect, AuthStore, AuthStoreError},
};
use secrecy::SecretString;
use std::fmt;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BrokerRefreshErrorKind {
    Manager(ProfileManagerError),
    OAuth(NativeErrorKind),
    ServiceMismatch,
    IdentityMismatch,
    /// Another refresh of this profile is running.
    Busy,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BrokerRefreshError {
    kind: BrokerRefreshErrorKind,
    remote: RemoteEffect,
}
impl BrokerRefreshError {
    pub fn kind(self) -> BrokerRefreshErrorKind {
        self.kind
    }
    pub fn remote_effect(self) -> RemoteEffect {
        self.remote
    }
    fn native(error: NativeError) -> Self {
        Self {
            kind: BrokerRefreshErrorKind::OAuth(error.kind()),
            remote: error.effect(),
        }
    }
}
impl fmt::Display for BrokerRefreshError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            BrokerRefreshErrorKind::Manager(error) => error.fmt(f),
            BrokerRefreshErrorKind::OAuth(kind) => write!(
                f,
                "native Broker refresh failed: {kind:?} ({:?})",
                self.remote
            ),
            BrokerRefreshErrorKind::ServiceMismatch => {
                f.write_str("Broker refresh service mismatch")
            }
            BrokerRefreshErrorKind::IdentityMismatch => {
                f.write_str("Broker refresh identity mismatch")
            }
            BrokerRefreshErrorKind::Busy => f.write_str("Broker refresh already running"),
        }
    }
}
impl std::error::Error for BrokerRefreshError {}
fn before(kind: BrokerRefreshErrorKind) -> BrokerRefreshError {
    BrokerRefreshError {
        kind,
        remote: RemoteEffect::NotSent,
    }
}
fn after(kind: BrokerRefreshErrorKind) -> BrokerRefreshError {
    BrokerRefreshError {
        kind,
        remote: RemoteEffect::MayHaveApplied,
    }
}
fn store(error: AuthStoreError) -> BrokerRefreshErrorKind {
    BrokerRefreshErrorKind::Manager(ProfileManagerError::Store(error))
}
fn profile(error: ProfileError) -> BrokerRefreshErrorKind {
    store(AuthStoreError::Profile(error))
}

/// Persists "a refresh request may have reached the Broker" right before it is sent, so a
/// crash after the rotation cannot silently reuse a consumed refresh token.
struct MarkBeforeSend<'s> {
    store: &'s AuthStore,
    profile: &'s str,
    issuer: &'s str,
    marked: bool,
}
impl NativeFlowGate for MarkBeforeSend<'_> {
    type Error = BrokerRefreshError;
    fn before_metadata(
        &mut self,
        _: &NativeOAuth<'_>,
        _: BrokerRequestContext<'_>,
    ) -> Result<(), Self::Error> {
        Ok(())
    }
    fn before_post(
        &mut self,
        _: &NativeOAuth<'_>,
        metadata: &BrokerMetadata,
        _: BrokerRequestContext<'_>,
    ) -> Result<(), Self::Error> {
        if metadata.issuer() != self.issuer {
            return Err(before(BrokerRefreshErrorKind::IdentityMismatch));
        }
        self.store
            .mutate(|document| document.set_refresh_uncertain(self.profile, true))
            .map_err(|e| before(store(e)))?;
        self.marked = true;
        Ok(())
    }
}

impl NativeProfileManager<'_> {
    /// Rotate the active Broker profile's tokens through `oauth`.
    pub async fn refresh_broker(
        &self,
        oauth: &NativeOAuth<'_>,
        now: i64,
    ) -> Result<AuthPublicationEffect, BrokerRefreshError> {
        let auth = self.issuer.store();
        let name = {
            let snapshot = auth.load().map_err(|e| before(store(e)))?;
            let (_, selected) = snapshot
                .document()
                .active()
                .map_err(|e| before(profile(e)))?;
            selected.name().to_owned()
        };
        // Read the tokens only under the per-profile guard, so a refresh that ran right
        // after another never resends the refresh token that one already consumed.
        let _guard = auth
            .try_refresh(&name)
            .ok_or_else(|| before(BrokerRefreshErrorKind::Busy))?;
        let snapshot = auth.load().map_err(|e| before(store(e)))?;
        let (provider, selected) = snapshot
            .document()
            .active()
            .map_err(|e| before(profile(e)))?;
        if selected.name() != name {
            return Err(before(BrokerRefreshErrorKind::Busy));
        }
        let ProviderKind::Broker(config) = &provider.config().kind else {
            return Err(before(profile(ProfileError::InvalidDocument)));
        };
        let Some(ProfileCredentials::Broker {
            issuer,
            subject,
            tokens: prior,
            ..
        }) = selected.data().map(|data| &data.credentials)
        else {
            return Err(before(profile(ProfileError::InvalidDocument)));
        };
        let old_refresh = prior
            .refresh_token
            .as_ref()
            .map(Secret::expose)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| before(profile(ProfileError::InvalidDocument)))?;
        if selected.refresh_uncertain() {
            return Err(after(BrokerRefreshErrorKind::OAuth(
                NativeErrorKind::InvalidRotation,
            )));
        }
        if !oauth.matches_provider(
            &config.endpoint,
            config.mcp_resource.as_deref(),
            provider.revision(),
        ) {
            return Err(before(BrokerRefreshErrorKind::ServiceMismatch));
        }
        let context = BrokerRequestContext::new(self.request.snapshot());
        let mut gate = MarkBeforeSend {
            store: auth,
            profile: &name,
            issuer,
            marked: false,
        };
        let result = oauth
            .refresh_guarded(old_refresh, subject, context, &mut gate)
            .await
            .map_err(|error| match error {
                GuardedNativeError::Native(error) => BrokerRefreshError::native(error),
                GuardedNativeError::Admission(error) => error,
            });
        let tokens = match result {
            Ok(tokens) => tokens,
            Err(error) => {
                if gate.marked && error.remote_effect() == RemoteEffect::NotSent {
                    auth.mutate(|document| document.set_refresh_uncertain(&name, false))
                        .map_err(|e| before(store(e)))?;
                }
                return Err(error);
            }
        };
        let identity = tokens
            .identity(context)
            .map_err(BrokerRefreshError::native)?;
        if identity.issuer() != issuer
            || identity.subject() != subject
            || identity.provider_revision() != provider.revision()
        {
            return Err(after(BrokerRefreshErrorKind::IdentityMismatch));
        }
        let update = token_update(&tokens, context).map_err(after)?;
        auth.mutate(|document| document.rotate_tokens(&name, update, now))
            .map_err(|e| after(store(e)))
    }
}

fn token_update(
    tokens: &FinalNativeTokens<'_>,
    context: BrokerRequestContext<'_>,
) -> Result<TokenUpdate, BrokerRefreshErrorKind> {
    let native = |error: NativeError| BrokerRefreshErrorKind::OAuth(error.kind());
    let secret = |value: &str| Secret::new(SecretString::from(value.to_owned()));
    let identity = tokens.identity(context).map_err(native)?;
    let refresh = tokens
        .refresh_token(context)
        .map_err(native)?
        .ok_or(BrokerRefreshErrorKind::IdentityMismatch)?;
    let identity = match (
        tokens.id_token(context).map_err(native)?,
        identity.profile_claims(),
    ) {
        (None, None) => ProfileIdentityUpdate::Preserve,
        (Some(id), Some(claims)) => ProfileIdentityUpdate::Replace {
            id_token: secret(id),
            claims: ProfileClaimsUpdate {
                username: claims.username().to_owned(),
                organization: claims.organization().map(str::to_owned),
                teams: claims.teams().to_vec(),
            },
        },
        _ => return Err(BrokerRefreshErrorKind::IdentityMismatch),
    };
    Ok(TokenUpdate {
        access_token: secret(tokens.access_token(context).map_err(native)?),
        refresh_token: secret(refresh),
        identity,
        expires_at: tokens.expires_at_micros(context).map_err(native)?,
    })
}
