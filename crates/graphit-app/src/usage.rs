//! Usage events, sent only to a Broker.
//!
//! With a Broker provider the daemon counts what happens per hour in memory (its daemon,
//! projects and indexing, MCP tool calls, and the web UI with Live search) and every few minutes
//! sends the counts to the Broker's `POST /v1/usage/events`, which keeps them in its database for
//! its usage dashboard. The Broker's usage settings (`GET /v1/usage/policy`) decide which
//! categories are counted and whether a count names the person it is for; what they leave out
//! is never sent. With the local provider, or a Broker that does not take usage, nothing is
//! counted and nothing is sent.
use crate::live_project_selections::LiveProjectSelections;
use graphit_daemon::auth_startup::DaemonAuth;
use graphit_hub::{native::ContentLimits, policy::RequestContext};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio_util::sync::CancellationToken;

/// How often counts are sent.
const FLUSH_EVERY: Duration = Duration::from_secs(300);
/// The most distinct counts kept between sends; past it new kinds of event are dropped.
const MAX_COUNTS: usize = 5000;
/// What one report may carry (the Broker's limits).
const MAX_REPORT_COUNTS: usize = 5000;
const MAX_REPORT_PROJECTS: usize = 2000;
const CALL_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Category {
    /// The daemon starting and stopping.
    Installation,
    /// Projects registered and indexed.
    Project,
    /// MCP tool calls.
    Mcp,
    /// The web UI: Live search turns and Answer refinements.
    Web,
}
impl Category {
    const ALL: [Self; 4] = [Self::Installation, Self::Project, Self::Mcp, Self::Web];
    fn name(self) -> &'static str {
        match self {
            Self::Installation => "installation",
            Self::Project => "project",
            Self::Mcp => "mcp",
            Self::Web => "web",
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Outcome {
    Ok,
    Error,
    Cancelled,
}
impl Outcome {
    pub(crate) fn of(ok: bool) -> Self {
        if ok { Self::Ok } else { Self::Error }
    }
    pub(crate) fn of_turn(outcome: &crate::knowledge_live::TurnOutcome) -> Self {
        match outcome {
            crate::knowledge_live::TurnOutcome::Completed => Self::Ok,
            crate::knowledge_live::TurnOutcome::Cancelled => Self::Cancelled,
            crate::knowledge_live::TurnOutcome::Failed => Self::Error,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Error => "error",
            Self::Cancelled => "cancelled",
        }
    }
}
/// The person a count is for, when a shared server acts for someone signed in to its Broker.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub(crate) struct Person {
    pub(crate) issuer: String,
    pub(crate) subject: String,
    pub(crate) name: String,
}
impl Person {
    pub(crate) fn of(identity: &graphit_auth::BrokerIdentity) -> Self {
        Self {
            issuer: identity.issuer.clone(),
            subject: identity.subject.clone(),
            name: identity.username.clone().unwrap_or_default(),
        }
    }
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Key {
    hour: i64,
    category: Category,
    event: &'static str,
    detail: String,
    outcome: Outcome,
    project: String,
    version: String,
    person: Option<Person>,
}

struct Recorder {
    /// Counting at all: a Broker is active and takes usage.
    enabled: AtomicBool,
    state: Mutex<State>,
}
struct State {
    categories: [bool; 4],
    people: bool,
    counts: BTreeMap<Key, i64>,
}

static RECORDER: Recorder = Recorder {
    enabled: AtomicBool::new(false),
    state: Mutex::new(State {
        categories: [true; 4],
        people: false,
        counts: BTreeMap::new(),
    }),
};

fn hour_now() -> i64 {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    i64::try_from(seconds / 3600 * 3600).unwrap_or(0)
}
fn short(text: &str, max: usize) -> String {
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    let text = text.trim();
    match text.char_indices().nth(max) {
        Some((end, _)) => text[..end].trim_end().to_owned(),
        None => text.to_owned(),
    }
}

/// Whether events are counted at all: a Broker that takes usage is active.
pub(crate) fn counting() -> bool {
    RECORDER.enabled.load(Ordering::Relaxed)
}

/// Counts one event. A no-op unless a Broker that takes usage is active and its settings keep
/// `category`.
pub(crate) fn record(
    category: Category,
    event: &'static str,
    detail: &str,
    outcome: Outcome,
    project: Option<(&str, &str)>,
    person: Option<Person>,
) {
    if !RECORDER.enabled.load(Ordering::Relaxed) {
        return;
    }
    #[cfg(test)]
    if !tests::COUNTING.with(std::cell::Cell::get) {
        return;
    }
    let Ok(mut state) = RECORDER.state.lock() else {
        return;
    };
    if !state.categories[category as usize] {
        return;
    }
    // People are dropped when sending, once the policy is known (`take`).
    let (project, version) = project.map_or((String::new(), String::new()), |(id, version)| {
        (id.to_owned(), version.to_owned())
    });
    let key = Key {
        hour: hour_now(),
        category,
        event,
        detail: short(detail, 64),
        outcome,
        project,
        version,
        person,
    };
    let full = state.counts.len() >= MAX_COUNTS;
    match state.counts.get_mut(&key) {
        Some(count) => *count = count.saturating_add(1),
        None if !full => {
            state.counts.insert(key, 1);
        }
        None => {}
    }
}

/// What the Broker's usage settings keep.
#[derive(Deserialize)]
struct Policy {
    categories: Vec<String>,
    people: bool,
}

#[derive(Serialize)]
struct ReportWire<'a> {
    batch: String,
    installation: InstallationWire<'a>,
    projects: Vec<ProjectWire>,
    counts: Vec<CountWire>,
}
#[derive(Clone, Copy, Serialize)]
struct InstallationWire<'a> {
    id: &'a str,
    kind: &'static str,
    version: &'static str,
    os: &'static str,
    arch: &'static str,
    started_at: i64,
}
#[derive(Clone, Serialize)]
struct ProjectWire {
    id: String,
    version: String,
    name: String,
}
#[derive(Serialize)]
struct CountWire {
    hour: i64,
    category: &'static str,
    event: &'static str,
    detail: String,
    outcome: &'static str,
    project: String,
    version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    person: Option<Person>,
    count: i64,
}

/// Sends the counts to the active Broker every [`FLUSH_EVERY`] and when the daemon stops.
pub(crate) struct Reporter {
    pub(crate) auth: Arc<DaemonAuth>,
    pub(crate) installation_id: String,
    pub(crate) projects: Arc<LiveProjectSelections>,
    pub(crate) content: ContentLimits,
    pub(crate) allow_loopback_http: bool,
    pub(crate) started_at: i64,
}

impl Reporter {
    /// Counts the daemon's start, sends every few minutes, and on `stop` counts the stop and
    /// sends what is left.
    pub(crate) async fn run(self, stop: CancellationToken) {
        // Before the first policy arrives, a Broker provider counts every category, unnamed.
        let broker = matches!(self.auth.issuer().instruction_broker_origin(), Ok(Some(_)));
        RECORDER.enabled.store(broker, Ordering::Relaxed);
        record(
            Category::Installation,
            "daemon_start",
            "",
            Outcome::Ok,
            None,
            None,
        );
        let mut ticks = tokio::time::interval(FLUSH_EVERY);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = stop.cancelled() => break,
                _ = ticks.tick() => self.flush().await,
            }
        }
        record(
            Category::Installation,
            "daemon_stop",
            "",
            Outcome::Ok,
            None,
            None,
        );
        self.flush().await;
    }

    async fn flush(&self) {
        if let Err(error) = self.try_flush().await {
            eprintln!("Graphit usage report: {error}");
        }
    }

    async fn try_flush(&self) -> std::io::Result<()> {
        let Some(origin) = self.auth.issuer().instruction_broker_origin()? else {
            stop_counting();
            return Ok(());
        };
        let cancel = graphit_core::file_lock::Cancellation::default();
        let original = RequestContext::new(self.content, &cancel, Instant::now() + CALL_TIMEOUT)
            .map_err(std::io::Error::other)?;
        let owner = self.auth.issuer().installation_principal();
        let Some(policy) = self
            .auth
            .issuer()
            .fetch_broker_usage_policy(&owner, &original, &origin, self.allow_loopback_http)
            .await?
        else {
            stop_counting();
            return Ok(());
        };
        let policy: Policy = serde_json::from_slice(&policy).map_err(std::io::Error::other)?;
        let counts = take(&policy);
        let projects = if policy.categories.iter().any(|c| c == "project") {
            self.served_projects(&original)?
        } else {
            Vec::new()
        };
        let installation = InstallationWire {
            id: &self.installation_id,
            kind: if self.auth.issuer().broker_service_credential()? {
                "server"
            } else {
                "local"
            },
            version: env!("GRAPHIT_COMPILED_BUILD_VERSION"),
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
            started_at: self.started_at,
        };
        let mut pending = counts.into_iter().peekable();
        let mut first = true;
        while first || pending.peek().is_some() {
            let batch: Vec<(Key, i64)> = pending.by_ref().take(MAX_REPORT_COUNTS).collect();
            let report = ReportWire {
                batch: ulid::Ulid::generate().to_string(),
                installation,
                projects: if first { projects.clone() } else { Vec::new() },
                counts: batch
                    .iter()
                    .map(|(key, count)| CountWire {
                        hour: key.hour,
                        category: key.category.name(),
                        event: key.event,
                        detail: key.detail.clone(),
                        outcome: key.outcome.name(),
                        project: key.project.clone(),
                        version: key.version.clone(),
                        person: key.person.clone(),
                        count: *count,
                    })
                    .collect(),
            };
            first = false;
            let body = serde_json::to_vec(&report).map_err(std::io::Error::other)?;
            let sent = self
                .auth
                .issuer()
                .send_broker_usage(&owner, &original, &origin, &body, self.allow_loopback_http)
                .await;
            match sent {
                Ok(Some(_)) => {}
                Ok(None) => {
                    stop_counting();
                    return Ok(());
                }
                Err(error) => {
                    // Kept for the next send, as far as the bound allows.
                    restore(batch.into_iter().chain(pending));
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    fn served_projects(&self, original: &RequestContext<'_>) -> std::io::Result<Vec<ProjectWire>> {
        let snapshot = self.projects.snapshot()?;
        let names = crate::live_project_selections::project_names(
            snapshot.projects.iter(),
            original.snapshot(),
        )?
        .into_iter()
        .map(|name| (name.project_id, name.name))
        .collect::<BTreeMap<_, _>>();
        let mut projects = Vec::new();
        for (_, id, version) in snapshot.projects.iter() {
            let project = ProjectWire {
                id: id.to_string(),
                version: version.version().to_owned(),
                name: short(names.get(id).map_or("", String::as_str), 256),
            };
            if !projects
                .iter()
                .any(|p: &ProjectWire| p.id == project.id && p.version == project.version)
            {
                projects.push(project);
            }
        }
        projects.truncate(MAX_REPORT_PROJECTS);
        Ok(projects)
    }
}

/// No Broker, or one that does not take usage: stop counting and forget what was counted.
fn stop_counting() {
    RECORDER.enabled.store(false, Ordering::Relaxed);
    if let Ok(mut state) = RECORDER.state.lock() {
        state.counts.clear();
    }
}

/// Applies `policy` and takes the counts to send: categories it leaves out are dropped, and
/// people too when it does not name them.
fn take(policy: &Policy) -> Vec<(Key, i64)> {
    RECORDER.enabled.store(true, Ordering::Relaxed);
    let Ok(mut state) = RECORDER.state.lock() else {
        return Vec::new();
    };
    for category in Category::ALL {
        state.categories[category as usize] =
            policy.categories.iter().any(|c| c == category.name());
    }
    state.people = policy.people;
    let counts = std::mem::take(&mut state.counts);
    let mut kept: BTreeMap<Key, i64> = BTreeMap::new();
    for (mut key, count) in counts {
        if !state.categories[key.category as usize] {
            continue;
        }
        if !policy.people {
            key.person = None;
        }
        *kept.entry(key).or_default() += count;
    }
    kept.into_iter().collect()
}

fn restore(counts: impl IntoIterator<Item = (Key, i64)>) {
    let Ok(mut state) = RECORDER.state.lock() else {
        return;
    };
    for (key, count) in counts {
        let full = state.counts.len() >= MAX_COUNTS;
        match state.counts.get_mut(&key) {
            Some(existing) => *existing = existing.saturating_add(count),
            None if !full => {
                state.counts.insert(key, count);
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// Only the test's own thread counts: other tests share the process-wide recorder.
        pub(super) static COUNTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// The recorder is process-wide: one test drives it from start to end.
    #[test]
    fn counts_follow_the_broker_policy() {
        COUNTING.with(|counting| counting.set(true));
        stop_counting();
        record(Category::Mcp, "tool_call", "x", Outcome::Ok, None, None);
        assert!(RECORDER.state.lock().unwrap().counts.is_empty());

        RECORDER.enabled.store(true, Ordering::Relaxed);
        let alice = Person {
            issuer: "https://broker".into(),
            subject: "alice".into(),
            name: "alice".into(),
        };
        for _ in 0..3 {
            record(
                Category::Mcp,
                "tool_call",
                "graphit_search",
                Outcome::Ok,
                Some(("01D39ZY06FGSCTVN4T2V9PKHFZ", "main")),
                Some(alice.clone()),
            );
        }
        record(
            Category::Web,
            "live_turn",
            "claude",
            Outcome::Error,
            None,
            None,
        );
        let taken = take(&Policy {
            categories: vec!["mcp".into()],
            people: true,
        });
        assert_eq!(taken.len(), 1);
        assert_eq!(taken[0].1, 3);
        assert_eq!(taken[0].0.person.as_ref(), Some(&alice));

        // After the policy: web is no longer counted, people are named.
        record(
            Category::Web,
            "live_turn",
            "claude",
            Outcome::Ok,
            None,
            None,
        );
        assert!(RECORDER.state.lock().unwrap().counts.is_empty());
        record(
            Category::Mcp,
            "tool_call",
            "graphit_search",
            Outcome::Ok,
            None,
            Some(alice),
        );
        let taken = take(&Policy {
            categories: vec!["mcp".into(), "web".into()],
            people: false,
        });
        assert_eq!(taken.len(), 1);
        assert!(taken[0].0.person.is_none());

        restore(taken);
        assert_eq!(RECORDER.state.lock().unwrap().counts.len(), 1);
        stop_counting();
        assert!(RECORDER.state.lock().unwrap().counts.is_empty());
        assert_eq!(short("  a\nb  ", 64), "ab");
        assert_eq!(short("abcdef", 3), "abc");
    }
}
