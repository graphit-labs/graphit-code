//! Agent files earlier versions published globally (managed roles and module skills
//! under agent home directories). Agent integration now lives only in the project; this
//! removes what Graphit's own catalog proves it wrote and leaves any edited file in place.
use graphit_core::{
    artifact_store::{ArtifactLimits, ArtifactStore, PublicationScope},
    file_io::SnapshotContext,
    installation_identity::InstallationId,
    project_paths::InstallationPaths,
};
use std::{io, path::PathBuf, sync::Arc};

/// Files removed, and files kept because they changed since Graphit wrote them.
#[derive(Default, serde::Serialize)]
pub struct Cleanup {
    pub removed: Vec<PathBuf>,
    pub kept: Vec<PathBuf>,
}

pub fn remove(
    installation: &InstallationPaths,
    installation_id: &InstallationId,
    limits: ArtifactLimits,
    context: &Arc<SnapshotContext>,
) -> io::Result<Cleanup> {
    let store = |roots: Vec<PathBuf>| -> io::Result<ArtifactStore> {
        Ok(ArtifactStore::new(
            PublicationScope::installation_instructions(
                installation,
                installation_id.clone(),
                roots,
            )?,
            limits,
        ))
    };
    // Reading the catalog checks no destination; its entries name the roots to admit.
    let Some(owned) = store(vec![installation.root().to_owned()])?
        .load()
        .map_err(io::Error::other)?
    else {
        return Ok(Cleanup::default());
    };
    let roots: Vec<_> = owned
        .entries()
        .iter()
        .filter_map(|entry| entry.destination().parent().map(PathBuf::from))
        .collect();
    let mut cleanup = Cleanup::default();
    if roots.is_empty() {
        return Ok(cleanup);
    }
    let mut writer = store(roots)?
        .writer_with_context(context)
        .map_err(io::Error::other)?;
    for entry in owned.entries() {
        context.check()?;
        let destination = entry.destination().to_owned();
        match writer.remove(entry.key()) {
            Ok(_) => cleanup.removed.push(destination),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            // Changed since Graphit wrote it: the file is the user's now.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                writer.forget(entry.key()).map_err(io::Error::other)?;
                cleanup.kept.push(destination);
            }
            Err(error) => return Err(io::Error::new(error.kind(), error)),
        }
    }
    Ok(cleanup)
}

#[cfg(test)]
mod tests {
    use super::*;
    use graphit_core::{
        artifact_store::{
            ArtifactKey, ArtifactMode, CopyLimits, CopyPolicy, GeneratedNode, PayloadMode,
            PayloadPolicy, ValidatedPayloadPlan,
        },
        brand::Brand,
        file_lock::Cancellation,
    };
    use std::{
        fs,
        time::{Duration, Instant},
    };

    #[test]
    fn removes_only_unchanged_files_graphit_wrote() {
        let temp = tempfile::tempdir().unwrap();
        let installation = InstallationPaths::resolve(
            Brand::default(),
            temp.path(),
            None,
            Some(&temp.path().join("installation")),
        )
        .unwrap();
        let id = InstallationId::new("unit").unwrap();
        let limits =
            ArtifactLimits::new(1024 * 1024, 1024, CopyLimits::new(1024 * 1024, 16).unwrap())
                .unwrap();
        let context = Arc::new(SnapshotContext::new(
            Instant::now() + Duration::from_secs(30),
            Cancellation::default(),
        ));
        assert!(
            remove(&installation, &id, limits, &context)
                .unwrap()
                .removed
                .is_empty()
        );

        let agents = temp.path().join("home/.claude/agents");
        fs::create_dir_all(&agents).unwrap();
        let store = ArtifactStore::new(
            PublicationScope::installation_instructions(
                &installation,
                id.clone(),
                [agents.clone()],
            )
            .unwrap(),
            limits,
        );
        let mut writer = store.writer_with_context(&context).unwrap();
        for name in ["scout", "tracker"] {
            let mode = PayloadMode::private_file();
            let plan = ValidatedPayloadPlan::generated(
                [GeneratedNode::file(PathBuf::new(), name.as_bytes().to_vec(), mode).unwrap()],
                &PayloadPolicy::new(graphit_fs::NodeKind::File, mode, limits.copy_limits()),
                &context,
            )
            .unwrap();
            writer
                .publish_generated(
                    &ArtifactKey::new("global-native-0", "managed-role", &format!("{name}.md"))
                        .unwrap(),
                    &plan,
                    &agents.join(format!("{name}.md")),
                    graphit_fs::NodeKind::File,
                    ArtifactMode::Copy(CopyPolicy::RejectEntryLinks),
                )
                .unwrap();
        }
        fs::write(agents.join("tracker.md"), "edited by the user").unwrap();
        fs::write(agents.join("foreign.md"), "not Graphit's").unwrap();

        let cleanup = remove(&installation, &id, limits, &context).unwrap();
        assert_eq!(cleanup.removed, [agents.join("scout.md")]);
        assert_eq!(cleanup.kept, [agents.join("tracker.md")]);
        assert!(!agents.join("scout.md").exists());
        assert_eq!(
            fs::read_to_string(agents.join("tracker.md")).unwrap(),
            "edited by the user"
        );
        assert!(agents.join("foreign.md").is_file());
        // Nothing is left to claim: a second pass is a no-op.
        let again = remove(&installation, &id, limits, &context).unwrap();
        assert!(again.removed.is_empty() && again.kept.is_empty());
    }
}
