//! The mesh over time. Every change to a system's mesh in one version (branch) is a revision:
//! numbered from 1, dated, never rewritten. This module compares revisions and searches them;
//! [`crate::store`] keeps the local ones and the Broker mirrors these rules for its own.

use crate::identity;
use crate::model::{Item, Kind, MeshDocument, ProjectRef, Role, Scope};
use chrono::{DateTime, NaiveDate, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const HISTORY_FORMAT: &str = "graphit.mesh.history/v1";
pub const COMPARE_FORMAT: &str = "graphit.mesh.compare/v1";
pub const SEARCH_FORMAT: &str = "graphit.mesh.search/v1";
/// Revisions on one page of a history, by default and at most.
pub const HISTORY_PAGE: usize = 20;
pub const MAX_HISTORY_PAGE: usize = 100;
/// Changes listed per revision of a history; the counts always cover all of them.
pub const HISTORY_CHANGES: usize = 50;
/// Hits a search returns, by default and at most.
pub const SEARCH_LIMIT: usize = 50;
pub const MAX_SEARCH_LIMIT: usize = 200;

/// A moment as revisions are dated: RFC 3339 in UTC with microseconds, so text order is time
/// order.
pub fn moment(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Micros, true)
}

/// Reads a point in time a caller names: an RFC 3339 time, or a date (`2026-12-17`), which
/// means the end of that day in UTC.
pub fn parse_moment(text: &str) -> Option<String> {
    let text = text.trim();
    if let Ok(time) = DateTime::parse_from_rfc3339(text) {
        return Some(moment(time.with_timezone(&Utc)));
    }
    let day = NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()?;
    Some(moment(
        day.and_hms_micro_opt(23, 59, 59, 999_999)?.and_utc(),
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Added,
    Changed,
    Removed,
}

/// What part of the mesh a change is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    Description,
    Alias,
    External,
    Interface,
    Dependency,
}

/// One difference between two revisions of a system's mesh.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub change: ChangeKind,
    pub part: Part,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<Kind>,
    /// The interface or dependency identity, the alias, the outside system's node id; empty
    /// for the description.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub identity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    /// The node a dependency points at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// The target's or the outside system's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The description, or the entry's note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// What differs in a changed entry (`role`, `version`, `target`, `evidence`, `note`, ...).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<String>,
}

/// What identifies an entry across revisions.
type Key = (Part, Option<Kind>, String, Option<String>);

impl Change {
    fn key(&self) -> Key {
        (
            self.part,
            self.kind,
            self.identity.clone(),
            self.target.clone(),
        )
    }
}

/// An entry as both a [`Change`] and the values compared to tell whether it changed.
struct Fact {
    change: Change,
    values: Vec<(&'static str, String)>,
}

fn facts(document: Option<&MeshDocument>) -> BTreeMap<Key, Fact> {
    let mut facts = BTreeMap::new();
    let Some(document) = document else {
        return facts;
    };
    let blank = |part: Part, identity: String| Change {
        change: ChangeKind::Added,
        part,
        kind: None,
        identity,
        role: None,
        target: None,
        name: None,
        text: None,
        fields: Vec::new(),
    };
    let json = |value: serde_json::Result<String>| value.unwrap_or_default();
    let mut add = |change: Change, values: Vec<(&'static str, String)>| {
        facts.insert(change.key(), Fact { change, values });
    };
    if let Some(text) = &document.description {
        let mut change = blank(Part::Description, String::new());
        change.text = Some(text.clone());
        add(change, vec![("description", text.clone())]);
    }
    for alias in &document.aliases {
        add(blank(Part::Alias, alias.clone()), Vec::new());
    }
    for external in &document.externals {
        let mut change = blank(
            Part::External,
            format!("{}{}", crate::model::EXTERNAL_PREFIX, external.id),
        );
        change.name = Some(external.name.clone());
        change.text = external.note.clone();
        add(
            change,
            vec![
                ("name", external.name.clone()),
                ("aliases", external.aliases.join(" ")),
                ("note", external.note.clone().unwrap_or_default()),
            ],
        );
    }
    let mut items = |part: Part, items: &[Item]| {
        for item in items {
            let mut change = blank(part, item.identity.clone());
            change.kind = Some(item.kind);
            change.role = Some(item.role);
            change.target = item.target.as_ref().and_then(|t| t.node());
            change.name = item.target.as_ref().and_then(|t| t.name.clone());
            change.text = item.note.clone();
            add(
                change,
                vec![
                    ("role", format!("{:?}", item.role)),
                    ("version", item.version.clone().unwrap_or_default()),
                    ("target", json(serde_json::to_string(&item.target))),
                    ("origin", format!("{:?}", item.origin)),
                    ("evidence", json(serde_json::to_string(&item.evidence))),
                    ("note", item.note.clone().unwrap_or_default()),
                ],
            );
        }
    };
    items(Part::Interface, &document.interfaces);
    items(Part::Dependency, &document.dependencies);
    facts
}

/// What changed from `old` to `new`, in part, kind and identity order; `None` is a version with
/// no mesh.
pub fn compare(old: Option<&MeshDocument>, new: Option<&MeshDocument>) -> Vec<Change> {
    let (mut before, after) = (facts(old), facts(new));
    let mut changes: BTreeMap<Key, Change> = BTreeMap::new();
    for (key, fact) in after {
        let mut change = fact.change;
        if let Some(previous) = before.remove(&key) {
            change.fields = fact
                .values
                .iter()
                .zip(&previous.values)
                .filter(|(now, then)| now != then)
                .map(|((field, _), _)| (*field).to_owned())
                .collect();
            if change.fields.is_empty() {
                continue;
            }
            change.change = ChangeKind::Changed;
        }
        changes.insert(key, change);
    }
    for (key, fact) in before {
        changes.insert(
            key,
            Change {
                change: ChangeKind::Removed,
                ..fact.change
            },
        );
    }
    changes.into_values().collect()
}

/// Which revision, and when it was recorded.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevisionRef {
    pub revision: u64,
    pub recorded_at: String,
}

/// One revision of a history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevisionSummary {
    pub revision: u64,
    pub recorded_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The version's current revision.
    pub latest: bool,
    /// The version left the mesh here (its branch is no longer indexed).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub retired: bool,
    pub added: usize,
    pub changed: usize,
    pub removed: usize,
    /// The first [`HISTORY_CHANGES`] changes from the revision before.
    pub changes: Vec<Change>,
}

impl RevisionSummary {
    pub fn new(at: RevisionRef, commit: Option<String>, changes: &[Change]) -> Self {
        let count = |kind| changes.iter().filter(|c| c.change == kind).count();
        Self {
            revision: at.revision,
            recorded_at: at.recorded_at,
            commit,
            latest: false,
            retired: false,
            added: count(ChangeKind::Added),
            changed: count(ChangeKind::Changed),
            removed: count(ChangeKind::Removed),
            changes: changes.iter().take(HISTORY_CHANGES).cloned().collect(),
        }
    }
}

/// The revisions of one system version, newest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct History {
    pub format: String,
    pub scope: Scope,
    pub system: ProjectRef,
    pub version: String,
    /// Every version of the system with a history, one that left the mesh included.
    pub versions: Vec<String>,
    pub revisions: Vec<RevisionSummary>,
    /// Pass as `before` for the next page.
    pub next: Option<u64>,
}

/// What changed in a system version between two revisions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Comparison {
    pub format: String,
    pub scope: Scope,
    pub system: ProjectRef,
    pub version: String,
    pub from: RevisionRef,
    pub to: RevisionRef,
    pub changes: Vec<Change>,
}

/// One entry found in the history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchHit {
    pub system: ProjectRef,
    pub version: String,
    pub part: Part,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<Kind>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub identity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Whether the latest revision still has it.
    pub current: bool,
    /// The first and last revisions that have it.
    pub first: RevisionRef,
    pub last: RevisionRef,
    /// The revision that removed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed: Option<RevisionRef>,
}

/// Entries of every revision that match a query, current or not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchResult {
    pub format: String,
    pub scope: Scope,
    pub query: String,
    /// Every match, the ones beyond the limit included.
    pub total: usize,
    pub hits: Vec<SearchHit>,
}

/// One system version's revisions as a search reads them: each one's changes, oldest first.
pub struct Timeline {
    pub system: ProjectRef,
    pub version: String,
    pub revisions: Vec<(RevisionRef, Vec<Change>)>,
}

fn says(change: &Change, query: &str) -> bool {
    let text = [
        change.kind.map_or("", Kind::as_str),
        &change.identity,
        change.target.as_deref().unwrap_or(""),
        change.name.as_deref().unwrap_or(""),
        change.text.as_deref().unwrap_or(""),
    ]
    .join(" ")
    .to_lowercase();
    if query
        .to_lowercase()
        .split_whitespace()
        .all(|word| text.contains(word))
    {
        return true;
    }
    // `GET /orders/:id` finds `GET /orders/{}`.
    change.kind.is_some_and(|kind| {
        let wanted = identity::normalise(kind, query);
        !wanted.is_empty() && identity::matches(kind, &wanted, &change.identity)
    })
}

/// The entries of `timelines` that match `query` in any revision (all of them when it is
/// empty): exact identities and names first, then the ones seen last.
pub fn search(
    scope: Scope,
    timelines: &[Timeline],
    query: &str,
    kind: Option<Kind>,
    limit: usize,
) -> SearchResult {
    let query = query.trim();
    let mut hits: Vec<SearchHit> = Vec::new();
    for timeline in timelines {
        let mut tracked: BTreeMap<Key, (SearchHit, bool)> = BTreeMap::new();
        let mut previous: Option<&RevisionRef> = None;
        for (at, changes) in &timeline.revisions {
            for change in changes {
                if kind.is_some() && change.kind != kind {
                    continue;
                }
                let (hit, matched) = tracked.entry(change.key()).or_insert_with(|| {
                    let hit = SearchHit {
                        system: timeline.system.clone(),
                        version: timeline.version.clone(),
                        part: change.part,
                        kind: change.kind,
                        identity: change.identity.clone(),
                        target: change.target.clone(),
                        name: None,
                        text: None,
                        current: true,
                        first: at.clone(),
                        last: at.clone(),
                        removed: None,
                    };
                    (hit, false)
                });
                // An old name or note finds the entry too.
                *matched |= says(change, query);
                if change.change == ChangeKind::Removed {
                    hit.current = false;
                    hit.last = previous.unwrap_or(at).clone();
                    hit.removed = Some(at.clone());
                } else {
                    hit.current = true;
                    hit.removed = None;
                }
                hit.name.clone_from(&change.name);
                hit.text.clone_from(&change.text);
            }
            previous = Some(at);
        }
        hits.extend(
            tracked
                .into_values()
                .filter(|(_, matched)| *matched)
                .map(|(mut hit, _)| {
                    if let (true, Some(latest)) = (hit.current, previous) {
                        hit.last = latest.clone();
                    }
                    hit
                }),
        );
    }
    let exact = |hit: &SearchHit| {
        let same = |text: &str| text.eq_ignore_ascii_case(query);
        same(&hit.identity) || hit.name.as_deref().is_some_and(same)
    };
    hits.sort_by(|a, b| {
        exact(b)
            .cmp(&exact(a))
            .then_with(|| b.last.recorded_at.cmp(&a.last.recorded_at))
            .then_with(|| {
                (&a.system.name, &a.version, a.part, &a.identity).cmp(&(
                    &b.system.name,
                    &b.version,
                    b.part,
                    &b.identity,
                ))
            })
    });
    let total = hits.len();
    hits.truncate(limit);
    SearchResult {
        format: SEARCH_FORMAT.to_owned(),
        scope,
        query: query.to_owned(),
        total,
        hits,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::MeshFile;

    fn document(yaml: &str) -> MeshDocument {
        MeshFile::parse(yaml).unwrap().document(
            ProjectRef {
                id: "orders".into(),
                name: "orders".into(),
            },
            "main",
            None,
            "2026-01-01T00:00:00Z".into(),
        )
    }

    fn at(revision: u64) -> RevisionRef {
        RevisionRef {
            revision,
            recorded_at: format!("2026-01-0{revision}T00:00:00.000000Z"),
        }
    }

    const FIRST: &str = "description: Orders\nprovides:\n  - { kind: http, identity: GET /orders/:id }\nconsumes:\n  - { kind: http, identity: POST /pay, target: { project: P, name: payments }, note: checkout }\n";
    const SECOND: &str = "description: Orders\naliases: [orders-svc]\nprovides:\n  - { kind: http, identity: GET /orders/:id, note: cached }\nconsumes:\n  - { kind: http, identity: POST /charges, target: { external: stripe } }\nexternals:\n  - { id: stripe, name: Stripe }\n";

    #[test]
    fn compare_names_what_was_added_changed_and_removed() {
        let (first, second) = (document(FIRST), document(SECOND));
        assert_eq!(compare(Some(&first), Some(&first)), []);
        let shown: Vec<(ChangeKind, Part, String, Vec<String>)> =
            compare(Some(&first), Some(&second))
                .into_iter()
                .map(|c| (c.change, c.part, c.identity, c.fields))
                .collect();
        let none = Vec::new;
        assert_eq!(
            shown,
            [
                (ChangeKind::Added, Part::Alias, "orders-svc".into(), none()),
                (
                    ChangeKind::Added,
                    Part::External,
                    "external:stripe".into(),
                    none()
                ),
                (
                    ChangeKind::Changed,
                    Part::Interface,
                    "GET /orders/{}".into(),
                    vec!["note".to_owned()]
                ),
                (
                    ChangeKind::Added,
                    Part::Dependency,
                    "POST /charges".into(),
                    none()
                ),
                (
                    ChangeKind::Removed,
                    Part::Dependency,
                    "POST /pay".into(),
                    none()
                ),
            ]
        );
        // A version that leaves the mesh removes everything it had.
        assert!(
            compare(Some(&first), None)
                .iter()
                .all(|c| c.change == ChangeKind::Removed)
        );
        assert_eq!(compare(None, Some(&first)).len(), 3);
    }

    #[test]
    fn search_finds_entries_the_latest_revision_no_longer_has() {
        let (first, second) = (document(FIRST), document(SECOND));
        let timeline = [Timeline {
            system: first.project.clone(),
            version: "main".into(),
            revisions: vec![
                (at(1), compare(None, Some(&first))),
                (at(2), compare(Some(&first), Some(&second))),
                (
                    at(3),
                    compare(Some(&second), Some(&document("description: Orders, v3\n"))),
                ),
                (
                    at(4),
                    compare(Some(&document("description: Orders, v3\n")), Some(&first)),
                ),
                (at(5), compare(Some(&first), Some(&second))),
            ],
        }];
        let find = |query: &str, kind| search(Scope::Local, &timeline, query, kind, 10);
        let pay = find("payments", None);
        assert_eq!(pay.total, 1);
        let hit = &pay.hits[0];
        assert_eq!(hit.identity, "POST /pay");
        assert!(!hit.current);
        assert_eq!(
            (
                hit.first.revision,
                hit.last.revision,
                hit.removed.as_ref().unwrap().revision
            ),
            (1, 4, 5)
        );
        // By route shape, current: it came back, so nothing removed it.
        let route = find("get /orders/:id", None);
        assert!(route.hits[0].current);
        assert_eq!(
            (route.hits[0].first.revision, route.hits[0].last.revision),
            (1, 5)
        );
        assert_eq!(route.hits[0].removed, None);
        // An old description finds it, shown as it is now.
        assert_eq!(find("v3", None).hits[0].text.as_deref(), Some("Orders"));
        assert_eq!(find("", Some(Kind::Http)).total, 3);
        assert_eq!(find("nowhere", None).total, 0);
        assert_eq!(search(Scope::Local, &timeline, "", None, 2).hits.len(), 2);
    }

    #[test]
    fn moments_are_utc_microseconds_and_a_date_is_its_whole_day() {
        assert_eq!(
            parse_moment("2026-12-17T10:00:00-03:00").unwrap(),
            "2026-12-17T13:00:00.000000Z"
        );
        assert_eq!(
            parse_moment("2026-12-17").unwrap(),
            "2026-12-17T23:59:59.999999Z"
        );
        assert_eq!(parse_moment("yesterday"), None);
    }
}
