//! Power artifacts: a version is a list of other Hub artifacts and versions, installed
//! together for any agent. The payload holds one `POWER.json` manifest.
use crate::{ArtifactId, ArtifactType, ConcreteVersion, ProjectionLimits};
use graphit_core::project_identity::ProjectId;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, io, path::Path};

/// The manifest file of a power payload.
pub const MANIFEST: &str = "POWER.json";
/// Members one power may list.
pub const MAX_MEMBERS: usize = 256;
const MAX_BYTES: usize = 256 * 1024;

/// One member as written: `producer` defaults to the power's own producer; `version` is
/// `latest`, a release line `MAJOR` or `MAJOR.MINOR`, or an exact version when `exact`.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RawMember {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    producer: Option<ProjectId>,
    artifact_type: ArtifactType,
    id: String,
    version: String,
    exact: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawManifest {
    v: u32,
    artifacts: Vec<RawMember>,
}

/// A validated member, with its producer resolved.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Member {
    pub producer: ProjectId,
    pub artifact_type: ArtifactType,
    pub id: String,
    pub version: String,
    pub exact: bool,
}

/// The kinds a power may list: what a project installs from Hub files for an agent or the
/// checkout. Powers do not nest; code indexes, docs and languages are machine-wide installs
/// (`graphit hub install-native`), and MCP servers have no file installation.
pub const fn member_kind(kind: ArtifactType) -> Result<(), &'static str> {
    match kind {
        ArtifactType::Skill
        | ArtifactType::Command
        | ArtifactType::Workflow
        | ArtifactType::Agent
        | ArtifactType::Rule
        | ArtifactType::Hook => Ok(()),
        ArtifactType::Power => Err("a power cannot list another power"),
        ArtifactType::Ast | ArtifactType::Knowledge | ArtifactType::Language => Err(
            "code indexes, docs and languages are installed per machine with `hub install-native`, not by a power",
        ),
        ArtifactType::Mcp => Err("MCP server artifacts cannot be installed from a power"),
    }
}

fn invalid(message: String) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("invalid {MANIFEST}: {message}"),
    )
}

/// Parse and validate a manifest strictly; `producer` is the power's own producer.
pub fn parse(
    bytes: &[u8],
    producer: ProjectId,
    limits: ProjectionLimits,
) -> io::Result<Vec<Member>> {
    let manifest: RawManifest =
        serde_json::from_slice(bytes).map_err(|cause| invalid(cause.to_string()))?;
    if manifest.v != 1 {
        return Err(invalid(format!("unsupported version {}", manifest.v)));
    }
    if manifest.artifacts.is_empty() {
        return Err(invalid("a power lists at least one artifact".into()));
    }
    if manifest.artifacts.len() > MAX_MEMBERS {
        return Err(invalid(format!(
            "a power lists at most {MAX_MEMBERS} artifacts"
        )));
    }
    let mut seen = BTreeSet::new();
    let mut members = Vec::with_capacity(manifest.artifacts.len());
    for raw in manifest.artifacts {
        let at = |message: &str| {
            invalid(format!(
                "{} {:?}: {message}",
                raw.artifact_type.as_str(),
                raw.id
            ))
        };
        member_kind(raw.artifact_type).map_err(&at)?;
        let id = ArtifactId::new(&raw.id, limits).map_err(|_| at("invalid artifact id"))?;
        if raw.artifact_type == ArtifactType::Hook {
            crate::hook::parse(id.basename()).map_err(|cause| at(&cause.to_string()))?;
        }
        if !valid_version(&raw.version, raw.exact, limits) {
            return Err(at(
                "version must be latest, MAJOR or MAJOR.MINOR, or an exact version with \"exact\": true",
            ));
        }
        let producer = raw.producer.unwrap_or(producer);
        if !seen.insert((producer, raw.artifact_type, raw.id.clone())) {
            return Err(at("listed twice"));
        }
        members.push(Member {
            producer,
            artifact_type: raw.artifact_type,
            id: raw.id,
            version: raw.version,
            exact: raw.exact,
        });
    }
    Ok(members)
}

fn valid_version(version: &str, exact: bool, limits: ProjectionLimits) -> bool {
    if ConcreteVersion::new(version, limits).is_err() || version.chars().any(char::is_whitespace) {
        return false;
    }
    if exact {
        return !version.eq_ignore_ascii_case("latest");
    }
    version == "latest" || {
        let mut parts = version.split('.');
        let numeric = |part: Option<&str>| {
            part.is_some_and(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        };
        numeric(parts.next())
            && match parts.next() {
                None => true,
                minor => numeric(minor) && parts.next().is_none(),
            }
    }
}

/// Read and validate the manifest of a power payload directory.
pub fn read(
    directory: &Path,
    producer: ProjectId,
    limits: ProjectionLimits,
) -> io::Result<Vec<Member>> {
    let path = directory.join(MANIFEST);
    let metadata = std::fs::symlink_metadata(&path).map_err(|cause| {
        if cause.kind() == io::ErrorKind::NotFound {
            invalid("a power payload holds POWER.json at its root".into())
        } else {
            cause
        }
    })?;
    if !metadata.is_file() {
        return Err(invalid("POWER.json must be a regular file".into()));
    }
    if metadata.len() > MAX_BYTES as u64 {
        return Err(invalid(format!("larger than {MAX_BYTES} bytes")));
    }
    parse(&std::fs::read(path)?, producer, limits)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRODUCER: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAV";
    const OTHER: &str = "01BX5ZZKBKACTAV9WEVGEMMVRZ";

    fn limits() -> ProjectionLimits {
        ProjectionLimits::new(1024, 1000, 4096, 100).unwrap()
    }
    fn producer() -> ProjectId {
        PRODUCER.parse().unwrap()
    }

    #[test]
    fn manifests_list_members_with_a_default_producer() {
        let body = format!(
            r#"{{"v":1,"artifacts":[
                {{"artifact_type":"skill","id":"team/review","version":"latest","exact":false}},
                {{"producer":"{OTHER}","artifact_type":"hook","id":"team/lint.pre-commit.sh","version":"2.1","exact":false}},
                {{"artifact_type":"agent","id":"reviewer","version":"1.4.2","exact":true}},
                {{"artifact_type":"skill","id":"team/review","producer":"{OTHER}","version":"3","exact":false}}
            ]}}"#
        );
        let members = parse(body.as_bytes(), producer(), limits()).unwrap();
        assert_eq!(members.len(), 4);
        assert_eq!(members[0].producer, producer());
        assert_eq!(members[1].producer.to_string(), OTHER);
        assert_eq!(members[1].artifact_type, ArtifactType::Hook);
        assert!(members[2].exact);
        // The same id from another producer is another artifact.
        assert_eq!(members[3].id, "team/review");
    }

    #[test]
    fn manifests_are_strict() {
        let member = |kind: &str, id: &str, version: &str, exact: bool| {
            format!(
                r#"{{"v":1,"artifacts":[{{"artifact_type":"{kind}","id":"{id}","version":"{version}","exact":{exact}}}]}}"#
            )
        };
        for (bad, why) in [
            (r#"{"v":2,"artifacts":[]}"#.to_owned(), "unsupported version"),
            (r#"{"v":1,"artifacts":[]}"#.to_owned(), "at least one"),
            (r#"{"artifacts":[]}"#.to_owned(), "missing field"),
            (r#"{"v":1,"artifacts":[],"x":1}"#.to_owned(), "unknown field"),
            (
                r#"{"v":1,"artifacts":[{"artifact_type":"skill","id":"a","version":"1"}]}"#
                    .to_owned(),
                "missing field",
            ),
            (
                r#"{"v":1,"artifacts":[{"producer":"nope","artifact_type":"skill","id":"a","version":"1","exact":false}]}"#
                    .to_owned(),
                "invalid",
            ),
            (member("script", "a", "1", false), "unknown variant"),
            (member("power", "a", "1", false), "another power"),
            (member("ast", "a", "1", false), "install-native"),
            (member("knowledge", "a", "1", false), "install-native"),
            (member("language", "a", "1", false), "install-native"),
            (member("mcp", "a", "1", false), "MCP"),
            (member("hook", "t/lint.pre-commit", "1", false), "<name>.<event>.sh"),
            (member("skill", "a/../b", "1", false), "invalid artifact id"),
            (member("skill", "a", "1.2.3", false), "version must be"),
            (member("skill", "a", "v1", false), "version must be"),
            (member("skill", "a", "latest", true), "version must be"),
            (member("skill", "a", "", false), "version must be"),
            (
                r#"{"v":1,"artifacts":[{"artifact_type":"skill","id":"a","version":"1","exact":false},{"artifact_type":"skill","id":"a","version":"2","exact":false}]}"#
                    .to_owned(),
                "listed twice",
            ),
        ] {
            let error = parse(bad.as_bytes(), producer(), limits()).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{bad}");
            assert!(error.to_string().contains(why), "{bad}: {error}");
        }
        assert!(
            parse(
                member("skill", "a", "1.2.3", true).as_bytes(),
                producer(),
                limits()
            )
            .is_ok()
        );
        assert!(
            parse(
                member("rule", "a", "12", false).as_bytes(),
                producer(),
                limits()
            )
            .is_ok()
        );
    }

    #[test]
    fn the_payload_holds_power_json_at_its_root() {
        let directory = tempfile::tempdir().unwrap();
        let error = read(directory.path(), producer(), limits()).unwrap_err();
        assert!(error.to_string().contains("POWER.json"), "{error}");
        std::fs::create_dir(directory.path().join(MANIFEST)).unwrap();
        assert!(read(directory.path(), producer(), limits()).is_err());
        std::fs::remove_dir(directory.path().join(MANIFEST)).unwrap();
        std::fs::write(
            directory.path().join(MANIFEST),
            r#"{"v":1,"artifacts":[{"artifact_type":"skill","id":"a","version":"latest","exact":false}]}"#,
        )
        .unwrap();
        assert_eq!(
            read(directory.path(), producer(), limits()).unwrap().len(),
            1
        );
    }
}
