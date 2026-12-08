//! Unified search: one query over tasks, sessions, project and personal memories and Answers,
//! Knowledge and code. Every surface (Root, Role and Live MCP, the CLI, the local and Broker
//! web UIs) runs the same fan-out through its own catalogue calls, so each leg keeps that
//! surface's admission: a leg the caller may not read is skipped, never widened.
//!
//! The pure part ([`Request`], [`merge`]) fuses the legs' rankings with reciprocal rank fusion
//! (k = 60), filters by date, sorts and buckets a timeline. [`run`] drives the legs.
use crate::agent_catalog::{
    self as catalog, Entry,
    input::{Period, Search, SearchKind as Kind, SearchScope, SearchSort as Sort, TextMode},
};
use futures_util::future::{BoxFuture, join_all};
use graphit_core::rank::rrf;
use jiff::{SignedDuration, Timestamp, civil::Date, tz::TimeZone};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::{
    cmp::Ordering,
    collections::BTreeMap,
    time::{Duration, Instant},
};

#[cfg(test)]
mod tests;

/// Hits returned without `limit`, and the largest `limit`.
const DEFAULT_LIMIT: usize = 20;
const MAX_LIMIT: usize = 100;
/// The most each leg is asked for: legs rank their own corpus, the fusion picks the best.
const LEG_LIMIT: usize = 50;
/// A date filter keeps fewer hits than a leg returns, so legs are asked for more.
const DATED_OVERFETCH: usize = 3;
const DAY_MS: i64 = 86_400_000;

/// Whose records a leg reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Scope {
    Project,
    User,
}

/// One source of the fan-out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Leg {
    pub kind: Kind,
    pub scope: Scope,
}
/// Every leg, in report order.
const LEGS: [Leg; 8] = [
    Leg::new(Kind::Task, Scope::Project),
    Leg::new(Kind::Session, Scope::Project),
    Leg::new(Kind::Memory, Scope::Project),
    Leg::new(Kind::Memory, Scope::User),
    Leg::new(Kind::Answer, Scope::Project),
    Leg::new(Kind::Answer, Scope::User),
    Leg::new(Kind::Knowledge, Scope::Project),
    Leg::new(Kind::Ast, Scope::Project),
];
impl Leg {
    const fn new(kind: Kind, scope: Scope) -> Self {
        Self { kind, scope }
    }
    /// The catalogue entry that serves this leg.
    pub(crate) fn entry(self) -> &'static Entry {
        let name = match self.kind {
            Kind::Task | Kind::Session => catalog::TASK_FIND,
            Kind::Memory => catalog::MEMORY_SEARCH,
            Kind::Answer => catalog::ANSWER_SEARCH,
            Kind::Knowledge => catalog::KNOWLEDGE_SEARCH,
            Kind::Ast => catalog::AST_SEARCH,
        };
        entry(name)
    }
    /// The catalogue arguments of this leg's call.
    fn arguments(self, request: &Request, mode: TextMode) -> Map<String, Value> {
        let mut args = Map::new();
        let text_key = match self.kind {
            Kind::Knowledge | Kind::Ast => "query",
            _ => "text",
        };
        args.insert(text_key.into(), request.text.clone().into());
        args.insert("mode".into(), json!(mode));
        args.insert("limit".into(), request.leg_limit().into());
        match self.kind {
            Kind::Task => {
                args.insert("kind".into(), "task".into());
            }
            Kind::Session => {
                args.insert("kind".into(), "session".into());
                // Sessions are matched by title, not ranked.
                args.remove("mode");
            }
            Kind::Memory | Kind::Answer => {
                let scope = match self.scope {
                    Scope::Project => "project",
                    Scope::User => "user",
                };
                args.insert("scope".into(), scope.into());
            }
            Kind::Knowledge | Kind::Ast => {}
        }
        if self.scope == Scope::Project
            && let Some(project) = &request.project
        {
            args.insert("project".into(), project.clone().into());
        }
        args
    }
}
fn entry(name: &str) -> &'static Entry {
    catalog::ENTRIES
        .iter()
        .find(|entry| entry.name == name)
        .expect("catalogue entry")
}

/// A validated search.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Request {
    pub text: String,
    pub mode: TextMode,
    pub kinds: Vec<Kind>,
    pub scope: SearchScope,
    /// Inclusive bounds on `updated_at`, in Unix milliseconds.
    pub since: Option<i64>,
    pub until: Option<i64>,
    pub sort: Sort,
    pub period: Option<Period>,
    pub limit: usize,
    pub project: Option<String>,
}
impl Request {
    /// Parse the catalogue input (`search`), relative to `now` for spans such as `7d`.
    pub(crate) fn parse(args: &Map<String, Value>, now: Timestamp) -> Result<Self, &'static str> {
        let input: Search =
            serde_json::from_value(Value::Object(args.clone())).map_err(|_| "invalid_arguments")?;
        if input.text.trim().is_empty() || input.text.contains('\0') {
            return Err("text_required");
        }
        let limit = match input.limit {
            None => DEFAULT_LIMIT,
            Some(limit) if (1..=MAX_LIMIT as u32).contains(&limit) => limit as usize,
            Some(_) => return Err("invalid_limit"),
        };
        let since = input
            .since
            .as_deref()
            .map(|text| instant(text, false, now).ok_or("invalid_since"))
            .transpose()?;
        let until = input
            .until
            .as_deref()
            .map(|text| instant(text, true, now).ok_or("invalid_until"))
            .transpose()?;
        if let (Some(since), Some(until)) = (since, until)
            && since > until
        {
            return Err("since_after_until");
        }
        let mut kinds = input.kinds.unwrap_or_default();
        kinds.sort();
        kinds.dedup();
        Ok(Self {
            text: input.text,
            mode: input.mode.unwrap_or(TextMode::Hybrid),
            kinds,
            scope: input.scope.unwrap_or(SearchScope::All),
            since,
            until,
            sort: input.sort.unwrap_or(Sort::Relevance),
            period: input.period,
            limit,
            project: input.project,
        })
    }
    /// The legs this request asks for.
    pub(crate) fn legs(&self) -> Vec<Leg> {
        LEGS.into_iter()
            .filter(|leg| self.kinds.is_empty() || self.kinds.contains(&leg.kind))
            .filter(|leg| match self.scope {
                SearchScope::All => true,
                SearchScope::Project => leg.scope == Scope::Project,
                SearchScope::User => leg.scope == Scope::User,
            })
            .collect()
    }
    fn dated(&self) -> bool {
        self.since.is_some() || self.until.is_some()
    }
    fn leg_limit(&self) -> usize {
        let wanted = if self.dated() {
            self.limit.saturating_mul(DATED_OVERFETCH)
        } else {
            self.limit
        };
        wanted.min(LEG_LIMIT)
    }
    fn admits(&self, updated_at: Option<i64>) -> bool {
        if !self.dated() {
            return true;
        }
        updated_at.is_some_and(|at| {
            self.since.is_none_or(|since| at >= since) && self.until.is_none_or(|until| at <= until)
        })
    }
}

/// `text` as Unix milliseconds: an RFC 3339 time, a date (its first or, for `end`, last
/// millisecond, UTC) or a span back from `now` (`7d`, `2w`).
fn instant(text: &str, end: bool, now: Timestamp) -> Option<i64> {
    let text = text.trim();
    if let Ok(at) = text.parse::<Timestamp>() {
        return Some(at.as_millisecond());
    }
    if let Ok(date) = text.parse::<Date>() {
        let start = TimeZone::UTC
            .to_timestamp(date.to_datetime(jiff::civil::Time::midnight()))
            .ok()?
            .as_millisecond();
        return Some(if end { start + DAY_MS - 1 } else { start });
    }
    let (count, unit) = text.split_at(text.len().checked_sub(1)?);
    let count: i64 = count.parse().ok().filter(|count| *count >= 0)?;
    let days = match unit {
        "d" => count,
        "w" => count.checked_mul(7)?,
        _ => return None,
    };
    let seconds = days.checked_mul(86_400)?;
    now.checked_sub(SignedDuration::from_secs(seconds))
        .ok()
        .map(Timestamp::as_millisecond)
}

/// One hit as a leg reported it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Found {
    pub id: String,
    pub title: String,
    pub snippet: Option<String>,
    pub created_at: Option<i64>,
    pub updated_at: Option<i64>,
}

/// What became of one leg.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(crate) enum Status {
    Ok,
    /// Ran in fts: the caller has no embedding model, or this source no vectors.
    Degraded {
        reason: String,
    },
    /// Not read: the caller lacks its read permission, its module is off, or this surface
    /// does not serve it.
    Skipped {
        reason: String,
    },
    /// Failed or ran out of time; the other legs still answer.
    Failed {
        code: String,
    },
}

/// One leg's report and ranked hits.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Outcome {
    pub leg: Leg,
    pub status: Status,
    pub version: Option<String>,
    pub found: Vec<Found>,
}

#[derive(Serialize)]
struct Hit {
    kind: Kind,
    id: String,
    scope: Scope,
    title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    snippet: Option<String>,
    score: f64,
    created_at: Option<String>,
    updated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    #[serde(skip)]
    updated: Option<i64>,
}
impl Hit {
    fn key(&self) -> String {
        format!("{}:{}", kind_name(self.kind), self.id)
    }
}
fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Task => "task",
        Kind::Session => "session",
        Kind::Memory => "memory",
        Kind::Answer => "answer",
        Kind::Knowledge => "knowledge",
        Kind::Ast => "ast",
    }
}
/// Newest first, undated last; then a stable identity order.
fn by_recency(a: &Hit, b: &Hit) -> Ordering {
    match (a.updated, b.updated) {
        (Some(a), Some(b)) => b.cmp(&a),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}
/// Oldest first, undated last.
fn by_age(a: &Hit, b: &Hit) -> Ordering {
    match (a.updated, b.updated) {
        (Some(a), Some(b)) => a.cmp(&b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}
fn by_identity(a: &Hit, b: &Hit) -> Ordering {
    (a.kind, a.scope, &a.id).cmp(&(b.kind, b.scope, &b.id))
}

/// RFC 3339 (UTC, whole seconds) for a Unix millisecond time.
fn rfc3339(ms: i64) -> Option<String> {
    Timestamp::from_second(ms.div_euclid(1000))
        .ok()
        .map(|at| at.to_string())
}
fn civil(ms: i64) -> Option<Date> {
    Timestamp::from_millisecond(ms)
        .ok()
        .map(|at| TimeZone::UTC.to_datetime(at).date())
}

/// The bucket of one date: its key and first and last day.
fn bucket(period: Period, date: Date) -> Option<(String, Date, Date)> {
    Some(match period {
        Period::Day => (date.to_string(), date, date),
        Period::Week => {
            let week = date.iso_week_date();
            (
                format!("{:04}-W{:02}", week.year(), week.week()),
                week.first_of_week().ok()?.date(),
                week.last_of_week().ok()?.date(),
            )
        }
        Period::Month => (
            format!("{:04}-{:02}", date.year(), date.month()),
            date.first_of_month(),
            date.last_of_month(),
        ),
    })
}
/// Day buckets up to a month of history, weeks up to half a year, months beyond.
fn auto_period(hits: &[Hit]) -> Period {
    let dated = hits.iter().filter_map(|hit| hit.updated);
    let span = match (dated.clone().min(), dated.max()) {
        (Some(first), Some(last)) => last - first,
        _ => 0,
    };
    if span <= 31 * DAY_MS {
        Period::Day
    } else if span <= 183 * DAY_MS {
        Period::Week
    } else {
        Period::Month
    }
}
#[derive(Default, Serialize)]
struct Bucket {
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    start: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    end: Option<String>,
    count: usize,
    kinds: BTreeMap<&'static str, usize>,
    ids: Vec<String>,
}
impl Bucket {
    fn add(&mut self, hit: &Hit) {
        self.count += 1;
        *self.kinds.entry(kind_name(hit.kind)).or_default() += 1;
        self.ids.push(hit.key());
    }
}
fn timeline(hits: &[Hit], period: Period) -> Value {
    let mut buckets: Vec<Bucket> = Vec::new();
    let mut undated = Bucket::default();
    for hit in hits {
        let Some((key, start, end)) = hit.updated.and_then(civil).and_then(|d| bucket(period, d))
        else {
            undated.add(hit);
            continue;
        };
        if buckets.last().and_then(|last| last.key.as_deref()) != Some(key.as_str()) {
            buckets.push(Bucket {
                key: Some(key),
                start: Some(start.to_string()),
                end: Some(end.to_string()),
                ..Bucket::default()
            });
        }
        buckets.last_mut().expect("pushed").add(hit);
    }
    let mut value = json!({"period": period, "buckets": buckets});
    if undated.count > 0 {
        value["undated"] = json!(undated);
    }
    value
}

/// Fuse the legs' rankings and shape the response.
pub(crate) fn merge(request: &Request, outcomes: Vec<Outcome>) -> Value {
    let mut legs = Vec::with_capacity(outcomes.len());
    let mut lists = Vec::with_capacity(outcomes.len());
    for outcome in outcomes {
        let mut report = serde_json::to_value(&outcome.status).expect("leg status");
        report["kind"] = json!(outcome.leg.kind);
        report["scope"] = json!(outcome.leg.scope);
        report["count"] = json!(outcome.found.len());
        legs.push(report);
        let leg = outcome.leg;
        let version = outcome.version;
        lists.push(
            outcome
                .found
                .into_iter()
                .map(|found| {
                    let id = (leg.kind, leg.scope, found.id.clone());
                    let hit = Hit {
                        kind: leg.kind,
                        id: found.id,
                        scope: leg.scope,
                        title: found.title,
                        snippet: found.snippet,
                        score: 0.0,
                        created_at: found.created_at.and_then(rfc3339),
                        updated_at: found.updated_at.and_then(rfc3339),
                        version: (leg.scope == Scope::Project)
                            .then(|| version.clone())
                            .flatten(),
                        updated: found.updated_at,
                    };
                    (id, hit)
                })
                .collect::<Vec<_>>(),
        );
    }
    let mut hits: Vec<Hit> = rrf::fuse_by(lists, |a, b| {
        let (a, b) = (first(&a.lists), first(&b.lists));
        by_recency(a, b).then_with(|| by_identity(a, b))
    })
    .into_iter()
    .filter_map(|mut fused| {
        let score = fused.score;
        let mut hit = fused.lists.iter_mut().find_map(Option::take)?;
        hit.score = score;
        Some(hit)
    })
    .filter(|hit| request.admits(hit.updated))
    .collect();
    let total = hits.len();
    match request.sort {
        Sort::Relevance | Sort::Timeline => hits.truncate(request.limit),
        Sort::Recent => {
            hits.sort_by(|a, b| {
                by_recency(a, b)
                    .then_with(|| b.score.total_cmp(&a.score))
                    .then_with(|| by_identity(a, b))
            });
            hits.truncate(request.limit);
        }
    }
    let mut value = json!({
        "mode": request.mode,
        "sort": request.sort,
        "total": total,
    });
    if request.sort == Sort::Timeline {
        // Oldest first, so the hits read as the order things happened in.
        hits.sort_by(|a, b| {
            by_age(a, b)
                .then_with(|| b.score.total_cmp(&a.score))
                .then_with(|| by_identity(a, b))
        });
        let period = request.period.unwrap_or_else(|| auto_period(&hits));
        value["timeline"] = timeline(&hits, period);
    }
    value["hits"] = json!(hits);
    value["legs"] = Value::Array(legs);
    value
}
fn first<T>(lists: &[Option<T>]) -> &T {
    lists.iter().find_map(Option::as_ref).expect("fused item")
}

// ------------------------------------------------------------------ leg output

/// The first array under one of `keys`, looking through `native` and `result` wrappers.
fn array<'a>(value: &'a Value, keys: &[&str]) -> &'a [Value] {
    fn find<'a>(value: &'a Value, keys: &[&str], depth: usize) -> Option<&'a [Value]> {
        let object = value.as_object()?;
        for key in keys {
            if let Some(Value::Array(items)) = object.get(*key) {
                return Some(items);
            }
        }
        if depth == 0 {
            return None;
        }
        ["native", "result"]
            .iter()
            .filter_map(|key| object.get(*key))
            .find_map(|inner| find(inner, keys, depth - 1))
    }
    find(value, keys, 3).unwrap_or(&[])
}
/// Any field among the wrappers, by the first key present.
fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    let mut current = value;
    for _ in 0..4 {
        if let Some(found) = current.get(key) {
            return Some(found);
        }
        current = ["native", "result"]
            .iter()
            .find_map(|wrapper| current.get(*wrapper))?;
    }
    None
}
fn text(value: &Value, key: &str) -> Option<String> {
    match value.get(key)? {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}
/// A time in any of the shapes the stores report: Unix milliseconds, an RFC 3339 string or a
/// serialized `SystemTime`.
fn millis(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(number) => {
            let n = number.as_i64()?;
            // Seconds before the year 5138 are below 1e11; records use milliseconds.
            Some(if n.abs() < 100_000_000_000 {
                n * 1000
            } else {
                n
            })
        }
        Value::String(text) => text
            .parse::<Timestamp>()
            .ok()
            .map(Timestamp::as_millisecond),
        Value::Object(object) => {
            let seconds = object.get("secs_since_epoch")?.as_i64()?;
            let nanos = object
                .get("nanos_since_epoch")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            seconds.checked_mul(1000)?.checked_add(nanos / 1_000_000)
        }
        _ => None,
    }
}
const SNIPPET_CHARS: usize = 240;
fn snippet(text: &str) -> Option<String> {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    Some(match collapsed.char_indices().nth(SNIPPET_CHARS) {
        Some((end, _)) => format!("{}…", &collapsed[..end]),
        None => collapsed,
    })
}

/// The ranked hits of one leg's successful output.
pub(crate) fn found(kind: Kind, value: &Value) -> Vec<Found> {
    let hit = |item: &Value, snippet: Option<String>, created: &str| {
        Some(Found {
            id: text(item, "id")?,
            title: text(item, "title").unwrap_or_default(),
            snippet,
            created_at: millis(item.get(created)),
            updated_at: millis(item.get("updated_at")),
        })
    };
    match kind {
        Kind::Task | Kind::Session => {
            let wanted = kind_name(kind);
            array(value, &["items"])
                .iter()
                .filter(|item| item.get("kind").is_none_or(|k| k == wanted))
                .filter_map(|item| {
                    let detail = item
                        .get("progress")
                        .and_then(|progress| {
                            progress
                                .get("body")
                                .or(Some(progress))
                                .and_then(Value::as_str)
                        })
                        .and_then(snippet)
                        .or_else(|| text(item, "status"));
                    hit(item, detail, "created_at")
                })
                .collect()
        }
        Kind::Memory => array(value, &["hits"])
            .iter()
            .filter_map(|item| {
                let memory = item.get("current").unwrap_or(item);
                let body = memory.get("body").and_then(Value::as_str).and_then(snippet);
                hit(memory, body, "created_at")
            })
            .collect(),
        Kind::Answer => array(value, &["hits"])
            .iter()
            .filter_map(|item| {
                let detail = text(item, "snippet").or_else(|| text(item, "question"));
                hit(item, detail, "created_at")
            })
            .collect(),
        Kind::Knowledge => array(value, &["hits"])
            .iter()
            .filter_map(|item| {
                let preview = item
                    .get("preview")
                    .and_then(|preview| preview.get("text").or(Some(preview)))
                    .and_then(Value::as_str)
                    .and_then(snippet);
                Some(Found {
                    id: text(item, "slug")?,
                    title: text(item, "title").unwrap_or_default(),
                    snippet: preview,
                    created_at: None,
                    updated_at: millis(item.get("updated_at")),
                })
            })
            .collect(),
        Kind::Ast => array(value, &["results", "hits", "rows"])
            .iter()
            .filter_map(|item| {
                let id = text(item, "entity_key").or_else(|| text(item, "uid"))?;
                let place = match (
                    text(item, "path"),
                    item.get("start_line").and_then(Value::as_u64),
                ) {
                    (Some(path), Some(line)) => Some(format!("{path}:{line}")),
                    (path, _) => path,
                };
                let detail = [text(item, "kind"), place]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" ");
                Some(Found {
                    id,
                    title: text(item, "name").unwrap_or_default(),
                    snippet: (!detail.is_empty()).then_some(detail),
                    created_at: None,
                    updated_at: None,
                })
            })
            .collect(),
    }
}

/// Knowledge pages' `updated_at` by slug, from a `knowledge_list` output.
pub(crate) fn page_dates(value: &Value) -> BTreeMap<String, i64> {
    array(value, &["documents", "heads", "items", "pages"])
        .iter()
        .filter_map(|page| Some((text(page, "slug")?, millis(page.get("updated_at"))?)))
        .collect()
}

/// Failure codes that mean the caller may not read the leg.
const DENIED: &[&str] = &[
    "authentication_or_permission_denied",
    "permission_denied",
    "forbidden",
    "broker_identity_denied",
    // The Broker refuses this module of the project to a web user.
    "project_access_denied",
    "role_credential_required",
    "native_credential_required",
    "credential_required",
];
/// Failure codes that mean no embedding model served the query.
const MODEL: &[&str] = &[
    "model_unavailable",
    // No embedding configuration is attached for the project yet.
    "configuration_unavailable",
    "model_disabled",
    "embedding_service_unavailable",
    "embedding_service_failure",
    "semantic_unavailable",
    "vector_unavailable",
];
/// Failure codes that mean this surface or module does not serve the leg.
const UNSERVED: &[&str] = &[
    "user_scope_unavailable",
    "user_scope_has_no_project",
    "project_context_unsupported",
    "tool_unavailable_for_broker_callers",
    "unknown_tool",
    "unknown_live_tool",
    "context_not_selected",
    "selected_context_unavailable",
    "project_required",
    "task_unavailable",
    "record_service_unavailable",
    "answer_module_unavailable",
];

/// The code of a failed leg's output.
pub(crate) fn failure_code(value: &Value) -> String {
    let inner = value
        .get("error")
        .filter(|error| error.is_object())
        .unwrap_or(value);
    if let Some(code) = inner.get("code").and_then(Value::as_str) {
        return code.to_owned();
    }
    match inner
        .get("http_status")
        .or_else(|| value.get("http_status"))
        .and_then(Value::as_u64)
    {
        Some(401 | 403) => "authentication_or_permission_denied".into(),
        Some(404) => "not_found".into(),
        Some(status) => format!("http_{status}"),
        None => inner
            .get("message")
            .and_then(Value::as_str)
            .map(|message| message.to_ascii_lowercase().replace(' ', "_"))
            .unwrap_or_else(|| "failed".into()),
    }
}
enum Classified {
    Skip(String),
    Model(String),
    Fail(String),
}
fn classify(code: String) -> Classified {
    if DENIED.contains(&code.as_str()) {
        Classified::Skip("permission".into())
    } else if code.ends_with("_disabled") && code != "model_disabled" {
        Classified::Skip("disabled".into())
    } else if MODEL.contains(&code.as_str()) {
        Classified::Model(code)
    } else if UNSERVED.contains(&code.as_str()) {
        Classified::Skip("unavailable".into())
    } else {
        Classified::Fail(code)
    }
}
/// A successful output that ranked without its semantic part: `(rerun in fts, reason)`.
fn model_gap(value: &Value) -> Option<(bool, String)> {
    if field(value, "state").and_then(Value::as_str) == Some("unavailable") {
        let reason = field(value, "reason")
            .and_then(Value::as_str)
            .unwrap_or("model_unavailable");
        return Some((true, reason.to_owned()));
    }
    for key in ["degraded", "vector_status", "reason"] {
        if let Some(reason) = field(value, key).and_then(Value::as_str) {
            return Some((false, reason.to_owned()));
        }
    }
    None
}

// ------------------------------------------------------------------ fan-out

/// One surface's access to the catalogue, under the caller's own admission.
pub(crate) trait Caller: Sync {
    /// Why this surface does not read `leg` for this caller (`permission`, `disabled`,
    /// `unavailable`), or `None` when it may try.
    fn skip(&self, leg: Leg) -> Option<&'static str>;
    /// The project version that project-scoped hits belong to, when known.
    fn version(&self) -> Option<String>;
    /// Call one catalogue entry; `Err` carries the failure output.
    fn call(
        &self,
        entry: &'static Entry,
        args: Map<String, Value>,
    ) -> BoxFuture<'_, Result<Value, Value>>;
}

/// Run every requested leg concurrently, each bounded by `deadline`, and merge them.
pub(crate) async fn run(caller: &dyn Caller, request: &Request, deadline: Instant) -> Value {
    // Leave a moment after the legs to merge and deliver.
    let margin = deadline
        .saturating_duration_since(Instant::now())
        .div_f64(10.0)
        .min(Duration::from_secs(2));
    let leg_deadline = deadline.checked_sub(margin).unwrap_or(deadline);
    let version = caller.version();
    let legs = request.legs().into_iter().map(|leg| {
        let version = version.clone();
        async move {
            let (status, found) = match caller.skip(leg) {
                Some(reason) => (
                    Status::Skipped {
                        reason: reason.into(),
                    },
                    Vec::new(),
                ),
                None => match tokio::time::timeout_at(
                    leg_deadline.into(),
                    run_leg(caller, leg, request),
                )
                .await
                {
                    Ok(result) => result,
                    Err(_) => (
                        Status::Failed {
                            code: "deadline".into(),
                        },
                        Vec::new(),
                    ),
                },
            };
            Outcome {
                leg,
                status,
                version,
                found,
            }
        }
    });
    let outcomes = join_all(legs).await;
    merge(request, outcomes)
}

async fn run_leg(caller: &dyn Caller, leg: Leg, request: &Request) -> (Status, Vec<Found>) {
    let entry = leg.entry();
    let mut status = Status::Ok;
    let mut result = caller
        .call(entry, leg.arguments(request, request.mode))
        .await;
    let rerun = match &result {
        _ if request.mode == TextMode::Fts || leg.kind == Kind::Session => None,
        Ok(value) => model_gap(value).filter(|(rerun, _)| *rerun).map(|(_, r)| r),
        Err(failure) => match classify(failure_code(failure)) {
            Classified::Model(code) => Some(code),
            _ => None,
        },
    };
    if let Some(reason) = rerun {
        status = Status::Degraded { reason };
        result = caller
            .call(entry, leg.arguments(request, TextMode::Fts))
            .await;
    }
    let value = match result {
        Ok(value) => value,
        Err(failure) => {
            let status = match classify(failure_code(&failure)) {
                Classified::Skip(reason) => Status::Skipped { reason },
                Classified::Model(code) | Classified::Fail(code) => Status::Failed { code },
            };
            return (status, Vec::new());
        }
    };
    if status == Status::Ok
        && request.mode != TextMode::Fts
        && leg.kind != Kind::Session
        && let Some((_, reason)) = model_gap(&value)
    {
        status = Status::Degraded { reason };
    }
    let mut found = found(leg.kind, &value);
    if leg.kind == Kind::Knowledge && !found.is_empty() {
        // Search hits carry no dates; the page heads do.
        let mut args = Map::new();
        args.insert("limit".into(), json!(MAX_LIMIT));
        if let Some(project) = &request.project {
            args.insert("project".into(), project.clone().into());
        }
        if let Ok(heads) = caller
            .call(self::entry(catalog::KNOWLEDGE_LIST), args)
            .await
        {
            let dates = page_dates(&heads);
            for page in &mut found {
                page.updated_at = page.updated_at.or_else(|| dates.get(&page.id).copied());
            }
        }
    }
    (status, found)
}

/// The response for a request that could not be parsed.
pub(crate) fn invalid(code: &str) -> Value {
    json!({"error":{"code":code,"message":code.replace('_', " ")}})
}
