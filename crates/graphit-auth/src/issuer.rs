//! The installation's authentication state: who may call, and the role credentials it minted.
use crate::{
    AuthError, AuthPolicy, Permission, RoleDefinition,
    broker::{
        BrokerError, BrokerRequestContext, BrokerVerifier,
        project_access::{BrokerProjectAccess, BrokerProjectError},
    },
    policy::canonical,
    principal::{
        Actor, BrokerIdentity, KnownActor, Principal, PrincipalKind, ProjectSelection, RunId,
    },
    profile::{ProfileCredentials, ProfileError, ProviderKind, WebHubScope},
    record_storage::RecordStorageResolver,
    services::ServiceUseError,
    store::AuthStore,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use graphit_core::{
    artifact_store::{PublicationScope, StoreOwner, UserIdentity},
    installation_identity::InstallationId,
    module_settings::Module,
    project_paths::InstallationPaths,
    runtime_key::RuntimeKeyOwner,
    version_context::VersionContext,
};
use graphit_hub::{native::RoleCredentialReference, policy::RequestContext};
use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant, SystemTime},
};
use subtle::ConstantTimeEq;

/// A role credential for one helper-agent run. Expose it only to deliver it to that agent.
pub struct RoleBearer(SecretString);
impl RoleBearer {
    pub fn expose_for_transport(&self) -> &str {
        self.0.expose_secret()
    }
}
pub struct IssuedRole {
    pub run: RunId,
    pub bearer: RoleBearer,
}

struct RoleGrant {
    reference: RoleCredentialReference,
    binding: graphit_hub::NativeBinding,
    run: RunId,
    permissions: Vec<Permission>,
    project: (PublicationScope, VersionContext),
    expires: Instant,
}

pub(crate) struct Shared {
    pub(crate) realm: PublicationScope,
    pub(crate) installation: InstallationId,
    paths: InstallationPaths,
    pub(crate) runtime: Arc<RuntimeKeyOwner>,
    pub(crate) store: Arc<AuthStore>,
    pub(crate) policy: AuthPolicy,
    roles: Mutex<HashMap<[u8; 32], RoleGrant>>,
    pub(crate) record_storage: OnceLock<Arc<dyn RecordStorageResolver>>,
}

/// Authenticates callers of one installation and mints helper-agent role credentials.
pub struct RoleIssuer {
    shared: Arc<Shared>,
}
impl RoleIssuer {
    pub fn new(
        realm: &PublicationScope,
        runtime: Arc<RuntimeKeyOwner>,
        store: Arc<AuthStore>,
        mut policy: AuthPolicy,
    ) -> Result<Self, AuthError> {
        let StoreOwner::Installation { installation_id } = realm.owner() else {
            return Err(AuthError::Invalid);
        };
        let root = realm.owner_root();
        if runtime.root() != root || store.root() != root {
            return Err(AuthError::Invalid);
        }
        let paths = InstallationPaths::resolve(realm.brand().clone(), root, None, Some(root))
            .map_err(|_| AuthError::Invalid)?;
        policy.runtime = canonical(&policy.runtime)?;
        policy.local = canonical(&policy.local)?;
        policy.native = canonical(&policy.native)?;
        policy.web.user = canonical(&policy.web.user)?;
        Ok(Self {
            shared: Arc::new(Shared {
                realm: realm.clone(),
                installation: installation_id.clone(),
                paths,
                runtime,
                store,
                policy,
                roles: Mutex::new(HashMap::new()),
                record_storage: OnceLock::new(),
            }),
        })
    }

    pub fn store(&self) -> &AuthStore {
        &self.shared.store
    }
    /// The active profile's provider name when that provider is a Broker.
    pub fn active_broker(&self) -> Option<String> {
        let snapshot = self.shared.store.load().ok()?;
        let (provider, _) = snapshot.document().active().ok()?;
        matches!(provider.config().kind, ProviderKind::Broker(_))
            .then(|| provider.name().to_owned())
    }
    pub fn installation(&self) -> &PublicationScope {
        &self.shared.realm
    }
    /// Attribution identifiers this installation can name: its own runtime owner (the
    /// daemon and the agents that use its key) and the active Local profile, if any.
    pub fn known_actors(&self) -> Vec<(Actor, KnownActor)> {
        let mut known = vec![(self.runtime_actor(), KnownActor::Runtime)];
        if let Ok(snapshot) = self.shared.store.load()
            && let Ok((provider, profile)) = snapshot.document().active()
            && matches!(provider.config().kind, ProviderKind::Local { .. })
            && let Some(data) = profile.data()
        {
            known.push((
                Actor::derive(
                    "graphit-local-task-principal-v1",
                    &[provider.name().as_bytes(), data.name.as_bytes()],
                ),
                KnownActor::LocalProfile(data.username.clone()),
            ));
        }
        known
    }
    pub fn policy(&self) -> &AuthPolicy {
        &self.shared.policy
    }
    pub fn set_record_storage_resolver(
        &self,
        resolver: Arc<dyn RecordStorageResolver>,
    ) -> Result<(), AuthError> {
        self.shared
            .record_storage
            .set(resolver)
            .map_err(|_| AuthError::Invalid)
    }

    /// The installation owner acting inside this process (daemon jobs, the CLI after startup).
    pub fn installation_principal(&self) -> Principal {
        let user = self
            .local_user_active()
            .then(|| self.local_user())
            .flatten();
        Principal::new(
            Arc::clone(&self.shared),
            PrincipalKind::Runtime,
            self.runtime_actor(),
            self.shared.policy.runtime.clone(),
            user,
        )
    }

    /// A caller presenting the daemon's runtime key.
    pub fn authenticate_runtime(&self, raw: &str) -> Result<Principal, AuthError> {
        if !self.shared.runtime.matches(raw.as_bytes()) {
            return Err(AuthError::Denied);
        }
        Ok(self.installation_principal())
    }

    /// A caller presenting the active Local profile's MCP key.
    pub fn authenticate_local(&self, raw: &str) -> Result<Principal, AuthError> {
        let snapshot = self.shared.store.load().map_err(store_error)?;
        let document = snapshot.document();
        let (provider, profile) = document.active().map_err(|_| AuthError::Denied)?;
        if !matches!(provider.config().kind, ProviderKind::Local { .. }) {
            return Err(AuthError::Denied);
        }
        let Some(data) = profile.data() else {
            return Err(AuthError::Denied);
        };
        let ProfileCredentials::Local(credentials) = &data.credentials else {
            return Err(AuthError::Denied);
        };
        let key = credentials.mcp_key.as_ref().ok_or(AuthError::Denied)?;
        if raw.is_empty() || !digest_eq(raw.as_bytes(), key.expose().as_bytes()) {
            return Err(AuthError::Denied);
        }
        Ok(Principal::new(
            Arc::clone(&self.shared),
            PrincipalKind::Local {
                provider: provider.name().to_owned(),
                profile: profile.name().to_owned(),
            },
            Actor::derive(
                "graphit-local-task-principal-v1",
                &[provider.name().as_bytes(), data.name.as_bytes()],
            ),
            self.shared.policy.local.clone(),
            self.local_user(),
        ))
    }

    /// Verify the active Broker profile's stored access token for the runtime owner.
    /// The result adds the Native installation permissions and the owner's Broker USER namespace.
    pub async fn authenticate_native(
        &self,
        owner: &Principal,
        verifier: &BrokerVerifier,
        original: &RequestContext<'_>,
    ) -> Result<Principal, ServiceUseError> {
        if !matches!(owner.kind(), PrincipalKind::Runtime) {
            return Err(AuthError::Denied.into());
        }
        let snapshot = self.shared.store.load()?;
        let (provider, profile) = snapshot.document().active()?;
        let ProviderKind::Broker(binding) = &provider.config().kind else {
            return Err(ServiceUseError::WrongMode);
        };
        let credentials = profile
            .broker_credentials()
            .ok_or(ServiceUseError::WrongMode)?;
        if credentials.issuer != binding.endpoint
            || !verifier.matches_service_binding(
                &binding.endpoint,
                binding.mcp_resource.as_deref(),
                provider.revision(),
            )
        {
            return Err(AuthError::Denied.into());
        }
        if credentials.device && credentials.expiry() <= SystemTime::now() {
            return Err(ServiceUseError::LoginRequired);
        }
        if credentials.service_credential {
            // An opaque service credential: the Broker verifies it on every call, and the
            // identity it named at sign-in is the installation's.
            let data = profile
                .broker_device_data()
                .ok_or(ServiceUseError::WrongMode)?;
            let identity = BrokerIdentity {
                issuer: data.issuer.clone(),
                subject: data.subject.clone(),
                username: data.metadata.username.clone(),
                organization: data.metadata.organization.clone(),
                teams: data.metadata.teams.clone().unwrap_or_default(),
                expires_at: credentials.expiry(),
                provider_revision: provider.revision(),
                bearer: SecretString::from(credentials.access_token.expose().to_owned()),
            };
            return Ok(self.native_principal(owner, provider.name(), profile.name(), identity)?);
        }
        let verified = verifier
            .verify_refresh(
                credentials.access_token.expose(),
                None,
                credentials.subject,
                BrokerRequestContext::new(original.snapshot()),
            )
            .await?;
        if verified.issuer() != credentials.issuer || verified.subject() != credentials.subject {
            return Err(AuthError::Denied.into());
        }
        let identity = BrokerIdentity {
            issuer: verified.issuer().to_owned(),
            subject: verified.subject().to_owned(),
            username: verified.username().map(str::to_owned),
            organization: verified.organization().map(str::to_owned),
            teams: verified.teams().to_vec(),
            expires_at: verified.expires_at(),
            provider_revision: provider.revision(),
            bearer: SecretString::from(credentials.access_token.expose().to_owned()),
        };
        Ok(self.native_principal(owner, provider.name(), profile.name(), identity)?)
    }

    fn native_principal(
        &self,
        owner: &Principal,
        provider: &str,
        profile: &str,
        identity: BrokerIdentity,
    ) -> Result<Principal, AuthError> {
        let user = self.broker_user(&identity);
        let mut permissions = self.shared.policy.runtime.clone();
        permissions.extend(self.shared.policy.native.iter().copied());
        let permissions = canonical(&permissions)?;
        Ok(Principal::new(
            Arc::clone(&self.shared),
            PrincipalKind::Native {
                provider: provider.to_owned(),
                profile: profile.to_owned(),
                identity,
            },
            owner.actor(),
            permissions,
            user,
        ))
    }

    /// A remote MCP client whose Broker access token `verifier` accepted for `provider`.
    pub fn incoming_principal(
        &self,
        identity: BrokerIdentity,
        verifier: &BrokerVerifier,
        provider: &str,
    ) -> Result<Principal, AuthError> {
        self.check_broker_provider(&identity, verifier, provider, true)?;
        let permissions = self.shared.policy.web.user.clone();
        Ok(self.broker_principal(
            PrincipalKind::Incoming {
                provider: provider.to_owned(),
                identity,
            },
            permissions,
        ))
    }

    /// A signed-in browser user of `provider`.
    pub fn web_principal(
        &self,
        identity: BrokerIdentity,
        verifier: &BrokerVerifier,
        provider: &str,
    ) -> Result<Principal, AuthError> {
        self.check_broker_provider(&identity, verifier, provider, false)?;
        let permissions = self.shared.policy.web.user.clone();
        Ok(self.broker_principal(
            PrincipalKind::Web {
                provider: provider.to_owned(),
                identity,
            },
            permissions,
        ))
    }

    fn broker_principal(&self, kind: PrincipalKind, permissions: Vec<Permission>) -> Principal {
        let (PrincipalKind::Web { identity, .. } | PrincipalKind::Incoming { identity, .. }) =
            &kind
        else {
            unreachable!("Broker principal")
        };
        let actor = Actor::derive(
            "graphit-web-actor-v1",
            &[
                self.shared.installation.as_str().as_bytes(),
                identity.issuer.as_bytes(),
                identity.subject.as_bytes(),
            ],
        );
        let user = self.broker_user(identity);
        Principal::new(Arc::clone(&self.shared), kind, actor, permissions, user)
    }

    fn check_broker_provider(
        &self,
        identity: &BrokerIdentity,
        verifier: &BrokerVerifier,
        provider: &str,
        incoming: bool,
    ) -> Result<(), AuthError> {
        let snapshot = self.shared.store.load().map_err(store_error)?;
        let record = snapshot
            .document()
            .provider(provider)
            .ok_or(AuthError::Denied)?;
        let ProviderKind::Broker(binding) = &record.config().kind else {
            return Err(AuthError::Denied);
        };
        let resource = if incoming {
            binding.mcp_resource.as_deref()
        } else {
            verifier.resource()
        };
        if identity.issuer != binding.endpoint
            || identity.provider_revision != record.revision()
            || (incoming && binding.mcp_resource.is_none())
            || !verifier.matches_service_binding(&binding.endpoint, resource, record.revision())
        {
            return Err(AuthError::Denied);
        }
        Ok(())
    }

    /// Ask the Broker whether a Web or Incoming user may use `need` in `project`.
    /// `need` is `Read(module)`, `WriteMemory`/`WriteFencedMemory`, a Task write or
    /// `MutateModule(Answer)` (shared Answers).
    pub async fn broker_project(
        &self,
        principal: &Principal,
        backend: &BrokerProjectAccess,
        project: ProjectSelection<'_>,
        need: Permission,
        original: &RequestContext<'_>,
    ) -> Result<Principal, BrokerProjectError> {
        let (module, write) = match need {
            Permission::Read(module) => (module, false),
            // Web users and web MCP clients (Incoming) write Memory the same way.
            Permission::WriteMemory | Permission::WriteFencedMemory => (Module::Memory, true),
            Permission::WriteTask | Permission::WriteOwnTask => (Module::Task, true),
            Permission::MutateModule(Module::Answer) => (Module::Answer, true),
            _ => return Err(AuthError::Denied.into()),
        };
        let identity = match principal.kind() {
            PrincipalKind::Web { identity, .. } | PrincipalKind::Incoming { identity, .. } => {
                identity
            }
            _ => return Err(AuthError::Denied.into()),
        };
        let StoreOwner::Project { project_id } = project.scope.owner() else {
            return Err(AuthError::Denied.into());
        };
        if project.version.scope() != project.scope.owner_root() {
            return Err(AuthError::Denied.into());
        }
        if identity.expires_at <= SystemTime::now() {
            return Err(BrokerProjectError::Authentication(
                BrokerError::InvalidToken,
            ));
        }
        backend
            .authorize(identity, *project_id, module, write, original)
            .await?;
        Ok(principal.admitted(project, need))
    }

    /// Grant Hub mutation to a Web user listed as a Hub administrator in auth.json.
    pub fn web_hub_admin(
        &self,
        principal: &Principal,
        scope: WebHubScope,
    ) -> Result<Principal, AuthError> {
        let PrincipalKind::Web { provider, identity } = principal.kind() else {
            return Err(AuthError::Denied);
        };
        let snapshot = self.shared.store.load().map_err(store_error)?;
        let admin = snapshot
            .document()
            .web_hub_administrators()
            .iter()
            .any(|entry| {
                &entry.provider == provider
                    && entry.issuer == identity.issuer
                    && entry.subject == identity.subject
                    && entry.scopes.contains(&scope)
            });
        if !admin || (scope == WebHubScope::Project && principal.project().is_err()) {
            return Err(AuthError::Denied);
        }
        Ok(principal
            .clone()
            .granting(Permission::MutateModule(Module::Hub)))
    }

    /// Mint a role credential for one new run in `project`.
    pub fn issue_role(
        &self,
        parent: &Principal,
        definition: &RoleDefinition,
        project: ProjectSelection<'_>,
        permissions: &[Permission],
        lifetime: Duration,
    ) -> Result<IssuedRole, AuthError> {
        if !matches!(
            parent.kind(),
            PrincipalKind::Runtime | PrincipalKind::Local { .. } | PrincipalKind::Native { .. }
        ) {
            return Err(AuthError::Denied);
        }
        crate::authorize(parent, Permission::ManageAccessGrants)?;
        let permissions = canonical(permissions)?;
        let role = definition.reference().role();
        if permissions.iter().any(|permission| {
            !permission.allowed(role)
                || !definition.permissions().contains(permission)
                || !parent.has(*permission)
        }) {
            return Err(AuthError::Denied);
        }
        // A role cannot be granted external effects, but its records live where its parent's
        // do: it inherits the parent's remote-request permission, which remote record
        // storage requires.
        let remote = Permission::External(crate::ExternalEffect::RemoteRequest);
        let permissions = if parent.has(remote) {
            canonical(&[permissions.as_slice(), &[remote]].concat())?
        } else {
            permissions
        };
        // Validates the project selection exactly as `with_project` does.
        parent.with_project(project)?;
        let expires = Instant::now()
            .checked_add(lifetime)
            .ok_or(AuthError::Invalid)?;
        let mut random = secrecy::zeroize::Zeroizing::new([0u8; 48]);
        getrandom::fill(&mut random[..]).map_err(|_| AuthError::Unavailable)?;
        let run = RunId(u128::from_le_bytes(
            random[32..].try_into().expect("16 bytes"),
        ));
        let token = format!("gr1_{}", URL_SAFE_NO_PAD.encode(&random[..32]));
        let hash: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        let mut roles = self.roles()?;
        let now = Instant::now();
        roles.retain(|_, grant| grant.expires > now);
        roles.insert(
            hash,
            RoleGrant {
                reference: definition.reference().clone(),
                binding: definition.binding(),
                run,
                permissions,
                project: (project.scope.clone(), project.version.clone()),
                expires,
            },
        );
        Ok(IssuedRole {
            run,
            bearer: RoleBearer(SecretString::from(token)),
        })
    }

    /// The principal for a role credential minted by [`Self::issue_role`].
    pub fn verify_role(&self, raw: &str) -> Result<Principal, AuthError> {
        let hash: [u8; 32] = Sha256::digest(raw.as_bytes()).into();
        let mut roles = self.roles()?;
        let grant = roles.get(&hash).ok_or(AuthError::Denied)?;
        if grant.expires <= Instant::now() {
            roles.remove(&hash);
            return Err(AuthError::Expired);
        }
        let reference = grant.reference.clone();
        let actor = Actor::derive(
            "graphit-run-actor-v1",
            &[
                &grant.run.0.to_le_bytes(),
                reference.role().as_str().as_bytes(),
            ],
        );
        let principal = Principal::new(
            Arc::clone(&self.shared),
            PrincipalKind::Role {
                reference,
                run: grant.run,
            },
            actor,
            grant.permissions.clone(),
            None,
        );
        let (scope, version) = &grant.project;
        Ok(principal.in_project(ProjectSelection { scope, version }))
    }

    /// [`Self::verify_role`] for a caller that states the native binding it runs under:
    /// a role credential only works for the binding it was minted for.
    pub fn verify_role_for(
        &self,
        raw: &str,
        binding: graphit_hub::NativeBinding,
    ) -> Result<Principal, AuthError> {
        let hash: [u8; 32] = Sha256::digest(raw.as_bytes()).into();
        if self
            .roles()?
            .get(&hash)
            .is_some_and(|grant| grant.binding != binding)
        {
            return Err(AuthError::Denied);
        }
        self.verify_role(raw)
    }

    pub fn revoke(&self, bearer: &RoleBearer) -> Result<(), AuthError> {
        let hash: [u8; 32] = Sha256::digest(bearer.expose_for_transport().as_bytes()).into();
        self.roles()?.remove(&hash);
        Ok(())
    }

    /// Revoke every credential minted for `run`.
    pub fn close_run(&self, run: RunId) -> Result<(), AuthError> {
        self.roles()?.retain(|_, grant| grant.run != run);
        Ok(())
    }

    fn roles(&self) -> Result<std::sync::MutexGuard<'_, HashMap<[u8; 32], RoleGrant>>, AuthError> {
        self.shared.roles.lock().map_err(|_| AuthError::Unavailable)
    }

    /// Whether the installation owner uses the private local USER namespace
    /// (no active profile, or an active Local profile).
    fn local_user_active(&self) -> bool {
        let Ok(snapshot) = self.shared.store.load() else {
            return false;
        };
        match snapshot.document().active() {
            Ok((provider, _)) => matches!(provider.config().kind, ProviderKind::Local { .. }),
            Err(ProfileError::NoActive) => true,
            Err(_) => false,
        }
    }
    fn runtime_actor(&self) -> Actor {
        Actor::runtime(self.shared.installation.as_str())
    }
    fn local_user(&self) -> Option<PublicationScope> {
        let identity = UserIdentity::new("graphit:local-user".into(), "anonymous".into()).ok()?;
        self.user_scope(identity)
    }
    fn broker_user(&self, identity: &BrokerIdentity) -> Option<PublicationScope> {
        self.user_scope(UserIdentity::new(identity.issuer.clone(), identity.subject.clone()).ok()?)
    }
    fn user_scope(&self, identity: UserIdentity) -> Option<PublicationScope> {
        PublicationScope::user(
            &self.shared.paths,
            self.shared.installation.clone(),
            identity,
        )
        .ok()
    }
}

impl Principal {
    /// Reads of imported Knowledge/AST and installed Hub content in this installation.
    /// Web users and web MCP clients need the web `imported_reads` policy.
    pub fn authorize_imported(&self, module: Module) -> Result<(), AuthError> {
        match self.kind() {
            PrincipalKind::Web { .. } | PrincipalKind::Incoming { .. } => self
                .shared
                .policy
                .web
                .imported_reads
                .then_some(())
                .ok_or(AuthError::Denied),
            _ => crate::authorize(self, Permission::Read(module)),
        }
    }
}

fn digest_eq(a: &[u8], b: &[u8]) -> bool {
    let a: [u8; 32] = Sha256::digest(a).into();
    let b: [u8; 32] = Sha256::digest(b).into();
    bool::from(a.ct_eq(&b))
}

pub(crate) fn store_error(error: crate::store::AuthStoreError) -> AuthError {
    match error {
        crate::store::AuthStoreError::Profile(ProfileError::Cancelled | ProfileError::Deadline) => {
            AuthError::Request
        }
        crate::store::AuthStoreError::Profile(ProfileError::InvalidDocument) => AuthError::Invalid,
        _ => AuthError::Unavailable,
    }
}

#[cfg(test)]
pub(crate) mod tests;
