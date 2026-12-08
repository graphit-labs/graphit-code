//! Who is acting, with which permissions, in which project and USER namespace.
use crate::{
    AuthError, Permission,
    issuer::Shared,
    record_storage::{RecordStorageScope, RemoteRecordStorage},
};
use graphit_core::{
    artifact_store::{PublicationScope, StoreOwner, UserIdentity},
    module_settings::Module,
    version_context::VersionContext,
};
use graphit_hub::native::RoleCredentialReference;
use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};
use std::{fmt, io, sync::Arc, time::SystemTime};

/// Allow `principal` to act only when it holds `need`.
pub fn authorize(principal: &Principal, need: Permission) -> Result<(), AuthError> {
    if principal.has(need) {
        Ok(())
    } else {
        Err(AuthError::Denied)
    }
}

/// Server-derived attribution for records a principal writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Actor(ulid::Ulid);
impl Actor {
    pub(crate) fn derive(domain: &str, parts: &[&[u8]]) -> Self {
        let mut hash = Sha256::new();
        hash.update(domain.as_bytes());
        hash.update([0]);
        for part in parts {
            hash.update((part.len() as u64).to_be_bytes());
            hash.update(part);
        }
        let digest = hash.finalize();
        let mut bytes = [0; 16];
        bytes.copy_from_slice(&digest[..16]);
        Self(ulid::Ulid::from_bytes(bytes))
    }
    /// The owner of what an installation's daemon and the agents using its key write.
    /// Any installation derives it from the instance id the Broker relays in Now.
    pub fn runtime(installation_id: &str) -> Self {
        Self::derive("graphit-runtime-actor-v1", &[installation_id.as_bytes()])
    }
    /// Public 128-bit attribution; not a creation timestamp.
    pub fn identifier(&self) -> ulid::Ulid {
        self.0
    }
}

/// An attribution identifier this installation can name (see `RoleIssuer::known_actors`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KnownActor {
    /// The installation owner's runtime key: the daemon, the CLI and the agents using it.
    Runtime,
    /// The active Local profile, with its username.
    LocalProfile(String),
}

/// Claims of a locally verified Broker access token, plus the token itself for Broker calls.
#[derive(Clone)]
pub struct BrokerIdentity {
    pub issuer: String,
    pub subject: String,
    pub username: Option<String>,
    pub organization: Option<String>,
    pub teams: Vec<String>,
    pub expires_at: SystemTime,
    pub provider_revision: u64,
    pub(crate) bearer: SecretString,
}
impl BrokerIdentity {
    /// The access token, only for requests to this identity's own Broker.
    pub fn bearer_for_broker(&self) -> &str {
        self.bearer.expose_secret()
    }
}
impl fmt::Debug for BrokerIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BrokerIdentity")
            .field("issuer", &self.issuer)
            .field("subject", &self.subject)
            .finish_non_exhaustive()
    }
}

/// One helper-agent run; closing it revokes every credential minted for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RunId(pub(crate) u128);

#[derive(Clone, Debug)]
pub enum PrincipalKind {
    /// The installation owner: holds the runtime key or runs inside the daemon.
    Runtime,
    /// A caller holding the active Local profile's MCP key.
    Local { provider: String, profile: String },
    /// The runtime owner after verifying the active Broker profile's token.
    Native {
        provider: String,
        profile: String,
        identity: BrokerIdentity,
    },
    /// A helper-agent credential minted for one run and project.
    Role {
        reference: RoleCredentialReference,
        run: RunId,
    },
    /// A signed-in browser user of a Broker provider.
    Web {
        provider: String,
        identity: BrokerIdentity,
    },
    /// A remote MCP client presenting a Broker access token.
    Incoming {
        provider: String,
        identity: BrokerIdentity,
    },
}

/// Logical PROJECT selection: a project scope and its version.
#[derive(Clone, Copy)]
pub struct ProjectSelection<'a> {
    pub scope: &'a PublicationScope,
    pub version: &'a VersionContext,
}

/// An authenticated caller. Check it with [`authorize`] before each operation.
#[derive(Clone)]
pub struct Principal {
    pub(crate) shared: Arc<Shared>,
    kind: PrincipalKind,
    actor: Actor,
    permissions: Vec<Permission>,
    project: Option<(PublicationScope, VersionContext)>,
    user: Option<PublicationScope>,
}
impl fmt::Debug for Principal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Principal")
            .field("kind", &self.kind)
            .field("permissions", &self.permissions)
            .finish_non_exhaustive()
    }
}
impl Principal {
    pub(crate) fn new(
        shared: Arc<Shared>,
        kind: PrincipalKind,
        actor: Actor,
        permissions: Vec<Permission>,
        user: Option<PublicationScope>,
    ) -> Self {
        Self {
            shared,
            kind,
            actor,
            permissions,
            project: None,
            user,
        }
    }
    pub fn kind(&self) -> &PrincipalKind {
        &self.kind
    }
    pub fn actor(&self) -> Actor {
        self.actor.clone()
    }
    pub fn permissions(&self) -> &[Permission] {
        &self.permissions
    }
    pub fn has(&self, permission: Permission) -> bool {
        self.permissions.contains(&permission)
    }
    /// The installation scope this principal belongs to.
    pub fn installation(&self) -> &PublicationScope {
        &self.shared.realm
    }
    /// The verified Broker identity behind a Native, Web or Incoming principal.
    pub fn identity(&self) -> Option<&BrokerIdentity> {
        match &self.kind {
            PrincipalKind::Native { identity, .. }
            | PrincipalKind::Web { identity, .. }
            | PrincipalKind::Incoming { identity, .. } => Some(identity),
            _ => None,
        }
    }
    /// The Broker provider a Native, Web or Incoming principal signed in with.
    pub fn provider(&self) -> Option<&str> {
        match &self.kind {
            PrincipalKind::Local { provider, .. }
            | PrincipalKind::Native { provider, .. }
            | PrincipalKind::Web { provider, .. }
            | PrincipalKind::Incoming { provider, .. } => Some(provider),
            _ => None,
        }
    }
    /// The selected project; `Denied` when none was selected.
    pub fn project(&self) -> Result<ProjectSelection<'_>, AuthError> {
        self.project
            .as_ref()
            .map(|(scope, version)| ProjectSelection { scope, version })
            .ok_or(AuthError::Denied)
    }
    /// Act in `project`. Role credentials stay bound to the project they were minted for;
    /// Broker users get projects only through [`crate::RoleIssuer::broker_project`].
    pub fn with_project(&self, project: ProjectSelection<'_>) -> Result<Self, AuthError> {
        if !matches!(project.scope.owner(), StoreOwner::Project { .. })
            || project.version.scope() != project.scope.owner_root()
            || project.scope.brand() != self.shared.realm.brand()
        {
            return Err(AuthError::Denied);
        }
        match &self.kind {
            PrincipalKind::Web { .. } | PrincipalKind::Incoming { .. } => {
                return Err(AuthError::Denied);
            }
            PrincipalKind::Role { .. } => {
                return match &self.project {
                    Some((scope, version))
                        if scope == project.scope && version == project.version =>
                    {
                        Ok(self.clone())
                    }
                    _ => Err(AuthError::Denied),
                };
            }
            _ => {}
        }
        Ok(self.in_project(project))
    }
    pub(crate) fn in_project(&self, project: ProjectSelection<'_>) -> Self {
        let mut principal = self.clone();
        principal.project = Some((project.scope.clone(), project.version.clone()));
        principal
    }
    /// A Broker project admission for `need`: this principal in `project`, granted `need`,
    /// without the base write permissions the Broker did not approve for this project.
    pub(crate) fn admitted(&self, project: ProjectSelection<'_>, need: Permission) -> Self {
        const WRITES: [Permission; 5] = [
            Permission::WriteMemory,
            Permission::WriteFencedMemory,
            Permission::MutateUser,
            Permission::MutateModule(Module::Knowledge),
            Permission::MutateModule(Module::Answer),
        ];
        let mut principal = self.in_project(project);
        principal
            .permissions
            .retain(|permission| *permission == need || !WRITES.contains(permission));
        principal.granting(need)
    }
    pub(crate) fn granting(mut self, permission: Permission) -> Self {
        if !self.permissions.contains(&permission) {
            self.permissions.push(permission);
        }
        self
    }
    /// The USER namespace (private memory and knowledge) this principal owns.
    pub fn user(&self) -> Result<&PublicationScope, AuthError> {
        self.user.as_ref().ok_or(AuthError::Denied)
    }
    pub fn user_identity(&self) -> Result<&UserIdentity, AuthError> {
        match self.user()?.owner() {
            StoreOwner::User { identity, .. } => Ok(identity),
            _ => Err(AuthError::Denied),
        }
    }
    /// Remote S3 storage for this principal's records, when its provider configures one.
    pub async fn record_storage(
        &self,
        scope: RecordStorageScope,
    ) -> io::Result<Option<RemoteRecordStorage>> {
        let Some(resolver) = self.shared.record_storage.get() else {
            return Ok(None);
        };
        resolver.resolve(self, scope).await
    }
}
