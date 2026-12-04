//! The local provider's models install themselves. Whenever the active provider runs a service
//! on this machine (`local` mode), the daemon downloads that service's pinned model in the
//! background, however the provider became active: a fresh installation, the Broker removed, a
//! local provider configured, an `auth.json` without a provider. One place decides: the
//! daemon's [`Downloader`] follows the auth store. A provider that runs nothing locally (a
//! Broker) cancels a running download and its partial files go with it. Downloads use the
//! pinned sources and checksums of [`ModelProvisioner`]; failures retry with backoff while
//! search keeps answering with text matching.
use crate::model_provision::{
    InstallSource, ModelProvisioner, PinnedModel, ProvisionError, ProvisionLimits, StageError,
};
use graphit_auth::{
    profile::{AiService, AuthDocument, ProfileLimits, ProviderKind},
    store::AuthStore,
};
use graphit_core::{
    artifact_store::SnapshotContext,
    config::{ConfigKey, ConfigSnapshot, ConfigStore},
    file_lock::Cancellation,
    project_paths::InstallationPaths,
};
use graphit_daemon::model_service::{ModelSettings, TaskKind};
use graphit_http::client::NetworkStreamError;
use serde_json::{Value, json};
use std::{
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

/// Whether the daemon downloads the local provider's models by itself. On by default in release
/// builds; development builds (and their tests) never download unless it is set.
pub const AUTO_DOWNLOAD: &str = "models.auto_download";
/// How long one attempt at the models may take.
const ATTEMPT: Duration = Duration::from_secs(6 * 60 * 60);
/// How long a stopping daemon waits for the cancelled download to remove its partial files.
/// Cancelling aborts the request at once, so this only bounds a download thread stuck in
/// something it cannot abort; the daemon stops without it.
const STOP_JOIN: Duration = Duration::from_secs(2);

pub fn enabled(config: &ConfigSnapshot) -> io::Result<bool> {
    Ok(config
        .get::<bool>(&ConfigKey::new(AUTO_DOWNLOAD)?)?
        .unwrap_or(!cfg!(debug_assertions)))
}

/// The models the active provider runs on this machine, embedding first. None without an
/// active provider, or when it is a Broker.
pub fn wanted(document: &AuthDocument) -> Vec<PinnedModel> {
    let Ok((provider, _)) = document.active() else {
        return Vec::new();
    };
    let config = provider.config();
    if !matches!(config.kind, ProviderKind::Local { .. }) {
        return Vec::new();
    }
    let mut models = Vec::new();
    if matches!(config.embedding, AiService::Local(_)) {
        models.push(PinnedModel::EmbeddingGemma2);
    }
    if matches!(config.rerank, AiService::Local(_)) {
        models.push(PinnedModel::BgeRerankerV2M3);
    }
    models
}

fn task(model: PinnedModel) -> TaskKind {
    match model {
        PinnedModel::EmbeddingGemma2 => TaskKind::Embedding,
        PinnedModel::BgeRerankerV2M3 => TaskKind::Rerank,
    }
}

/// Which of `wanted` still need installing: those whose task has no selected model with its
/// files present. An explicitly empty `daemon.models` selection means no local models.
pub fn missing(
    installation: &InstallationPaths,
    wanted: &[PinnedModel],
) -> io::Result<Vec<PinnedModel>> {
    let settings: Option<ModelSettings> = ConfigStore::global(installation)?
        .load()?
        .get(&ConfigKey::new("daemon.models")?)?;
    Ok(wanted
        .iter()
        .copied()
        .filter(|model| match &settings {
            None => true,
            Some(settings) if settings.slots.is_empty() => false,
            Some(settings) => !settings
                .slots
                .iter()
                .any(|slot| slot.selection.task == task(*model) && slot.bundle.is_dir()),
        })
        .collect())
}

/// What the CLI tells after a command that may have made the local provider active: the models
/// the daemon downloads in the background. With no provider at all the daemon activates the
/// default local provider (both models) when it starts.
pub fn pending(installation: &InstallationPaths, config: &ConfigSnapshot) -> Vec<PinnedModel> {
    let pending = || -> io::Result<Vec<PinnedModel>> {
        if !enabled(config)? {
            return Ok(Vec::new());
        }
        let snapshot = AuthStore::new(installation.root().to_owned(), ProfileLimits::default())
            .and_then(|store| store.load())
            .map_err(io::Error::other)?;
        let document = snapshot.document();
        let wanted = if document.providers().is_empty() {
            vec![PinnedModel::EmbeddingGemma2, PinnedModel::BgeRerankerV2M3]
        } else {
            wanted(document)
        };
        missing(installation, &wanted)
    };
    pending().unwrap_or_default()
}

/// The CLI line for [`pending`] models, when there are any.
pub fn notice(models: &[PinnedModel]) -> Option<String> {
    if models.is_empty() {
        return None;
    }
    let bytes: u64 = models.iter().map(|model| model.bytes()).sum();
    let names = models
        .iter()
        .map(|model| model.id())
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!(
        "Downloading the local models in the background ({names}, {:.1} GB); search uses text \
         matching until they are ready. Watch it with `graphit models`.",
        bytes as f64 / 1e9
    ))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ModelState {
    Present,
    Pending,
    Downloading,
    Failed,
}
impl ModelState {
    fn name(self) -> &'static str {
        match self {
            Self::Present => "present",
            Self::Pending => "pending",
            Self::Downloading => "downloading",
            Self::Failed => "failed",
        }
    }
}
struct ModelProgress {
    model: PinnedModel,
    state: ModelState,
    received: Arc<AtomicU64>,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Downloading,
    Ready,
    Failed,
    Disabled,
}
struct Progress {
    state: State,
    models: Vec<ModelProgress>,
    attempts: u32,
    error: Option<Failure>,
    retry_at: Option<Instant>,
}

/// Why an attempt failed: a stable code for status and the error text.
#[derive(Clone, Debug)]
pub(crate) struct Failure {
    code: &'static str,
    message: String,
}
impl Failure {
    fn of(error: &ProvisionError<io::Error>) -> Self {
        let storage = |kind: io::ErrorKind| {
            if kind == io::ErrorKind::StorageFull {
                "disk_full"
            } else {
                "io"
            }
        };
        let code = match error {
            ProvisionError::Integrity
            | ProvisionError::Network(NetworkStreamError::Sink {
                source: StageError::Integrity,
                ..
            }) => "checksum_mismatch",
            ProvisionError::Io { kind, .. }
            | ProvisionError::Network(NetworkStreamError::Sink {
                source: StageError::Io { kind, .. },
                ..
            }) => storage(*kind),
            ProvisionError::Network(_) | ProvisionError::Redirect => "network",
            ProvisionError::Artifact(_) => "io",
            _ => "install_failed",
        };
        Self {
            code,
            message: error.to_string(),
        }
    }
}

/// The download as status reports it; nothing while the active provider runs no local model.
#[derive(Default)]
pub(crate) struct Status(Mutex<Option<Progress>>);
impl Status {
    fn update(&self, change: impl FnOnce(&mut Option<Progress>)) {
        change(&mut self.0.lock().unwrap_or_else(|e| e.into_inner()));
    }
    fn model(&self, model: PinnedModel, state: ModelState) -> Arc<AtomicU64> {
        let received = Arc::new(AtomicU64::new(0));
        self.update(|progress| {
            if let Some(entry) = progress
                .iter_mut()
                .flat_map(|progress| progress.models.iter_mut())
                .find(|entry| entry.model == model)
            {
                entry.state = state;
                entry.received = Arc::clone(&received);
            }
        });
        received
    }
    /// `graphit status`, `graphit index status`, `graphit models` and the web UI's Status.
    pub(crate) fn report(&self) -> Option<Value> {
        let guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let progress = guard.as_ref()?;
        let models = progress
            .models
            .iter()
            .map(|entry| {
                let total = entry.model.bytes();
                let received = match entry.state {
                    ModelState::Present => total,
                    _ => entry.received.load(Ordering::Relaxed).min(total),
                };
                json!({"model":entry.model.id(),"task":entry.model.task_name(),
                    "state":entry.state.name(),"received_bytes":received,"total_bytes":total})
            })
            .collect::<Vec<_>>();
        let total: u64 = models
            .iter()
            .filter_map(|m| m["total_bytes"].as_u64())
            .sum();
        let received: u64 = models
            .iter()
            .filter_map(|m| m["received_bytes"].as_u64())
            .sum();
        let mut report = json!({
            "state": match progress.state {
                State::Downloading => "downloading",
                State::Ready => "ready",
                State::Failed => "failed",
                State::Disabled => "disabled",
            },
            "models": models,
            "received_bytes": received,
            "total_bytes": total,
            "attempts": progress.attempts,
        });
        if let Some(error) = &progress.error {
            report["error"] = json!({"code":error.code,"message":error.message});
        }
        if let Some(at) = progress.retry_at {
            report["retry_in_seconds"] =
                json!(at.saturating_duration_since(Instant::now()).as_secs());
        }
        if progress.state == State::Disabled {
            report["hint"] = json!(format!(
                "automatic download is off ({AUTO_DOWNLOAD}); install with `graphit models install`"
            ));
        }
        Some(report)
    }
    pub(crate) fn downloading(&self) -> bool {
        matches!(
            self.0.lock().unwrap_or_else(|e| e.into_inner()).as_ref(),
            Some(Progress {
                state: State::Downloading | State::Failed,
                ..
            })
        )
    }
    fn set(
        &self,
        state: State,
        wanted: &[PinnedModel],
        missing: &[PinnedModel],
        attempts: u32,
        error: Option<Failure>,
        retry_at: Option<Instant>,
    ) {
        let models = wanted
            .iter()
            .map(|&model| ModelProgress {
                model,
                state: if !missing.contains(&model) {
                    ModelState::Present
                } else if error.is_some() {
                    ModelState::Failed
                } else {
                    ModelState::Pending
                },
                received: Arc::new(AtomicU64::new(0)),
            })
            .collect();
        self.update(|progress| {
            *progress = Some(Progress {
                state,
                models,
                attempts,
                error,
                retry_at,
            })
        });
    }
    fn clear(&self) {
        self.update(|progress| *progress = None);
    }
}

/// Retry delays after failed attempts: `first`, doubling up to `max`.
#[derive(Clone, Copy)]
pub(crate) struct Backoff {
    pub first: Duration,
    pub max: Duration,
}
impl Backoff {
    pub(crate) const PRODUCT: Self = Self {
        first: Duration::from_secs(30),
        max: Duration::from_secs(30 * 60),
    };
    fn delay(self, failures: u32) -> Duration {
        self.first
            .saturating_mul(1 << failures.saturating_sub(1).min(16))
            .min(self.max)
    }
}

enum Outcome {
    Installed,
    Changed,
    Stopped,
    Failed(Failure),
}

/// Downloads the active provider's local models in the daemon, following the auth store.
pub(crate) struct Downloader {
    pub installation: InstallationPaths,
    pub auth: Arc<graphit_daemon::auth_startup::DaemonAuth>,
    pub status: Arc<crate::index_control::IndexControl>,
    pub model_changes: Arc<tokio::sync::Notify>,
    pub enabled: bool,
    pub backoff: Backoff,
}
impl Downloader {
    fn store(&self) -> &AuthStore {
        self.auth.issuer().store()
    }
    fn wanted(&self) -> Vec<PinnedModel> {
        self.store()
            .load()
            .map(|snapshot| wanted(snapshot.document()))
            .unwrap_or_default()
    }
    fn status(&self) -> &Status {
        &self.status.local_models
    }

    /// Runs until `stop`: each time the auth store changes (and once at start), installs what
    /// the active provider runs locally and is missing, or cancels a download it no longer runs.
    pub(crate) async fn run(self, stop: CancellationToken) {
        let mut changes = self.store().subscribe();
        let mut failures = 0u32;
        loop {
            changes.borrow_and_update();
            let wanted = self.wanted();
            let retry = if wanted.is_empty() {
                self.status().clear();
                failures = 0;
                None
            } else {
                match missing(&self.installation, &wanted) {
                    Ok(missing) if missing.is_empty() => {
                        self.status()
                            .set(State::Ready, &wanted, &[], failures, None, None);
                        failures = 0;
                        None
                    }
                    Ok(missing) if !self.enabled => {
                        self.status()
                            .set(State::Disabled, &wanted, &missing, 0, None, None);
                        None
                    }
                    Ok(missing) => {
                        self.status().set(
                            State::Downloading,
                            &wanted,
                            &missing,
                            failures,
                            None,
                            None,
                        );
                        match self.download(&missing, &wanted, &mut changes, &stop).await {
                            Outcome::Stopped => return,
                            Outcome::Changed => continue,
                            Outcome::Installed => {
                                failures = 0;
                                continue;
                            }
                            Outcome::Failed(failure) => {
                                failures = failures.saturating_add(1);
                                let missing =
                                    self::missing(&self.installation, &wanted).unwrap_or(missing);
                                Some(self.failed(&wanted, &missing, failures, failure))
                            }
                        }
                    }
                    Err(error) => {
                        failures = failures.saturating_add(1);
                        let failure = Failure {
                            code: "configuration",
                            message: error.to_string(),
                        };
                        Some(self.failed(&wanted, &wanted, failures, failure))
                    }
                }
            };
            tokio::select! {
                () = stop.cancelled() => return,
                () = changed(&mut changes) => {}
                () = tokio::time::sleep(retry.unwrap_or_default()), if retry.is_some() => {}
            }
        }
    }

    fn failed(
        &self,
        wanted: &[PinnedModel],
        missing: &[PinnedModel],
        failures: u32,
        failure: Failure,
    ) -> Duration {
        let delay = self.backoff.delay(failures);
        eprintln!(
            "Graphit local model download failed ({}): {}; retrying in {}s",
            failure.code,
            failure.message,
            delay.as_secs()
        );
        self.status().set(
            State::Failed,
            wanted,
            missing,
            failures,
            Some(failure),
            Some(Instant::now() + delay),
        );
        delay
    }

    /// One attempt at `missing`, on its own thread; cancelled when the active provider stops
    /// running these models locally or the daemon stops. Returns once that thread is done, so
    /// a cancelled download has removed its partial files; a stopping daemon waits for it at
    /// most [`STOP_JOIN`].
    async fn download(
        &self,
        missing: &[PinnedModel],
        wanted: &[PinnedModel],
        changes: &mut tokio::sync::watch::Receiver<u64>,
        stop: &CancellationToken,
    ) -> Outcome {
        let cancel = Cancellation::default();
        let (send, mut done) = tokio::sync::oneshot::channel();
        let job = {
            let installation = self.installation.clone();
            let models = missing.to_vec();
            let status = Arc::clone(&self.status);
            let model_changes = Arc::clone(&self.model_changes);
            let cancel = cancel.clone();
            std::thread::Builder::new()
                .name("graphit-model-download".into())
                .spawn(move || {
                    let _ = send.send(install(
                        &installation,
                        &models,
                        &status.local_models,
                        &model_changes,
                        cancel,
                    ));
                })
        };
        if let Err(error) = job {
            return Outcome::Failed(Failure {
                code: "io",
                message: error.to_string(),
            });
        }
        loop {
            tokio::select! {
                result = &mut done => return match result {
                    Ok(Ok(())) => Outcome::Installed,
                    Ok(Err(failure)) => Outcome::Failed(failure),
                    Err(_) => Outcome::Failed(Failure { code: "io", message: "model download thread ended".into() }),
                },
                () = stop.cancelled() => {
                    cancel.cancel();
                    if tokio::time::timeout(STOP_JOIN, done).await.is_err() {
                        eprintln!(
                            "Graphit local model download did not stop within {}s; stopping without it",
                            STOP_JOIN.as_secs()
                        );
                    }
                    return Outcome::Stopped;
                }
                () = changed(changes) => {
                    if self.wanted() != wanted {
                        cancel.cancel();
                        let _ = done.await;
                        return Outcome::Changed;
                    }
                }
            }
        }
    }
}

/// The next change of the auth store; never, once it is gone.
async fn changed(changes: &mut tokio::sync::watch::Receiver<u64>) {
    if changes.changed().await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// Installs `models` one after the other from their pinned sources, verifying each checksum,
/// and selects them. Each installed model wakes `model_changes`: the model server starts and the
/// indexes re-embed without waiting for the next model. Blocking; `cancel` stops it and removes
/// the partial download.
fn install(
    installation: &InstallationPaths,
    models: &[PinnedModel],
    status: &Status,
    model_changes: &tokio::sync::Notify,
    cancel: Cancellation,
) -> Result<(), Failure> {
    let original = Arc::new(SnapshotContext::new(Instant::now() + ATTEMPT, cancel));
    let failure = |error: ProvisionError<io::Error>| Failure::of(&error);
    let limits = ProvisionLimits::product().map_err(|error| failure(error.into()))?;
    let producer =
        ModelProvisioner::capture(installation, Arc::clone(&original), limits).map_err(failure)?;
    on_own_runtime(|runtime| {
        for &model in models {
            let received = status.model(model, ModelState::Downloading);
            let mut gate = || original.check();
            runtime
                .block_on(producer.install_observed(
                    model,
                    InstallSource::Remote,
                    &mut gate,
                    Some(&received),
                ))
                .map_err(failure)?;
            status.model(model, ModelState::Present);
            model_changes.notify_one();
        }
        Ok(())
    })
}

/// Runs `attempt` on a runtime of its own that shuts down without waiting for its blocking
/// tasks. A cancelled request returns at once, but the name lookup it started (`getaddrinfo`
/// on a blocking thread) cannot be aborted: with DNS unreachable it stays blocked for tens of
/// seconds, and dropping the runtime would wait for it.
fn on_own_runtime<T>(
    attempt: impl FnOnce(&tokio::runtime::Runtime) -> Result<T, Failure>,
) -> Result<T, Failure> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| Failure::of(&error.into()))?;
    let result = attempt(&runtime);
    runtime.shutdown_background();
    result
}

#[cfg(all(test, target_os = "linux"))]
pub(crate) mod tests;
