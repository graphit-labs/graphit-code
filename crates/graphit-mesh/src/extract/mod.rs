//! Per-file extraction. Every extractor is a pure function of a repository-relative path and its
//! text, so results can be cached by content digest and refreshed one file at a time.

mod code;
mod contracts;
mod manifests;
mod resources;

use crate::model::Item;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Bump when any extractor changes its output, so cached results are recomputed.
pub const EXTRACTOR_VERSION: u32 = 2;
/// Larger files are generated or data, not sources worth reading for relations.
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// What one file contributes. Besides items it carries facts that only make sense for the whole
/// system and are folded in when the document is built.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileExtract {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<Item>,
    /// Resolved versions from lockfiles, by package identity.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub locks: BTreeMap<String, String>,
    /// gRPC service name to its proto package.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub proto_packages: BTreeMap<String, String>,
    /// Interfaces read from a schema or contract file, kept only when the system also shows that
    /// it serves them (see [`Marker`]); a client keeping a copy of a schema provides nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contract_interfaces: Vec<Item>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub markers: Vec<Marker>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Marker {
    GraphqlServer,
    HttpServer,
}

impl FileExtract {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
            && self.locks.is_empty()
            && self.proto_packages.is_empty()
            && self.contract_interfaces.is_empty()
            && self.markers.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lang {
    Rust,
    Go,
    Java,
    Kotlin,
    Scala,
    Python,
    JavaScript,
    CSharp,
    Ruby,
    Php,
}

impl Lang {
    fn of(path: &str) -> Option<Self> {
        let extension = path.rsplit_once('.')?.1.to_ascii_lowercase();
        Some(match extension.as_str() {
            "rs" => Lang::Rust,
            "go" => Lang::Go,
            "java" => Lang::Java,
            "kt" | "kts" => Lang::Kotlin,
            "scala" => Lang::Scala,
            "py" => Lang::Python,
            "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "mts" | "cts" => Lang::JavaScript,
            "cs" => Lang::CSharp,
            "rb" => Lang::Ruby,
            "php" => Lang::Php,
            _ => return None,
        })
    }

    pub(crate) fn jvm(self) -> bool {
        matches!(self, Lang::Java | Lang::Kotlin | Lang::Scala)
    }
}

/// Whether a path can contribute anything, decided from its name alone so a walk can skip the rest
/// without reading them.
pub fn is_candidate(path: &str) -> bool {
    let name = file_name(path).to_ascii_lowercase();
    manifests::is_manifest(&name)
        || contracts::is_contract(&name)
        || Lang::of(&name).is_some()
        || name.ends_with(".sql")
        || resources::is_config(&name)
}

/// Extracts one file. Never fails: unreadable or unexpected content contributes nothing.
pub fn extract(path: &str, text: &str) -> FileExtract {
    let name = file_name(path).to_ascii_lowercase();
    let mut out = FileExtract::default();
    if manifests::is_manifest(&name) {
        manifests::extract(path, &name, text, &mut out);
    } else if contracts::is_contract(&name) {
        contracts::extract(path, &name, text, &mut out);
    } else if name.ends_with(".sql") {
        code::sql_file(path, text, &mut out);
    } else if let Some(lang) = Lang::of(&name) {
        code::extract(path, lang, text, &mut out);
    }
    resources::extract(path, &name, text, resources::is_config(&name), &mut out);
    for item in out
        .items
        .iter_mut()
        .chain(out.contract_interfaces.iter_mut())
    {
        item.evidence.truncate(crate::model::MAX_EVIDENCE);
    }
    out
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// 1-based line of a byte offset.
pub(crate) fn line_of(text: &str, offset: usize) -> u32 {
    let offset = offset.min(text.len());
    u32::try_from(
        text.as_bytes()[..offset]
            .iter()
            .filter(|b| **b == b'\n')
            .count()
            + 1,
    )
    .unwrap_or(u32::MAX)
}

/// 1-based line of the first line containing `needle`, or 1.
pub(crate) fn line_containing(text: &str, needle: &str) -> u32 {
    text.find(needle).map_or(1, |offset| line_of(text, offset))
}
