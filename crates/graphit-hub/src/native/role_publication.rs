//! Publication of tool-owned native roles through the existing Core writer.
//! Authentication is supplied by the real caller before and after each effect.
use super::{RenderedContent, Role, RoleCredentialReference, RoleSource};
use crate::policy::RequestContext;
use graphit_core::artifact_store::{
    ArtifactChange, ArtifactError, ArtifactKey, ArtifactMode, ArtifactStore, CopyPolicy,
    GeneratedNode, PayloadMode, PayloadPolicy, ValidatedPayloadPlan,
};
use graphit_fs::NodeKind;
use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub enum RolePublicationError {
    Input(io::Error),
    /// The role's path holds content Graphit did not write there (a foreign or edited file).
    Conflict(PathBuf),
    Physical(ArtifactError),
    /// The native file was published; a later guard or cleanup failed.
    AfterPublication {
        change: ArtifactChange,
        cause: io::Error,
    },
}
impl fmt::Display for RolePublicationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conflict(path) => write!(
                f,
                "{} was edited or not written by Graphit, so it was left as is; move or delete it \
                 and run the command again",
                path.display()
            ),
            Self::Input(cause) | Self::AfterPublication { cause, .. } => {
                write!(f, "managed role publication failed: {cause}")
            }
            Self::Physical(cause) => write!(f, "managed role publication failed: {cause}"),
        }
    }
}
impl std::error::Error for RolePublicationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(match self {
            Self::Conflict(_) => return None,
            Self::Input(e) | Self::AfterPublication { cause: e, .. } => e,
            Self::Physical(e) => e,
        })
    }
}
impl From<io::Error> for RolePublicationError {
    fn from(e: io::Error) -> Self {
        Self::Input(e)
    }
}
impl From<ArtifactError> for RolePublicationError {
    fn from(e: ArtifactError) -> Self {
        Self::Physical(e)
    }
}

/// Publish one of the three managed names. References are provenance data; the
/// callback must authorize Configure/PublishedFilesystem with the original caller.
/// Existing unowned files are never adopted and unrelated native files are untouched.
pub fn publish_role(
    store: &ArtifactStore,
    target_root: &Path,
    rendered: RenderedContent,
    reference: &RoleCredentialReference,
    request: &RequestContext<'_>,
    mut before: impl FnMut() -> io::Result<()>,
) -> Result<ArtifactChange, RolePublicationError> {
    request.remaining()?;
    before()?;
    let RoleSource::ToolOwned(brand) = reference.source() else {
        return Err(RolePublicationError::Input(
            io::ErrorKind::InvalidInput.into(),
        ));
    };
    if brand != store.scope().brand()
        || !matches!(reference.role(), Role::Scout | Role::Tracker | Role::Scribe)
        || !store
            .scope()
            .allowed_roots()
            .any(|root| root == target_root)
        || rendered.provenance.effective_name
            != format!("{}-{}", brand.key(), reference.role().as_str())
        || rendered.relative_entry
            != rendered
                .provenance
                .binding
                .agent_path(&rendered.provenance.effective_name)
    {
        return Err(RolePublicationError::Input(
            io::ErrorKind::InvalidInput.into(),
        ));
    }
    let relative = Path::new(&rendered.relative_entry);
    let parent = relative
        .parent()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let current = target_root.join(parent);
    request.remaining()?;
    before()?;
    fs::create_dir_all(&current)?;
    let key = ArtifactKey::new(
        rendered.provenance.binding.as_str(),
        "managed-role",
        &rendered.provenance.effective_name,
    )?;
    let mode = file_mode(&fs::metadata(&current)?.permissions())?;
    let copy = store.limits().copy_limits();
    let plan = ValidatedPayloadPlan::generated(
        [GeneratedNode::file(PathBuf::new(), rendered.bytes, mode)?],
        &PayloadPolicy::new(NodeKind::File, mode, copy),
        request.snapshot(),
    )?;
    let mut writer = store.writer_with_context(request.snapshot())?;
    before()?;
    let destination = target_root.join(relative);
    let change = match writer.publish_generated(
        &key,
        &plan,
        &destination,
        NodeKind::File,
        ArtifactMode::Copy(CopyPolicy::RejectEntryLinks),
    ) {
        Err(error)
            if error.kind() == io::ErrorKind::AlreadyExists
                && writer.matches_unowned_generated(&key, &plan, &destination)? =>
        {
            ArtifactChange::Unchanged
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            return Err(RolePublicationError::Conflict(relative.to_owned()));
        }
        result => result?,
    };
    let after = (|| -> io::Result<()> {
        before()?;
        Ok(())
    })();
    if let Err(cause) = after {
        return Err(RolePublicationError::AfterPublication { change, cause });
    }
    Ok(change)
}
fn file_mode(permissions: &fs::Permissions) -> io::Result<PayloadMode> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = permissions;
        PayloadMode::from_permissions(&fs::Permissions::from_mode(0o600))
    }
    #[cfg(not(unix))]
    {
        PayloadMode::from_permissions(permissions)
    }
}
