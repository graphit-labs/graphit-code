//! Hook files written in the project (`<brand>/hooks/<name>.<event>.sh|md`) rather than
//! installed from the Hub. They are publishable resources like the ones under
//! `<brand>/artifacts`: listed with the authored resources and published from the one file.
use graphit_core::{
    artifact_store::{CapturedSourceReader, CopyPolicy, PublicationScope, SourceReadLimits},
    project_identity::ProjectIdentityStore,
    project_paths::ProjectPaths,
};
use graphit_hub::{
    ArtifactId, ArtifactType,
    hook::{self, Runner},
    policy::{HubResourcePolicy, RequestContext},
    registry::{HubRegistry, InstalledBackend, consumer_for_artifact},
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, io, path::PathBuf};

/// Hook files listed at most.
const MAX_HOOKS: usize = 256;

fn directory(paths: &ProjectPaths) -> PathBuf {
    paths
        .root()
        .join(paths.brand().directory())
        .join(hook::DIRECTORY)
}

/// The hook files the Hub installed in this checkout.
fn installed(paths: &ProjectPaths, policy: &HubResourcePolicy) -> io::Result<BTreeSet<String>> {
    let Some(identity) = ProjectIdentityStore::at(paths).load()? else {
        return Ok(BTreeSet::new());
    };
    let slot = PublicationScope::project(paths, identity.id())?.publication_slot();
    let document = HubRegistry::project(paths, &identity, policy.hub())?.load()?;
    Ok(document
        .entries_for_consumer(&consumer_for_artifact(slot, ArtifactType::Hook))
        .filter(|(kind, _, _)| *kind == ArtifactType::Hook)
        .flat_map(|(_, _, artifact)| &artifact.installations)
        .filter_map(|installed| match &installed.backend {
            InstalledBackend::Physical { name, .. } => Some(name.clone()),
            _ => None,
        })
        .collect())
}

/// Hook files in the project's hooks folder that the Hub did not install: what the project
/// can publish as `hook` artifacts. Links and other entries are left out.
pub(crate) fn unpublished(
    paths: &ProjectPaths,
    policy: &HubResourcePolicy,
    original: &RequestContext<'_>,
) -> io::Result<Vec<Value>> {
    let directory = directory(paths);
    let entries = match std::fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) if error.kind() == io::ErrorKind::NotADirectory => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let installed = installed(paths, policy)?;
    let mut files = Vec::new();
    for entry in entries {
        original.check()?;
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(hook) = hook::parse(&name) else {
            continue;
        };
        if !entry.file_type()?.is_file() || installed.contains(&name) {
            continue;
        }
        files.push((name, hook));
        if files.len() > MAX_HOOKS {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                format!(
                    "more than {MAX_HOOKS} hook files in {}",
                    directory.display()
                ),
            ));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files
        .into_iter()
        .map(|(name, hook)| {
            json!({"file":name,"event":hook.event.as_str(),
                "runner":match hook.runner { Runner::Shell => "shell", Runner::Agent => "agent" }})
        })
        .collect())
}

/// What a `hook` publication reads when the project has no `<brand>/artifacts` resource for
/// it: the hook file named by the id's last segment, copied alone into a private folder.
/// `None` for other kinds, or when the resource exists.
pub(crate) fn publication_reader(
    paths: &ProjectPaths,
    kind: ArtifactType,
    id: &ArtifactId,
    resource: &std::path::Path,
    policy: &HubResourcePolicy,
    original: &RequestContext<'_>,
) -> io::Result<Option<(tempfile::TempDir, CapturedSourceReader)>> {
    if kind != ArtifactType::Hook || resource.try_exists()? {
        return Ok(None);
    }
    let name = id.basename();
    hook::parse(name)?;
    let path = directory(paths).join(name);
    let metadata = std::fs::symlink_metadata(&path).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!(
                    "no resource for this hook and no {} in the project's hooks folder",
                    name
                ),
            )
        } else {
            error
        }
    })?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} is not a regular file", path.display()),
        ));
    }
    if metadata.len() > policy.copy().total_file_bytes_limit() {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    let owner = tempfile::Builder::new()
        .prefix("hub-project-hook-")
        .tempdir()?;
    std::fs::write(owner.path().join(name), std::fs::read(&path)?)?;
    original.check()?;
    let reader = CapturedSourceReader::capture(
        owner.path(),
        graphit_fs::NodeKind::Directory,
        &policy.snapshot_policy(CopyPolicy::RejectEntryLinks, [])?,
        SourceReadLimits::new(64 * 1024, 64 * 1024, policy.copy().total_file_bytes_limit())?,
        std::sync::Arc::clone(original.snapshot()),
    )?;
    Ok(Some((owner, reader)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use graphit_core::{
        brand::Brand, config::ConfigSnapshot, file_lock::Cancellation,
        project_identity::ProjectMetadata, project_paths::InstallationPaths,
    };
    use std::time::{Duration, Instant};

    #[test]
    fn hand_written_hooks_are_publishable_and_published_from_their_one_file() {
        let temp = tempfile::tempdir().unwrap();
        let brand = Brand::default();
        let installation = InstallationPaths::resolve(
            brand.clone(),
            temp.path(),
            None,
            Some(&temp.path().join("g")),
        )
        .unwrap();
        let root = temp.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let paths = ProjectPaths::at(&root, &installation).unwrap();
        ProjectIdentityStore::at(&paths)
            .writer(Duration::from_secs(5), &Cancellation::default())
            .unwrap()
            .ensure(&ProjectMetadata::new("hooks").unwrap())
            .unwrap();
        let policy = HubResourcePolicy::resolve(
            &ConfigSnapshot::new(
                &brand,
                [HubResourcePolicy::distribution_defaults(&brand).unwrap()],
            )
            .unwrap(),
        )
        .unwrap();
        let cancellation = Cancellation::default();
        let original = policy
            .request_context(Instant::now(), &cancellation)
            .unwrap();
        assert!(unpublished(&paths, &policy, &original).unwrap().is_empty());

        let hooks = directory(&paths);
        std::fs::create_dir_all(&hooks).unwrap();
        std::fs::write(hooks.join("lint.pre-commit.sh"), "#!/bin/sh\n").unwrap();
        std::fs::write(hooks.join("review.pre-push.md"), "Check it.\n").unwrap();
        std::fs::write(hooks.join("notes.txt"), "not a hook").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            hooks.join("lint.pre-commit.sh"),
            hooks.join("link.pre-commit.sh"),
        )
        .unwrap();
        assert_eq!(
            serde_json::Value::from(unpublished(&paths, &policy, &original).unwrap()),
            json!([
                {"file":"lint.pre-commit.sh","event":"pre-commit","runner":"shell"},
                {"file":"review.pre-push.md","event":"pre-push","runner":"agent"},
            ])
        );

        let id = ArtifactId::new("team/review.pre-push.md", policy.projection()).unwrap();
        let absent = temp.path().join("no-resource");
        let (_owner, reader) =
            publication_reader(&paths, ArtifactType::Hook, &id, &absent, &policy, &original)
                .unwrap()
                .unwrap();
        let files: Vec<_> = reader
            .nodes()
            .filter(|node| !node.relative().as_os_str().is_empty())
            .map(|node| node.relative().to_owned())
            .collect();
        assert_eq!(files, [std::path::PathBuf::from("review.pre-push.md")]);
        // A resource, another kind, a missing file or a link is not read from the folder.
        assert!(
            publication_reader(
                &paths,
                ArtifactType::Hook,
                &id,
                temp.path(),
                &policy,
                &original
            )
            .unwrap()
            .is_none()
        );
        assert!(
            publication_reader(
                &paths,
                ArtifactType::Skill,
                &id,
                &absent,
                &policy,
                &original
            )
            .unwrap()
            .is_none()
        );
        let missing = ArtifactId::new("other.pre-push.md", policy.projection()).unwrap();
        assert!(
            publication_reader(
                &paths,
                ArtifactType::Hook,
                &missing,
                &absent,
                &policy,
                &original
            )
            .is_err()
        );
        #[cfg(unix)]
        {
            let link = ArtifactId::new("link.pre-commit.sh", policy.projection()).unwrap();
            assert!(
                publication_reader(
                    &paths,
                    ArtifactType::Hook,
                    &link,
                    &absent,
                    &policy,
                    &original
                )
                .is_err()
            );
        }
    }
}
