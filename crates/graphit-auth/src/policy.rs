//! Permissions, role definitions and the installation's authority policy.
use graphit_core::{brand::Brand, module_settings::Module};
use graphit_hub::{
    ArtifactType, NativeBinding, SourceRef,
    native::{Role, RoleCredentialReference, RoleSource},
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{fmt, time::Duration};

/// The error kinds callers branch on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthError {
    /// Authentication failed or the principal lacks the permission.
    Denied,
    /// The credential expired: log in or refresh.
    Expired,
    /// Malformed input or configuration.
    Invalid,
    /// The request was cancelled or its deadline passed.
    Request,
    /// Auth state could not be read or written.
    Unavailable,
}
impl fmt::Display for AuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Denied => "authentication or permission denied",
            Self::Expired => "credential expired",
            Self::Invalid => "invalid authentication input",
            Self::Request => "request cancelled or expired",
            Self::Unavailable => "authentication state unavailable",
        })
    }
}
impl std::error::Error for AuthError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExternalEffect {
    NativeLaunch,
    HookExecution,
    RemoteRequest,
    PublishedFilesystem,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    Read(Module),
    WriteMemory,
    /// Add a note or progress to any Task. Claims and ownership are gone, so this is a note
    /// permission, not ownership; session progress (checkpoints) needs `CoordinateTask`.
    WriteOwnTask,
    WriteFencedMemory,
    InspectGit,
    CoordinateTask,
    Delegate,
    WriteTask,
    MutateModule(Module),
    ReadUser,
    MutateUser,
    Configure,
    ManageAuthProfiles,
    ManageAccessGrants,
    ManageCache,
    External(ExternalEffect),
}
impl Permission {
    /// Stable wire code; `MutateModule(Task | Memory)` has none.
    pub fn code(self) -> Result<u16, AuthError> {
        Ok(match self {
            Self::Read(m) => m as u16,
            Self::MutateModule(Module::Task | Module::Memory) => return Err(AuthError::Invalid),
            Self::MutateModule(m) => 32 + m as u16,
            Self::WriteMemory => 64,
            Self::WriteOwnTask => 65,
            Self::WriteFencedMemory => 66,
            Self::InspectGit => 67,
            Self::CoordinateTask => 68,
            Self::Delegate => 69,
            Self::WriteTask => 70,
            Self::ReadUser => 71,
            Self::MutateUser => 72,
            Self::Configure => 73,
            Self::ManageAuthProfiles => 74,
            Self::ManageAccessGrants => 75,
            Self::ManageCache => 76,
            Self::External(e) => {
                80 + match e {
                    ExternalEffect::NativeLaunch => 0,
                    ExternalEffect::HookExecution => 1,
                    ExternalEffect::RemoteRequest => 2,
                    ExternalEffect::PublishedFilesystem => 3,
                }
            }
        })
    }
    /// Whether a role may ever hold this permission.
    pub fn allowed(self, role: Role) -> bool {
        match role {
            Role::Scout => matches!(
                self,
                Self::Read(
                    Module::Memory
                        | Module::Task
                        | Module::Ast
                        | Module::Knowledge
                        | Module::Hub
                        | Module::Answer
                )
            ),
            Role::Tracker => matches!(
                self,
                Self::Read(Module::Task | Module::Ast | Module::Knowledge | Module::Answer)
                    | Self::InspectGit
            ),
            Role::Scribe => matches!(
                self,
                Self::Read(Module::Task | Module::Memory | Module::Answer)
                    | Self::WriteMemory
                    | Self::WriteOwnTask
                    | Self::MutateModule(Module::Answer)
            ),
            Role::Dream => matches!(self, Self::Read(Module::Memory) | Self::WriteFencedMemory),
            Role::Coordinator => self.code().is_ok(),
        }
    }
}

/// Sorted, de-duplicated permissions; rejects permissions without a code.
pub(crate) fn canonical(values: &[Permission]) -> Result<Vec<Permission>, AuthError> {
    let mut result = values
        .iter()
        .map(|p| p.code().map(|code| (code, *p)))
        .collect::<Result<Vec<_>, _>>()?;
    result.sort_unstable_by_key(|(code, _)| *code);
    result.dedup_by_key(|(code, _)| *code);
    Ok(result.into_iter().map(|(_, p)| p).collect())
}

/// A role and the permissions a credential minted for it may carry.
#[derive(Clone)]
pub struct RoleDefinition {
    reference: RoleCredentialReference,
    binding: NativeBinding,
    permissions: Vec<Permission>,
}
impl RoleDefinition {
    /// A Hub agent artifact's role.
    pub fn new(
        role: Role,
        source: &SourceRef,
        binding: NativeBinding,
        permissions: &[Permission],
        source_policy_sha256: [u8; 32],
    ) -> Result<Self, AuthError> {
        if source.artifact_type() != ArtifactType::Agent {
            return Err(AuthError::Invalid);
        }
        Self::from_source(
            role,
            RoleSource::HubArtifact(source.id().clone()),
            source,
            binding,
            permissions,
            source_policy_sha256,
        )
    }
    /// A role maintained by the tool itself (Scout, Tracker or Scribe).
    pub fn tool_owned(
        role: Role,
        brand: &Brand,
        binding: NativeBinding,
        permissions: &[Permission],
        source_policy_sha256: [u8; 32],
    ) -> Result<Self, AuthError> {
        if !matches!(role, Role::Scout | Role::Tracker | Role::Scribe) {
            return Err(AuthError::Denied);
        }
        let source = RoleSource::ToolOwned(brand.clone());
        Self::from_source(
            role,
            source.clone(),
            &source,
            binding,
            permissions,
            source_policy_sha256,
        )
    }
    fn from_source(
        role: Role,
        identity: RoleSource,
        source: &impl Serialize,
        binding: NativeBinding,
        permissions: &[Permission],
        source_policy_sha256: [u8; 32],
    ) -> Result<Self, AuthError> {
        let permissions = canonical(permissions)?;
        if permissions.iter().any(|p| !p.allowed(role)) {
            return Err(AuthError::Denied);
        }
        let mut hash = Sha256::new();
        hash.update(b"graphit-role-policy-v1\0");
        hash.update(serde_json::to_vec(source).map_err(|_| AuthError::Invalid)?);
        hash.update(role.as_str().as_bytes());
        hash.update(binding.as_str().as_bytes());
        for permission in &permissions {
            hash.update(permission.code()?.to_le_bytes());
        }
        hash.update(source_policy_sha256);
        Ok(Self {
            reference: RoleCredentialReference::new(role, identity, hash.finalize().into()),
            binding,
            permissions,
        })
    }
    pub fn reference(&self) -> &RoleCredentialReference {
        &self.reference
    }
    pub fn binding(&self) -> NativeBinding {
        self.binding
    }
    pub fn permissions(&self) -> &[Permission] {
        &self.permissions
    }
}

/// Server-chosen permissions per kind of caller. Selected once at startup.
#[derive(Clone, Debug, Default)]
pub struct AuthPolicy {
    /// The installation owner holding the runtime key (CLI, `graphit mcp`).
    pub runtime: Vec<Permission>,
    /// A caller holding the active Local profile's MCP key.
    pub local: Vec<Permission>,
    /// Added to the runtime owner once the active Broker profile is verified.
    pub native: Vec<Permission>,
    /// Signed-in browser and Incoming MCP users of the installation's Broker, whichever Broker
    /// is configured at the time.
    pub web: WebPolicy,
    /// Broker access tokens are refreshed when they expire within this margin.
    pub native_refresh_margin: Duration,
}
/// USER permissions and installation-wide reads granted to the installation's Broker users.
#[derive(Clone, Debug, Default)]
pub struct WebPolicy {
    /// USER Memory/Knowledge permissions (`ReadUser`, `Read(Memory)`, `WriteMemory`, ...).
    pub user: Vec<Permission>,
    /// Imported Knowledge, imported AST and installed Hub reads.
    pub imported_reads: bool,
}
