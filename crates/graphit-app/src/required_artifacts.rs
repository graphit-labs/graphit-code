//! Artifacts the active Broker requires every project to keep installed. The last successful
//! fetch is cached and stands in for the Broker while it is unreachable.
use graphit_auth::{Principal, RoleIssuer};
use graphit_core::{
    local_files::{atomic_replace, read_regular},
    project_identity::ProjectId,
    project_paths::InstallationPaths,
};
use graphit_hub::{ArtifactType, RemoteFileOrigin, SourceRef, policy::RequestContext};
use serde::{Deserialize, Serialize};
use std::{io, path::Path};

const MAX_BYTES: usize = 256 * 1024;
const CACHE: &str = "broker-required-artifacts.json";

/// One required artifact; `version` is `latest`, a release prefix, or concrete when `exact`.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Required {
    pub producer: ProjectId,
    pub artifact_type: ArtifactType,
    pub id: String,
    pub version: String,
    pub exact: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    v: u32,
    artifacts: Vec<Required>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Cached {
    origin: String,
    provider: String,
    artifacts: Vec<Required>,
}

/// The requirements of the active Broker provider `provider`.
pub(crate) struct Requirements {
    pub provider: String,
    /// `broker`, `cache` (Broker unreachable) or `not_supported` (a Broker without the route).
    pub source: &'static str,
    pub artifacts: Vec<Required>,
}

fn decode(bytes: &[u8]) -> io::Result<Vec<Required>> {
    let document: Document = serde_json::from_slice(bytes).map_err(|cause| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid Broker required artifacts: {cause}"),
        )
    })?;
    if document.v != 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "unsupported Broker required artifacts version {}",
                document.v
            ),
        ));
    }
    Ok(document.artifacts)
}

fn active(issuer: &RoleIssuer) -> io::Result<Option<(String, String)>> {
    let Some(origin) = issuer.instruction_broker_origin()? else {
        return Ok(None);
    };
    Ok(issuer.active_broker().map(|provider| (origin, provider)))
}

fn load_cache(global_root: &Path, origin: &str) -> io::Result<Option<Cached>> {
    let Some((bytes, _)) = read_regular(&global_root.join(CACHE), MAX_BYTES * 2)? else {
        return Ok(None);
    };
    // A cache that does not parse, or belongs to another Broker, is no cache.
    Ok(serde_json::from_slice::<Cached>(&bytes)
        .ok()
        .filter(|cache| cache.origin == origin))
}

/// Fetch the active Broker's requirements; `None` when the active provider is not a Broker.
/// A refused credential fails; any other failure falls back to the last fetched list.
pub(crate) async fn fetch(
    issuer: &RoleIssuer,
    caller: &Principal,
    installation: &InstallationPaths,
    allow_loopback_http: bool,
    original: &RequestContext<'_>,
) -> io::Result<Option<Requirements>> {
    let Some((origin, provider)) = active(issuer)? else {
        return Ok(None);
    };
    let response = issuer
        .fetch_broker_required_artifacts(caller, original, &origin, MAX_BYTES, allow_loopback_http)
        .await;
    let (source, artifacts) = match response {
        Ok(Some(bytes)) => ("broker", decode(&bytes)?),
        Ok(None) => ("not_supported", Vec::new()),
        Err(cause) if cause.kind() == io::ErrorKind::PermissionDenied => return Err(cause),
        Err(cause) => {
            original.check()?;
            let cached = load_cache(installation.root(), &origin)?.ok_or(cause)?;
            return Ok(Some(Requirements {
                provider: cached.provider,
                source: "cache",
                artifacts: cached.artifacts,
            }));
        }
    };
    original.check()?;
    let cache = Cached {
        origin,
        provider,
        artifacts,
    };
    let bytes = serde_json::to_vec(&cache).map_err(io::Error::other)?;
    let path = installation.global_path(&[CACHE])?;
    if !read_regular(&path, MAX_BYTES * 2)?.is_some_and(|(current, _)| *current == bytes) {
        atomic_replace(&path, &bytes, None, original.cancellation())?;
    }
    Ok(Some(Requirements {
        provider: cache.provider,
        source,
        artifacts: cache.artifacts,
    }))
}

/// The active Broker provider whose last fetched policy requires this installation, if any.
/// Only the copy installed from that Broker is required; another copy may be removed so
/// sync can install the Broker's.
pub(crate) fn required_by(
    issuer: &RoleIssuer,
    global_root: &Path,
    source: &SourceRef,
) -> io::Result<Option<String>> {
    let Some((origin, _)) = active(issuer)? else {
        return Ok(None);
    };
    Ok(load_cache(global_root, &origin)?.and_then(|cache| {
        let from_broker = source.remote_file_origin()
            == Some(&RemoteFileOrigin::Broker {
                provider: cache.provider.clone(),
            });
        (from_broker
            && cache.artifacts.iter().any(|required| {
                required.producer == source.producer()
                    && required.artifact_type == source.artifact_type()
                    && required.id == source.id().as_str()
            }))
        .then_some(cache.provider)
    }))
}

/// A removal the Broker's policy forbids.
#[derive(Debug)]
pub(crate) struct RequiredByBroker {
    pub provider: String,
}
impl std::fmt::Display for RequiredByBroker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the Broker policy of provider {:?} requires this artifact; sync keeps it installed",
            self.provider
        )
    }
}
impl std::error::Error for RequiredByBroker {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_are_versioned_and_strict() {
        let body = br#"{"v":1,"artifacts":[{"producer":"01ARZ3NDEKTSV4RRFFQ69G5FAV","artifact_type":"hook","id":"org/lint.pre-commit.sh","version":"2","exact":false}]}"#;
        let artifacts = decode(body).unwrap();
        assert_eq!(artifacts.len(), 1);
        assert_eq!(artifacts[0].artifact_type, ArtifactType::Hook);
        assert_eq!(artifacts[0].version, "2");
        assert!(!artifacts[0].exact);
        for bad in [
            r#"{"v":2,"artifacts":[]}"#,
            r#"{"artifacts":[]}"#,
            r#"{"v":1,"artifacts":[],"extra":1}"#,
            r#"{"v":1,"artifacts":[{"producer":"not-a-ulid","artifact_type":"hook","id":"a","version":"1","exact":true}]}"#,
            r#"{"v":1,"artifacts":[{"producer":"01ARZ3NDEKTSV4RRFFQ69G5FAV","artifact_type":"script","id":"a","version":"1","exact":true}]}"#,
            r#"{"v":1,"artifacts":[{"producer":"01ARZ3NDEKTSV4RRFFQ69G5FAV","artifact_type":"hook","id":"a","version":"1"}]}"#,
        ] {
            assert_eq!(
                decode(bad.as_bytes()).unwrap_err().kind(),
                io::ErrorKind::InvalidData,
                "{bad}"
            );
        }
    }

    #[test]
    fn the_cache_belongs_to_one_broker_origin() {
        let root = tempfile::tempdir().unwrap();
        assert!(load_cache(root.path(), "https://a").unwrap().is_none());
        let cached = Cached {
            origin: "https://a".into(),
            provider: "company".into(),
            artifacts: decode(br#"{"v":1,"artifacts":[]}"#).unwrap(),
        };
        std::fs::write(
            root.path().join(CACHE),
            serde_json::to_vec(&cached).unwrap(),
        )
        .unwrap();
        assert_eq!(
            load_cache(root.path(), "https://a")
                .unwrap()
                .unwrap()
                .provider,
            "company"
        );
        assert!(load_cache(root.path(), "https://b").unwrap().is_none());
        std::fs::write(root.path().join(CACHE), b"not json").unwrap();
        assert!(load_cache(root.path(), "https://a").unwrap().is_none());
    }
}
