//! Snapshot payload edits beside the catalogue: purging the payloads of unpublished versions
//! (`graphit hub purge`) and copying a snapshot to an alias artifact (`graphit hub alias`).
//!
//! A purge deletes every object under a version's prefix (all its releases) for versions the
//! artifact's catalogue does not list; listed versions are kept untouched. An alias copies
//! the release's objects inside the storage, rewrites its root for the alias's ID (so the
//! alias installs as an ordinary artifact), adds the version to the alias's catalogue and
//! points its `latest` there.
use crate::hub_unpublish::{Input, Receipt};
use crate::native_publication::{self, CatalogIdentity, guarded, key};
use futures_util::TryStreamExt;
use graphit_hub::{
    ArtifactId, ConcreteVersion,
    native_root::{NativeRoot, NativeRootInput},
    policy::RequestContext,
    remote_metadata::{
        AuthorInput, DependencyInput, ManifestInput, RemoteArtifactManifest, VersionInput,
    },
    remote_storage::{release_prefix, version_prefix},
};
use object_store::{ObjectStore, ObjectStoreExt, PutMode, path::Path as ObjectPath};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, io};

/// Versions whose payloads were deleted, and versions kept because the catalogue lists them.
#[derive(Debug, Default, Serialize)]
pub(crate) struct PurgeReceipt {
    pub(crate) purged_versions: Vec<String>,
    pub(crate) kept_versions: Vec<String>,
    pub(crate) deleted_objects: u64,
}
/// The alias's version after the copy: `copied`, `latest` (already there, pointer moved) or
/// `unchanged`.
#[derive(Debug, Serialize)]
pub(crate) struct AliasReceipt {
    pub(crate) id: String,
    pub(crate) version: String,
    pub(crate) root_sha256: String,
    pub(crate) status: &'static str,
    pub(crate) copied_objects: u64,
}

fn invalid_data(error: impl std::fmt::Debug) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}"))
}

/// Every object below `prefix` (no trailing separator).
async fn objects(
    store: &dyn ObjectStore,
    prefix: &str,
    original: &RequestContext<'_>,
    check: &impl Fn() -> io::Result<()>,
) -> io::Result<Vec<ObjectPath>> {
    let path = ObjectPath::parse(prefix).map_err(|_| io::ErrorKind::InvalidInput)?;
    let listed: Vec<_> = guarded(original, check, store.list(Some(&path)).try_collect()).await?;
    Ok(listed.into_iter().map(|meta| meta.location).collect())
}

/// Deletes the payloads of `versions` the catalogue does not list.
pub(crate) async fn purge(
    input: &Input<'_>,
    id: &ArtifactId,
    versions: &[String],
    original: &RequestContext<'_>,
    check: &impl Fn() -> io::Result<()>,
) -> io::Result<PurgeReceipt> {
    let arguments = input.arguments;
    let limits =
        native_publication::metadata_limits(input.policy.content(), input.policy.projection());
    let catalog = native_publication::read_catalog(
        input.storage.store.as_ref(),
        CatalogIdentity {
            storage_prefix: &input.storage.prefix,
            producer: arguments.producer,
            artifact_type: arguments.artifact_type,
            id,
            limits,
        },
        original,
        check,
    )
    .await?;
    let listed: BTreeSet<&str> = catalog
        .current
        .as_ref()
        .map(|current| {
            current
                .versions()
                .iter()
                .map(|v| v.version().as_str())
                .collect()
        })
        .unwrap_or_default();
    let mut receipt = PurgeReceipt::default();
    for version in versions {
        check()?;
        if listed.contains(version.as_str()) {
            receipt.kept_versions.push(version.clone());
            continue;
        }
        let concrete = ConcreteVersion::new(version, input.policy.projection())
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        let prefix = version_prefix(arguments.producer, arguments.artifact_type, id, &concrete)?;
        let prefix = format!("{}/{}", input.storage.prefix, prefix.trim_end_matches('/'));
        for location in objects(input.storage.store.as_ref(), &prefix, original, check).await? {
            guarded(original, check, input.storage.store.delete(&location)).await?;
            receipt.deleted_objects += 1;
        }
        receipt.purged_versions.push(version.clone());
    }
    Ok(receipt)
}

/// Copies `version` of `id` to `alias` and moves the alias's `latest` to it.
pub(crate) async fn alias(
    input: &Input<'_>,
    id: &ArtifactId,
    version: &str,
    alias: &str,
    original: &RequestContext<'_>,
    check: &impl Fn() -> io::Result<()>,
) -> io::Result<AliasReceipt> {
    let arguments = input.arguments;
    let store = input.storage.store.as_ref();
    let projection = input.policy.projection();
    let limits = native_publication::metadata_limits(input.policy.content(), projection);
    let alias_id = ArtifactId::new(alias, projection)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    if alias_id == *id {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let concrete = ConcreteVersion::new(version, projection)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let identity = |id| CatalogIdentity {
        storage_prefix: &input.storage.prefix,
        producer: arguments.producer,
        artifact_type: arguments.artifact_type,
        id,
        limits,
    };
    let source = native_publication::read_catalog(store, identity(id), original, check)
        .await?
        .current
        .ok_or(io::ErrorKind::NotFound)?;
    let released = source
        .versions()
        .iter()
        .find(|v| v.version().as_str() == version)
        .ok_or(io::ErrorKind::NotFound)?;
    let source_prefix = release_prefix(
        arguments.producer,
        arguments.artifact_type,
        id,
        &concrete,
        released.hash(),
    )?;
    let source_prefix = format!(
        "{}/{}",
        input.storage.prefix,
        source_prefix.trim_end_matches('/')
    );
    // The alias's root names the alias, over the same components.
    let root_key = key(&source_prefix, "native.json")?;
    let got = guarded(original, check, store.get(&root_key)).await?;
    let root_bytes = guarded(original, check, got.bytes()).await?;
    let root = NativeRoot::decode(&root_bytes, limits, original).map_err(invalid_data)?;
    let encoded = NativeRoot::encode(
        &NativeRootInput {
            producer: arguments.producer,
            artifact_type: arguments.artifact_type,
            id: alias_id.as_str(),
            version,
            components: root.components(),
        },
        limits,
        original,
    )
    .map_err(invalid_data)?;
    let digest: [u8; 32] = Sha256::digest(&encoded).into();
    let mut receipt = AliasReceipt {
        id: alias_id.as_str().to_owned(),
        version: version.to_owned(),
        root_sha256: hex::encode(digest),
        status: "unchanged",
        copied_objects: 0,
    };
    let catalog =
        native_publication::read_catalog(store, identity(&alias_id), original, check).await?;
    let present = catalog.current.as_ref().and_then(|current| {
        current
            .versions()
            .iter()
            .find(|v| v.version().as_str() == version)
            .map(|v| *v.hash() == digest)
    });
    match present {
        // Another snapshot holds this version under the alias: never overwrite it.
        Some(false) => return Err(io::ErrorKind::AlreadyExists.into()),
        Some(true)
            if catalog
                .current
                .as_ref()
                .and_then(|c| c.latest())
                .is_some_and(|latest| latest.as_str() == version) =>
        {
            return Ok(receipt);
        }
        Some(true) => receipt.status = "latest",
        None => {
            let target = release_prefix(
                arguments.producer,
                arguments.artifact_type,
                &alias_id,
                &concrete,
                &digest,
            )?;
            let target = format!("{}/{}", input.storage.prefix, target.trim_end_matches('/'));
            for location in objects(store, &source_prefix, original, check).await? {
                let relative = location
                    .as_ref()
                    .strip_prefix(&format!("{source_prefix}/"))
                    .ok_or(io::ErrorKind::InvalidData)?
                    .to_owned();
                if relative == "native.json" {
                    continue;
                }
                let destination = key(&target, &relative)?;
                guarded(original, check, store.copy(&location, &destination)).await?;
                receipt.copied_objects += 1;
            }
            let descriptor = key(&target, "native.json")?;
            match guarded(
                original,
                check,
                store.put_opts(&descriptor, encoded.clone().into(), PutMode::Create.into()),
            )
            .await
            {
                Ok(_) => {}
                // An earlier copy wrote the same root; any other root is a conflict.
                Err(_) => {
                    let got = guarded(original, check, store.get(&descriptor)).await?;
                    let existing = guarded(original, check, got.bytes()).await?;
                    if existing.as_ref() != encoded.as_slice() {
                        return Err(io::ErrorKind::AlreadyExists.into());
                    }
                }
            }
            receipt.status = "copied";
        }
    }
    // The alias's catalogue: the source's description and tags, its versions plus this one.
    let hash = hex::encode(digest);
    let mut versions: Vec<(String, String)> = catalog
        .current
        .as_ref()
        .map(|current| {
            current
                .versions()
                .iter()
                .map(|v| (v.version().as_str().to_owned(), hex::encode(v.hash())))
                .collect()
        })
        .unwrap_or_default();
    if !versions.iter().any(|(v, _)| v == version) {
        versions.push((version.to_owned(), hash));
    }
    let versions: Vec<_> = versions
        .iter()
        .map(|(version, hash)| VersionInput { version, hash })
        .collect();
    let tags: Vec<_> = source.tags().iter().map(String::as_str).collect();
    let dependencies: Vec<_> = source
        .dependencies()
        .iter()
        .map(|d| DependencyInput {
            artifact_type: d.artifact_type(),
            id: d.id().as_str(),
            selector: d.selector(),
        })
        .collect();
    let encoded_catalog = RemoteArtifactManifest::encode(
        &ManifestInput {
            producer: arguments.producer,
            artifact_type: arguments.artifact_type,
            id: alias_id.as_str(),
            name: source.name(),
            description: source.description(),
            tags: &tags,
            author: source.author().map(|username| AuthorInput { username }),
            latest: Some(version),
            versions: &versions,
            dependencies: &dependencies,
        },
        limits,
        original,
    )
    .map_err(invalid_data)?;
    let mut effect = "not_attempted";
    native_publication::write_catalog(
        store,
        catalog,
        encoded_catalog,
        &mut effect,
        original,
        check,
    )
    .await?;
    Ok(receipt)
}

/// The receipt of a purge or an alias carries no retraction of its own.
pub(crate) fn receipt(input: &Input<'_>, id: &ArtifactId) -> Receipt {
    Receipt {
        producer: input.arguments.producer,
        artifact_type: input.arguments.artifact_type,
        id: id.as_str().to_owned(),
        targeted_versions: Vec::new(),
        desired_latest: None,
        catalog: "not_attempted",
        purge: None,
        alias: None,
    }
}
