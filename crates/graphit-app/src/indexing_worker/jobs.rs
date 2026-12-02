//! Running one leased job: heartbeats, the `probe`, `scan`, `index`, `retire` and `prune`
//! flows, completion.
use super::{
    BrokerError, Worker,
    git::GitError,
    index_run::StepError,
    wire::{CompleteRequest, HeartbeatRequest, LeasedJob, ProbeResult, ScanResult, ScannedBranch},
};
use graphit_core::file_lock::Cancellation;
use secrecy::SecretString;
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// How a job ended, before it is reported.
enum Outcome {
    Succeeded(Value),
    Superseded,
}
/// The redacted steps of a job, reported as its log tail.
#[derive(Default)]
struct Log(Mutex<Vec<String>>);
impl Log {
    fn line(&self, line: impl Into<String>) {
        if let Ok(mut lines) = self.0.lock() {
            lines.push(line.into());
        }
    }
    fn tail(&self) -> String {
        let text = self.0.lock().map(|l| l.join("\n")).unwrap_or_default();
        let max = 60 * 1024;
        if text.len() <= max {
            return text;
        }
        let mut start = text.len() - max;
        while !text.is_char_boundary(start) {
            start += 1;
        }
        text[start..].to_owned()
    }
}
impl From<GitError> for StepError {
    fn from(error: GitError) -> Self {
        Self {
            code: error.code,
            message: error.message,
        }
    }
}

impl Worker {
    /// Runs `job` under heartbeats and reports it. A lost lease stops the job without a
    /// report; the Broker requeues it. Returns the failure code, if any.
    pub(crate) async fn run_job(
        self: &Arc<Self>,
        job: LeasedJob,
        _shutdown: Cancellation,
    ) -> Option<String> {
        let lost = Cancellation::default();
        let interval = Duration::from_millis(job.job.lease_ttl_ms / 4).max(Duration::from_secs(2));
        let beats = {
            let worker = self.clone();
            let lost = lost.clone();
            let id = job.job.id.clone();
            let attempt = job.job.attempt;
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(interval).await;
                    let request = HeartbeatRequest {
                        worker_id: worker.id.clone(),
                        attempt,
                        progress: None,
                    };
                    match worker.broker.heartbeat(&id, &request).await {
                        Ok(_) => worker.healthy(),
                        Err(BrokerError::Lost(code)) => {
                            eprintln!("indexing worker: job {id} {code}; stopping it");
                            lost.cancel();
                            return;
                        }
                        Err(error) => eprintln!("indexing worker: heartbeat failed: {error}"),
                    }
                }
            })
        };
        let log = Log::default();
        log.line(format!(
            "{} job {} attempt {}",
            job.job.kind, job.job.id, job.job.attempt
        ));
        let outcome = tokio::select! {
            outcome = self.execute(&job, &log, &lost) => outcome,
            () = tokio::time::sleep(self.settings.job_timeout) => Err(StepError {
                code: "job_timeout",
                message: "the job exceeded indexing.job_timeout".into(),
            }),
        };
        beats.abort();
        if lost.is_cancelled() {
            return Some("lease_lost".into());
        }
        let (request, failure) = match outcome {
            Ok(Outcome::Succeeded(result)) => (
                self.completion(&job, "succeeded", None, &log, Some(result)),
                None,
            ),
            Ok(Outcome::Superseded) => {
                (self.completion(&job, "superseded", None, &log, None), None)
            }
            Err(error) => {
                log.line(format!("{}: {}", error.code, error.message));
                let failure = Some(error.code.to_owned());
                (
                    self.completion(&job, "failed", Some(&error), &log, None),
                    failure,
                )
            }
        };
        for attempt in 0..5 {
            match self.broker.complete(&job.job.id, &request).await {
                Ok(()) => break,
                Err(BrokerError::Transport(error)) if attempt < 4 => {
                    eprintln!("indexing worker: completion failed, retrying: {error}");
                    tokio::time::sleep(Duration::from_secs(2 << attempt)).await;
                }
                Err(error) => {
                    eprintln!("indexing worker: completion refused: {error}");
                    break;
                }
            }
        }
        failure
    }

    fn completion(
        &self,
        job: &LeasedJob,
        outcome: &str,
        error: Option<&StepError>,
        log: &Log,
        result: Option<Value>,
    ) -> CompleteRequest {
        CompleteRequest {
            worker_id: self.id.clone(),
            attempt: job.job.attempt,
            outcome: outcome.into(),
            error_code: error.map(|e| e.code.to_owned()),
            error_message: error.map(|e| e.message.chars().take(2000).collect()),
            log_tail: Some(log.tail()),
            result,
        }
    }

    async fn execute(
        &self,
        job: &LeasedJob,
        log: &Log,
        lost: &Cancellation,
    ) -> Result<Outcome, StepError> {
        super::git::validate_url(&job.repository.url, &self.settings.allowed_hosts).map_err(
            |code| StepError {
                code,
                message: "the repository URL is not an allowed SSH URL".into(),
            },
        )?;
        match job.job.kind.as_str() {
            "probe" => self.probe(job, log, lost).await,
            "scan" => self.scan(job, log, lost).await,
            "index" => self.index(job, log, lost).await,
            "retire" => self.catalog_job(job, log, lost, None).await,
            "prune" => {
                let keep = job.publication.as_ref().map_or(0, |p| p.retain);
                if keep == 0 {
                    return Err(StepError {
                        code: "invalid_lease",
                        message: "a prune job needs retain".into(),
                    });
                }
                self.catalog_job(job, log, lost, Some(keep)).await
            }
            _ => Err(StepError {
                code: "unsupported_kind",
                message: format!("this worker does not run {} jobs", job.job.kind),
            }),
        }
    }

    async fn probe(
        &self,
        job: &LeasedJob,
        log: &Log,
        cancel: &Cancellation,
    ) -> Result<Outcome, StepError> {
        let repo = self.cache.lock(&job.repository.id).await?;
        repo.prepare(&job.repository.url, cancel).await?;
        let default = repo.default_branch(cancel).await?;
        log.line(format!("default branch: {default:?}"));
        let mut marker = None;
        if let Some(branch) = &default {
            repo.fetch(Some(branch), cancel).await?;
            let heads = repo.heads(cancel).await?;
            if let Some((_, sha)) = heads.iter().find(|(name, _)| name == branch) {
                marker = repo.marker(sha, cancel).await?;
            }
        }
        log.line(format!(
            "marker: {}",
            marker.as_ref().map_or("none", |m| m.id.as_str())
        ));
        let result = ProbeResult {
            default_branch: default,
            marker,
        };
        Ok(Outcome::Succeeded(json!(result)))
    }

    async fn scan(
        &self,
        job: &LeasedJob,
        log: &Log,
        cancel: &Cancellation,
    ) -> Result<Outcome, StepError> {
        let repo = self.cache.lock(&job.repository.id).await?;
        repo.prepare(&job.repository.url, cancel).await?;
        if let Err(error) = repo.fetch(None, cancel).await {
            // A broken clone is disposable: clone again once.
            if error.code != "git_failed" {
                return Err(error.into());
            }
            log.line("fetch failed; recloning");
            repo.discard();
            repo.prepare(&job.repository.url, cancel).await?;
            repo.fetch(None, cancel).await?;
        }
        let default = repo.default_branch(cancel).await?;
        let mut branches = Vec::new();
        for (name, sha) in repo.heads(cancel).await? {
            let marker = repo.marker(&sha, cancel).await?;
            branches.push(ScannedBranch { name, sha, marker });
        }
        log.line(format!("{} branches", branches.len()));
        drop(repo);
        if let Err(error) = self.cache.evict(&job.repository.id) {
            log.line(format!("eviction failed: {error}"));
        }
        Ok(Outcome::Succeeded(json!(ScanResult {
            default_branch: default,
            branches,
        })))
    }

    async fn index(
        &self,
        job: &LeasedJob,
        log: &Log,
        cancel: &Cancellation,
    ) -> Result<Outcome, StepError> {
        let invalid = |what: &str| StepError {
            code: "invalid_lease",
            message: format!("an index job needs {what}"),
        };
        let branch = job.branch.as_deref().ok_or_else(|| invalid("a branch"))?;
        let commit = job.commit.as_deref().ok_or_else(|| invalid("a commit"))?;
        let project = job.project.as_ref().ok_or_else(|| invalid("a project"))?;
        let token = SecretString::from(job.token.clone().ok_or_else(|| invalid("a token"))?);
        let job_dir = self.settings.work_dir.join("jobs").join(&job.job.id);
        let src = job_dir.join("src");
        let state = job_dir.join("state");
        {
            let repo = self.cache.lock(&job.repository.id).await?;
            repo.prepare(&job.repository.url, cancel).await?;
            repo.fetch(Some(branch), cancel).await?;
            let head = repo
                .heads(cancel)
                .await?
                .into_iter()
                .find(|(name, _)| name == branch)
                .map(|(_, sha)| sha);
            if head.as_deref() != Some(commit) {
                log.line(format!("{branch} moved to {head:?}; superseded"));
                return Ok(Outcome::Superseded);
            }
            let status = match repo.marker(commit, cancel).await? {
                None => Some("no_marker"),
                Some(marker) if marker.ephemeral => Some("ephemeral"),
                Some(marker) if marker.id != project.id => Some("project_mismatch"),
                Some(_) => None,
            };
            if let Some(status) = status {
                log.line(format!("branch status {status}; nothing to index"));
                return Ok(Outcome::Succeeded(json!({"branch_status": status})));
            }
            let _ = std::fs::remove_dir_all(&job_dir);
            std::fs::create_dir_all(&job_dir).map_err(|e| StepError {
                code: "job_setup_failed",
                message: e.to_string(),
            })?;
            if let Err(error) = repo.checkout(&src, branch, commit, cancel).await {
                let _ = std::fs::remove_dir_all(&job_dir);
                return Err(error.into());
            }
        }
        // The job honours only the project settings on the safe list.
        if let Err(error) = super::index_run::sanitize_project(&src) {
            let _ = std::fs::remove_dir_all(&job_dir);
            return Err(StepError {
                code: "marker_invalid",
                message: error.to_string(),
            });
        }
        let allow_loopback = super::broker::valid_endpoint(self.broker.endpoint())
            && self.broker.endpoint().starts_with("http://");
        let result = async {
            self.prepare_installation(&state, job, &token, allow_loopback)?;
            log.line(format!("indexing {branch} at {commit}"));
            let daemon = self.start_daemon(&job_dir, &state, &src)?;
            let outcome = async {
                let deadline = Instant::now() + self.settings.job_timeout;
                let publication = job
                    .publication
                    .as_ref()
                    .ok_or_else(|| invalid("a publication"))?;
                // The pointer never moves backwards: change it only for the branch's head.
                let moved = async {
                    let repo = self.cache.lock(&job.repository.id).await?;
                    let head = repo.remote_head(branch, cancel).await?;
                    Ok::<_, StepError>((head.as_deref() != Some(commit)).then_some(head))
                };
                // A branch reset to a snapshot the catalog still holds only moves `latest`.
                self.wait_ready(&daemon, deadline, cancel).await?;
                if let Some(head) = moved.await? {
                    log.line(format!("{branch} moved to {head:?}; superseded"));
                    return Ok(Outcome::Superseded);
                }
                let mut publications = Vec::new();
                let mut missing = Vec::new();
                for kind in ["knowledge", "ast"] {
                    if self.set_latest(&daemon, job, kind, cancel).await? {
                        log.line(format!(
                            "{kind}: latest moved to existing {}",
                            publication.version
                        ));
                        publications.push(json!({"type":kind,"id":publication.artifact_id,
                            "version":publication.version,"status":"latest"}));
                    } else {
                        missing.push(kind);
                    }
                }
                let mut embeddings = "none";
                if !missing.is_empty() {
                    embeddings = self.wait_indexed(&daemon, deadline, cancel).await?;
                    log.line(format!("indexed; embeddings: {embeddings}"));
                    let head = {
                        let repo = self.cache.lock(&job.repository.id).await?;
                        repo.remote_head(branch, cancel).await?
                    };
                    if head.as_deref() != Some(commit) {
                        log.line(format!(
                            "{branch} moved to {head:?} while indexing; superseded"
                        ));
                        return Ok(Outcome::Superseded);
                    }
                    publications.extend(self.publish(&daemon, job, &missing, cancel).await?);
                    log.line(format!(
                        "published {} at {}",
                        publication.artifact_id, publication.version
                    ));
                }
                // Retention: keep `retain` snapshots plus `latest`; a failure becomes a prune job.
                let mut unpublished = Vec::new();
                let mut prune_error = None;
                for kind in ["knowledge", "ast"] {
                    match self
                        .unpublish(&daemon, job, kind, Some(publication.retain), cancel)
                        .await
                    {
                        Ok(versions) => unpublished.extend(
                            versions
                                .into_iter()
                                .map(|version| json!({"type":kind,"version":version})),
                        ),
                        Err(error) => {
                            log.line(format!("retention failed: {}", error.message));
                            prune_error = Some(error.code.to_owned());
                        }
                    }
                }
                Ok(Outcome::Succeeded(json!({
                    "branch_status": "indexed",
                    "embeddings": embeddings,
                    "publications": publications,
                    "unpublished": unpublished,
                    "prune_error": prune_error,
                })))
            }
            .await;
            daemon.stop().await;
            outcome
        }
        .await;
        if result.is_err()
            && let Ok(log_text) = std::fs::read_to_string(job_dir.join("daemon.log"))
        {
            let tail: String = log_text
                .lines()
                .rev()
                .take(40)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join("\n");
            log.line(super::git::redact(&tail));
        }
        let _ = std::fs::remove_dir_all(&job_dir);
        result
    }

    /// `retire` (`keep` is `None`: every version of both artifacts) and `prune` (all but the
    /// newest `keep` and `latest`). Only the catalogue changes; payloads stay in storage.
    async fn catalog_job(
        &self,
        job: &LeasedJob,
        log: &Log,
        cancel: &Cancellation,
        keep: Option<u32>,
    ) -> Result<Outcome, StepError> {
        let invalid = |what: &str| StepError {
            code: "invalid_lease",
            message: format!("a {} job needs {what}", job.job.kind),
        };
        let publication = job
            .publication
            .as_ref()
            .ok_or_else(|| invalid("a publication"))?;
        job.project.as_ref().ok_or_else(|| invalid("a project"))?;
        let token = SecretString::from(job.token.clone().ok_or_else(|| invalid("a token"))?);
        let job_dir = self.settings.work_dir.join("jobs").join(&job.job.id);
        let src = job_dir.join("src");
        let state = job_dir.join("state");
        let _ = std::fs::remove_dir_all(&job_dir);
        std::fs::create_dir_all(&src).map_err(|e| StepError {
            code: "job_setup_failed",
            message: e.to_string(),
        })?;
        let allow_loopback = super::broker::valid_endpoint(self.broker.endpoint())
            && self.broker.endpoint().starts_with("http://");
        let result = async {
            self.prepare_installation(&state, job, &token, allow_loopback)?;
            let daemon = self.start_daemon(&job_dir, &state, &src)?;
            let outcome = async {
                let deadline = Instant::now() + self.settings.job_timeout;
                self.wait_ready(&daemon, deadline, cancel).await?;
                let mut unpublished = Vec::new();
                for kind in ["knowledge", "ast"] {
                    let versions = self.unpublish(&daemon, job, kind, keep, cancel).await?;
                    log.line(format!(
                        "{kind} {}: unpublished {versions:?}",
                        publication.artifact_id
                    ));
                    unpublished.extend(
                        versions
                            .into_iter()
                            .map(|version| json!({"type":kind,"version":version})),
                    );
                }
                Ok(Outcome::Succeeded(json!({ "unpublished": unpublished })))
            }
            .await;
            daemon.stop().await;
            outcome
        }
        .await;
        let _ = std::fs::remove_dir_all(&job_dir);
        result
    }
}
