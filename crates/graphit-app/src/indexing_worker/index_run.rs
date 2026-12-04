//! An `index` job runs the daemon's own pipeline on a checkout of the job's commit.
//!
//! The job gets its own installation (`jobs/<id>/state`), so nothing it builds reaches the
//! worker's inventory, UI or Now. That installation is connected to the Broker exactly like
//! a Broker-connected server: the Broker is its one provider, signed in with the job token
//! through the service sign-in (`graphit login --service-credential-file`), so embeddings,
//! rerank and storage go through the Broker as the bot. The job
//! daemon (`graphit daemon foreground` on a checkout with the branch checked out, so the branch
//! is the project version) indexes AST
//! and Knowledge, embeds through the Broker when it serves embeddings, and publishes with
//! the daemon's own native publication. It indexes like the client on a developer's machine:
//! it honours the project's settings (AST, Knowledge and SCIP included, [`sanitize_project`]
//! drops only what a throwaway checkout has no use for). The worker's local SCIP commands
//! (`ast.scip.<family>.command`) go into the job installation, so those families run without
//! Docker; when the worker's Docker answers, `docker` joins its `PATH` beside `git` and
//! `graphit`, so the daemon runs the Graphit SCIP images (or the images the project
//! configures) for the other families. Either way SCIP comes first and the native AST is the
//! fallback.
use super::{Worker, wire::LeasedJob};
use graphit_core::{
    config::{ConfigKey, ConfigSnapshot, ConfigStore},
    file_io::SnapshotContext,
    file_lock::Cancellation,
    project_paths::InstallationPaths,
};
use secrecy::SecretString;
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const PROVIDER: &str = "broker";
/// The job daemon's output goes to its log; it gets 10 s to stop before it is killed.
const DAEMON_LIMITS: graphit_process::Limits = graphit_process::Limits {
    stdin_bytes: 0,
    stdout_bytes: 1 << 30,
    stderr_bytes: 1 << 30,
    termination_grace: Duration::from_secs(10),
    cleanup: Duration::from_secs(20),
};
const PROFILE: &str = "indexer";

/// Whether a job drops the project setting `key`. A job honours the project's settings like
/// the client does, except the job installation's own plumbing, which a throwaway checkout
/// must not change: which modules beyond AST, Knowledge and embeddings run (the job is an
/// indexer that publishes to the Hub, with no Task, Memory, agents, hooks, sync or Dream),
/// the agent and MCP listener, the Broker connection, and the daemon and worker settings
/// (a job daemon is never a worker and starts no local model servers).
/// Local SCIP commands are dropped too: a project cannot hold them, and the worker supplies
/// its own.
pub(crate) fn job_drops(key: &str) -> bool {
    // A local SCIP command is the worker's executable, never the repository's.
    if ConfigKey::new(key).is_ok_and(|key| key.is_scip_command()) {
        return true;
    }
    match key.split_once('.') {
        Some(("modules", module)) => !matches!(module, "ast" | "knowledge" | "embedding"),
        Some(("agents" | "ai" | "mcp" | "broker" | "daemon" | "indexing", _)) => true,
        _ => key == "agent",
    }
}

/// Rewrites the checkout's `.graphit/project.json` without the settings [`job_drops`] and
/// without `githooks`: a job checkout never commits, so its hooks are never installed.
pub(crate) fn sanitize_project(src: &Path) -> io::Result<()> {
    let path = src.join(".graphit").join("project.json");
    let mut document: serde_json::Map<String, Value> =
        serde_json::from_slice(&std::fs::read(&path)?).map_err(io::Error::other)?;
    document.remove("githooks");
    if let Some(Value::Object(settings)) = document.get_mut("settings") {
        settings.retain(|key, _| !job_drops(key));
    }
    // Replace the file rather than write through it: the checkout could make it a link.
    std::fs::remove_file(&path)?;
    std::fs::write(
        &path,
        serde_json::to_vec(&document).map_err(io::Error::other)?,
    )
}

/// A failed step, with the Broker error code to report.
#[derive(Debug)]
pub(crate) struct StepError {
    pub code: &'static str,
    pub message: String,
}
fn step(code: &'static str) -> impl Fn(io::Error) -> StepError {
    move |error| StepError {
        code,
        message: error.to_string(),
    }
}

/// The job daemon: dropped or stopped, its process tree is terminated.
pub(crate) struct JobDaemon {
    stop: Cancellation,
    task: tokio::task::JoinHandle<()>,
    state: PathBuf,
    src: PathBuf,
}

impl Worker {
    /// The job installation: configuration, the Broker as its one provider and a sign-in with
    /// the job token (the same service sign-in a server uses with its `gb_sc_` credential).
    pub(crate) async fn prepare_installation(
        &self,
        state: &Path,
        job: &LeasedJob,
        token: &SecretString,
        allow_loopback_http: bool,
    ) -> Result<InstallationPaths, StepError> {
        let publication = job.publication.as_ref().ok_or(StepError {
            code: "invalid_lease",
            message: "an index job needs a publication".into(),
        })?;
        std::fs::create_dir_all(state.join("home")).map_err(step("job_setup_failed"))?;
        let brand = graphit_core::brand::Brand::default();
        let installation = InstallationPaths::resolve(brand.clone(), state, None, Some(state))
            .map_err(step("job_setup_failed"))?;
        let cancel = Cancellation::default();
        let store = ConfigStore::global(&installation).map_err(step("job_setup_failed"))?;
        let mut settings: Vec<(&str, Value)> = vec![
            ("agent", json!("codex")),
            ("mcp.host", json!("127.0.0.1")),
            ("mcp.port", json!(0)),
            ("modules.task", json!(false)),
            ("modules.memory", json!(false)),
            ("modules.agent", json!(false)),
            ("modules.hooks", json!(false)),
            ("modules.sync", json!(false)),
            ("modules.dream", json!(false)),
            // Index for the Broker without appearing in its inventory or Now.
            ("broker.presence", json!(false)),
        ];
        if allow_loopback_http {
            settings.push(("broker.allow_loopback_http", json!(true)));
        }
        let mut settings: Vec<(ConfigKey, Value)> = settings
            .into_iter()
            .map(|(name, value)| Ok((ConfigKey::new(name)?, value)))
            .collect::<io::Result<_>>()
            .map_err(step("job_setup_failed"))?;
        // The worker's local SCIP commands: the job daemon runs them instead of the images.
        settings.extend(
            self.settings
                .scip_commands
                .iter()
                .map(|(key, command)| (key.clone(), json!(command))),
        );
        for (key, value) in settings {
            store
                .set(key, value, Duration::from_secs(10), &cancel)
                .map_err(step("job_setup_failed"))?;
        }
        let endpoint = publication.provider_endpoint.clone();
        let token = token.clone();
        let signed_in = installation.clone();
        // The sign-in calls the Broker and runs its own runtime: off the async workers.
        tokio::task::spawn_blocking(move || job_sign_in(&signed_in, &endpoint, token))
            .await
            .map_err(|e| step("job_setup_failed")(io::Error::other(e)))??;
        Ok(installation)
    }

    /// The worker's `docker` and its server version, when the Docker daemon answers.
    pub(crate) async fn docker(&self) -> Option<(PathBuf, String)> {
        let docker = self.docker.clone()?;
        let mut command = tokio::process::Command::new(&docker);
        command
            .env_clear()
            .envs(self.docker_environment())
            .env("PATH", &self.cache.git().path)
            .env("HOME", &self.home)
            .args(["version", "--format", "{{.Server.Version}}"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        let output = tokio::time::timeout(Duration::from_secs(20), command.output())
            .await
            .ok()?
            .ok()
            .filter(|output| output.status.success())?;
        let version = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        (!version.is_empty()).then_some((docker, version))
    }

    /// The worker's `DOCKER_*` variables, for `docker` in the job daemon: its daemon
    /// (`DOCKER_HOST`), and its configuration with registry credentials (`DOCKER_CONFIG`,
    /// else the worker's `~/.docker`, since a job has its own `HOME`).
    fn docker_environment(&self) -> Vec<(OsString, OsString)> {
        let mut env: Vec<(OsString, OsString)> = self
            .environment
            .iter()
            .filter(|(k, _)| k.to_str().is_some_and(|k| k.starts_with("DOCKER_")))
            .cloned()
            .collect();
        let config = self.home.join(".docker");
        if !env.iter().any(|(k, _)| k == "DOCKER_CONFIG") && config.is_dir() {
            env.push(("DOCKER_CONFIG".into(), config.into_os_string()));
        }
        env
    }

    /// A `PATH` directory with only `git` and `graphit` (and the model server beside it), and
    /// `docker` when the worker's Docker answers.
    pub(crate) fn job_path(&self, job_dir: &Path, docker: Option<&Path>) -> io::Result<PathBuf> {
        let bin = job_dir.join("bin");
        std::fs::create_dir_all(&bin)?;
        let link = |target: &Path, name: &str| -> io::Result<()> {
            #[cfg(unix)]
            std::os::unix::fs::symlink(target, bin.join(name))?;
            #[cfg(not(unix))]
            std::fs::copy(target, bin.join(name)).map(drop)?;
            Ok(())
        };
        link(&self.cache.git().git, "git")?;
        link(&self.graphit, "graphit")?;
        if let Some(docker) = docker {
            link(docker, "docker")?;
        }
        if let Some(dir) = self.graphit.parent() {
            let server = dir.join("graphit-model-server");
            if server.is_file() {
                link(&server, "graphit-model-server")?;
            }
        }
        Ok(bin)
    }

    pub(crate) fn job_environment(
        &self,
        state: &Path,
        bin: &Path,
        docker: bool,
    ) -> Vec<(OsString, OsString)> {
        let mut env: Vec<(OsString, OsString)> = vec![
            ("HOME".into(), state.join("home").into_os_string()),
            ("PATH".into(), bin.as_os_str().to_owned()),
            ("LC_ALL".into(), "C.UTF-8".into()),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
            ("GIT_TERMINAL_PROMPT".into(), "0".into()),
        ];
        // Keep the user's session bus away from job daemons.
        for name in ["DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR", "TMPDIR"] {
            if let Some((_, value)) = self.environment.iter().find(|(k, _)| k == name) {
                env.push((name.into(), value.clone()));
            }
        }
        // The operator's AST settings reach the job as they reach a client daemon: SCIP image
        // mirror and tag (`GRAPHIT_AST__SCIP__…`) and pull policy (`GRAPHIT_AST_SCIP_PULL_POLICY`).
        let ast = graphit_core::brand::Brand::default()
            .environment_variable("AST")
            .unwrap_or_default();
        env.extend(
            self.environment
                .iter()
                .filter(|(k, _)| {
                    k.to_str().is_some_and(|k| {
                        k.strip_prefix(ast.as_str())
                            .is_some_and(|rest| rest.starts_with('_'))
                    })
                })
                .cloned(),
        );
        if docker {
            env.extend(self.docker_environment());
        }
        env
    }

    /// Runs `graphit` against the job installation and returns its JSON output.
    async fn graphit(
        &self,
        daemon: &JobDaemon,
        args: &[&str],
        timeout: Duration,
        cancel: &Cancellation,
    ) -> Result<Value, StepError> {
        let bin = daemon.state.parent().unwrap_or(&daemon.state).join("bin");
        let mut argv: Vec<OsString> = vec![
            "--non-interactive".into(),
            "--json".into(),
            "--global-dir".into(),
            daemon.state.clone().into_os_string(),
        ];
        argv.extend(args.iter().map(OsString::from));
        let request = graphit_process::Request {
            program: self.graphit.clone(),
            args: argv,
            cwd: daemon.src.clone(),
            environment: self.job_environment(&daemon.state, &bin, false),
            stdin: None,
            limits: graphit_process::Limits {
                stdin_bytes: 0,
                stdout_bytes: 16 << 20,
                stderr_bytes: 1 << 20,
                termination_grace: Duration::from_secs(2),
                cleanup: Duration::from_secs(5),
            },
        };
        let original = SnapshotContext::new(Instant::now() + timeout, cancel.clone());
        let outcome = graphit_process::run(
            request,
            graphit_process::Retention::Full,
            &mut graphit_process::IgnoreChunks,
            &original,
        )
        .await
        .map_err(|f| StepError {
            code: "job_daemon_failed",
            message: format!("{:?}", f.reason),
        })?;
        let transcript = outcome.transcript.unwrap_or_default();
        let parsed = serde_json::from_slice::<Value>(transcript.stdout()).ok();
        match (outcome.status.success(), parsed) {
            (true, Some(value)) => Ok(value),
            (_, parsed) => Err(StepError {
                code: "job_daemon_failed",
                message: format!(
                    "graphit {} failed: {}{}",
                    args.first().copied().unwrap_or_default(),
                    parsed.map(|v| v.to_string()).unwrap_or_default(),
                    super::git::redact(&String::from_utf8_lossy(transcript.stderr()))
                ),
            }),
        }
    }

    /// Starts the job daemon on the checkout; its branch is the project version.
    pub(crate) fn start_daemon(
        &self,
        job_dir: &Path,
        state: &Path,
        src: &Path,
        docker: Option<&Path>,
    ) -> Result<JobDaemon, StepError> {
        let bin = self
            .job_path(job_dir, docker)
            .map_err(step("job_setup_failed"))?;
        let log =
            std::fs::File::create(job_dir.join("daemon.log")).map_err(step("job_setup_failed"))?;
        let request = graphit_process::Request {
            program: self.graphit.clone(),
            args: [
                "--non-interactive",
                "--global-dir",
                &state.to_string_lossy(),
                "daemon",
                "foreground",
            ]
            .into_iter()
            .map(OsString::from)
            .collect(),
            cwd: src.to_owned(),
            environment: self.job_environment(state, &bin, docker.is_some()),
            stdin: None,
            limits: DAEMON_LIMITS,
        };
        let stop = Cancellation::default();
        let original = SnapshotContext::service(stop.clone());
        let task = tokio::spawn(async move {
            let mut sink = LogSink(log);
            let ran = graphit_process::run(
                request,
                graphit_process::Retention::None,
                &mut sink,
                &original,
            )
            .await;
            // The log says why a daemon that was not stopped ended.
            let ended = match ran {
                Ok(outcome) => format!("\njob daemon exited: {}\n", outcome.status),
                Err(failure) => format!("\njob daemon failed: {:?}\n", failure.reason),
            };
            use std::io::Write;
            let _ = sink.0.write_all(ended.as_bytes());
        });
        Ok(JobDaemon {
            stop,
            task,
            state: state.to_owned(),
            src: src.to_owned(),
        })
    }

    /// Waits until the job daemon has indexed AST and Knowledge and finished embedding.
    /// Returns `vectors` when Knowledge was embedded and `none` when no embeddings service
    /// was available (as a normal daemon would, the snapshot is then lexical only).
    pub(crate) async fn wait_indexed(
        &self,
        daemon: &JobDaemon,
        deadline: Instant,
        cancel: &Cancellation,
    ) -> Result<&'static str, StepError> {
        let mut last = Value::Null;
        while Instant::now() < deadline {
            if cancel.is_cancelled() {
                return Err(StepError {
                    code: "cancelled",
                    message: "the job was cancelled".into(),
                });
            }
            if daemon.task.is_finished() {
                return Err(StepError {
                    code: "job_daemon_failed",
                    message: "the job daemon exited; see its log".into(),
                });
            }
            // An error means the daemon is still starting.
            if let Ok(status) = self
                .graphit(
                    daemon,
                    &["index", "status"],
                    Duration::from_secs(30),
                    cancel,
                )
                .await
            {
                if let Some(result) = indexed(&status)? {
                    return Ok(result);
                }
                last = status;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        Err(StepError {
            code: "index_timeout",
            message: format!("indexing did not finish: {last}"),
        })
    }

    /// Waits until the job daemon answers its control channel.
    pub(crate) async fn wait_ready(
        &self,
        daemon: &JobDaemon,
        deadline: Instant,
        cancel: &Cancellation,
    ) -> Result<(), StepError> {
        while Instant::now() < deadline {
            if cancel.is_cancelled() {
                return Err(StepError {
                    code: "cancelled",
                    message: "the job was cancelled".into(),
                });
            }
            if daemon.task.is_finished() {
                return Err(StepError {
                    code: "job_daemon_failed",
                    message: "the job daemon exited; see its log".into(),
                });
            }
            if let Ok(status) = self
                .graphit(
                    daemon,
                    &["daemon", "status"],
                    Duration::from_secs(30),
                    cancel,
                )
                .await
                && status["state"] == "running"
            {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        Err(StepError {
            code: "index_timeout",
            message: "the job daemon did not start".into(),
        })
    }

    /// The `--provider/--producer/--kind/--id` arguments of a catalog edit of `kind` on
    /// artifact `id`.
    fn catalog_args<'a>(
        job: &'a LeasedJob,
        kind: &'a str,
        id: &'a str,
    ) -> Result<Vec<&'a str>, StepError> {
        let project = job.project.as_ref().ok_or(StepError {
            code: "invalid_lease",
            message: "the job needs a project".into(),
        })?;
        Ok(vec![
            "--provider",
            PROVIDER,
            "--producer",
            &project.id,
            "--kind",
            kind,
            "--id",
            id,
        ])
    }

    /// Points `kind`'s `latest` at the job's version when the catalog already holds it.
    /// `false` when it does not (or there is no catalog yet): the snapshot must be built.
    pub(crate) async fn set_latest(
        &self,
        daemon: &JobDaemon,
        job: &LeasedJob,
        kind: &str,
        cancel: &Cancellation,
    ) -> Result<bool, StepError> {
        let version = job
            .publication
            .as_ref()
            .map(|p| p.version.as_str())
            .unwrap_or_default();
        let id = job
            .publication
            .as_ref()
            .map(|p| p.artifact_id.as_str())
            .unwrap_or_default();
        let mut args = vec!["hub", "set-latest"];
        args.extend(Self::catalog_args(job, kind, id)?);
        args.extend(["--version", version]);
        match self
            .graphit(daemon, &args, Duration::from_secs(300), cancel)
            .await
        {
            Ok(_) => Ok(true),
            Err(error) if error.message.contains("remote_catalog_not_found") => Ok(false),
            Err(error) => Err(StepError {
                code: "publish_failed",
                message: error.message,
            }),
        }
    }

    /// Unpublishes every version of `kind` of artifact `id` (`keep` is `None`) or all but
    /// the newest `keep` and `latest`; returns the versions taken out. A missing catalog has
    /// nothing to take.
    pub(crate) async fn unpublish(
        &self,
        daemon: &JobDaemon,
        job: &LeasedJob,
        (kind, id): (&str, &str),
        keep: Option<u32>,
        cancel: &Cancellation,
    ) -> Result<Vec<String>, StepError> {
        let keep = keep.map(|keep| keep.to_string());
        let mut args = vec!["hub", "unpublish"];
        args.extend(Self::catalog_args(job, kind, id)?);
        match &keep {
            Some(keep) => args.extend(["--retain", keep.as_str()]),
            None => args.push("--all-versions"),
        }
        match self
            .graphit(daemon, &args, Duration::from_secs(300), cancel)
            .await
        {
            Ok(receipt) => Ok(receipt["retraction"]["targeted_versions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()),
            Err(error) if error.message.contains("remote_catalog_not_found") => Ok(Vec::new()),
            Err(error) => Err(StepError {
                code: "unpublish_failed",
                message: error.message,
            }),
        }
    }

    /// Points `alias` (`branch/default`) of `kind` at the branch's snapshot `version`: the
    /// snapshot's objects are copied there inside the Hub's storage, and `latest` moves.
    pub(crate) async fn alias(
        &self,
        daemon: &JobDaemon,
        job: &LeasedJob,
        kind: &str,
        alias: &str,
        cancel: &Cancellation,
    ) -> Result<Value, StepError> {
        let publication = job.publication.as_ref().ok_or(StepError {
            code: "invalid_lease",
            message: "the job needs a publication".into(),
        })?;
        let mut args = vec!["hub", "alias"];
        args.extend(Self::catalog_args(job, kind, &publication.artifact_id)?);
        args.extend(["--version", &publication.version, "--alias", alias]);
        self.graphit(daemon, &args, Duration::from_secs(900), cancel)
            .await
            .map_err(|e| StepError {
                code: "publish_failed",
                message: e.message,
            })
    }

    /// Deletes the payloads of `versions` of `kind` of artifact `id`, except those its
    /// catalogue lists; returns the purged and the kept versions.
    pub(crate) async fn purge(
        &self,
        daemon: &JobDaemon,
        job: &LeasedJob,
        (kind, id): (&str, &str),
        versions: &[&str],
        cancel: &Cancellation,
    ) -> Result<(Vec<String>, Vec<String>), StepError> {
        let mut args = vec!["hub", "purge"];
        args.extend(Self::catalog_args(job, kind, id)?);
        for version in versions {
            args.extend(["--version", version]);
        }
        let receipt = self
            .graphit(daemon, &args, Duration::from_secs(900), cancel)
            .await
            .map_err(|e| StepError {
                code: "purge_failed",
                message: e.message,
            })?;
        let list = |key: &str| -> Vec<String> {
            receipt["purge"][key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        };
        Ok((list("purged_versions"), list("kept_versions")))
    }

    /// Publishes `kinds` (Knowledge before AST) as `artifact_id` at `version`; returns each
    /// receipt. Only the default branch writes the Hub project's metadata (its name).
    pub(crate) async fn publish(
        &self,
        daemon: &JobDaemon,
        job: &LeasedJob,
        kinds: &[&str],
        cancel: &Cancellation,
    ) -> Result<Vec<Value>, StepError> {
        let publication = job.publication.as_ref().ok_or(StepError {
            code: "invalid_lease",
            message: "an index job needs a publication".into(),
        })?;
        let default_branch = job.project.as_ref().is_some_and(|p| p.is_default_branch);
        let src = daemon.src.to_string_lossy().into_owned();
        let mut receipts = Vec::new();
        for kind in kinds.iter().copied() {
            let mut args = vec![
                "hub",
                "publish-native",
                "--kind",
                kind,
                "--provider",
                PROVIDER,
                "--id",
                &publication.artifact_id,
                "--version",
                &publication.version,
                "--name",
                &publication.name,
                "--description",
                &publication.description,
                "--author",
                &publication.author,
                "--project-dir",
                &src,
            ];
            for tag in &publication.tags {
                args.push("--tag");
                args.push(tag);
            }
            if !default_branch {
                args.push("--skip-project-metadata");
            }
            let receipt = self
                .graphit(daemon, &args, Duration::from_secs(900), cancel)
                .await
                .map_err(|e| StepError {
                    code: "publish_failed",
                    message: e.message,
                })?;
            receipts.push(json!({
                "type": kind,
                "id": publication.artifact_id,
                "version": publication.version,
                "sha256": find(&receipt, "root_sha256").or_else(|| find(&receipt, "sha256")),
                "status": "published",
            }));
        }
        Ok(receipts)
    }
}

/// Makes the job installation's one provider the Broker at `endpoint` and signs it in with
/// the job token, checked by the Broker's `GET /v1/identity` as the bot's service identity.
fn job_sign_in(
    installation: &InstallationPaths,
    endpoint: &str,
    token: SecretString,
) -> Result<(), StepError> {
    let brand = installation.brand().clone();
    let cancel = Cancellation::default();
    let config = ConfigSnapshot::new(
        &brand,
        [
            graphit_hub::policy::HubResourcePolicy::distribution_defaults(&brand)
                .map_err(step("job_setup_failed"))?,
        ],
    )
    .map_err(step("job_setup_failed"))?;
    let policy = graphit_hub::policy::HubResourcePolicy::resolve(&config)
        .map_err(|e| step("job_setup_failed")(io::Error::other(e)))?;
    let original = policy
        .request_context(Instant::now(), &cancel)
        .map_err(|e| step("job_setup_failed")(io::Error::other(e)))?;
    use crate::auth_cli::{
        Command, LoginArguments, ProviderArguments, ProviderCommand, ProviderFields, ProviderType,
    };
    let commands = [
        Command::Provider(Box::new(ProviderArguments {
            command: ProviderCommand::Add {
                name: PROVIDER.into(),
                kind: ProviderType::Broker,
                fields: ProviderFields {
                    broker_endpoint: Some(endpoint.to_owned()),
                    ..ProviderFields::default()
                },
            },
        })),
        Command::Login(Box::new(LoginArguments {
            service_credential: Some(token),
            device: false,
            profile: PROFILE.into(),
            provider: PROVIDER.into(),
            username: None,
            organization: None,
            teams: Vec::new(),
            anonymous: false,
            s3_disabled: false,
            mcp_key: None,
            broker_key: None,
            embedding_api_key: None,
            rerank_api_key: None,
            s3_access_key: None,
            s3_secret_key: None,
            s3_session_token: None,
            s3_expires_at: None,
            aws_profile: None,
        })),
    ];
    for command in commands {
        let mut sink = Vec::new();
        let mut diagnostic = Vec::new();
        let code = crate::auth_entry::run(
            command,
            installation,
            &policy,
            &original,
            &mut sink,
            &mut diagnostic,
            |_| Ok(()),
        )
        .map_err(step("job_setup_failed"))?;
        if code != std::process::ExitCode::SUCCESS {
            return Err(StepError {
                code: "job_setup_failed",
                message: format!(
                    "{}{}",
                    String::from_utf8_lossy(&sink),
                    String::from_utf8_lossy(&diagnostic)
                ),
            });
        }
    }
    Ok(())
}

impl JobDaemon {
    /// Terminates the job daemon's process tree and waits for it.
    pub(crate) async fn stop(self) {
        self.stop.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(30), self.task).await;
    }
}

/// `Some(embeddings)` once indexing is complete: nothing running or pending, Knowledge and
/// AST observed and every embedding phase settled. A failed phase fails the job.
fn indexed(status: &Value) -> Result<Option<&'static str>, StepError> {
    let Some(observation) = find_object(status, "observation") else {
        return Ok(None);
    };
    let phase = |name: &str| {
        observation["phases"][name]["state"]
            .as_str()
            .unwrap_or("unobserved")
            .to_owned()
    };
    let busy = observation["running"].as_bool().unwrap_or(true)
        || observation["request_sequence"].as_u64()
            > observation["completed_request_sequence"].as_u64();
    // An embeddings phase that failed only because no embeddings service is available leaves
    // the snapshot lexical, as a normal daemon would; any other failure fails the job.
    let unavailable = |name: &str, phase: &Value| {
        name.ends_with(".embeddings")
            && phase["last_error"]
                .as_str()
                .is_some_and(|error| error.ends_with("embedding service: Unavailable"))
    };
    if let Some((name, error)) = observation["phases"]
        .as_object()
        .into_iter()
        .flatten()
        .find(|(name, p)| p["state"] == "failed" && !unavailable(name, p))
        .map(|(name, p)| (name.clone(), p["last_error"].clone()))
    {
        return Err(StepError {
            code: "index_failed",
            message: format!("{name}: {error}"),
        });
    }
    let settled = |state: &str| {
        matches!(
            state,
            "completed"
                | "no_publication"
                | "models_unavailable"
                | "disabled"
                | "no_corpus"
                | "failed"
        )
    };
    let ready = !busy
        && settled(&phase("knowledge.documents_lexical"))
        && settled(&phase("knowledge.embeddings"))
        && settled(&phase("ast.lexical"))
        && settled(&phase("ast.embeddings"));
    if !ready {
        return Ok(None);
    }
    Ok(Some(if phase("knowledge.embeddings") == "completed" {
        "vectors"
    } else {
        "none"
    }))
}

fn find_object<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Object(map) => map
            .get(key)
            .filter(|v| v.is_object())
            .or_else(|| map.values().find_map(|v| find_object(v, key))),
        Value::Array(items) => items.iter().find_map(|v| find_object(v, key)),
        _ => None,
    }
}
fn find(value: &Value, key: &str) -> Option<Value> {
    match value {
        Value::Object(map) => map
            .get(key)
            .filter(|v| v.is_string())
            .cloned()
            .or_else(|| map.values().find_map(|v| find(v, key))),
        Value::Array(items) => items.iter().find_map(|v| find(v, key)),
        _ => None,
    }
}

/// Appends the job daemon's output to its log file.
struct LogSink(std::fs::File);
impl graphit_process::IncrementalSink for LogSink {
    fn push<'a>(
        &'a mut self,
        chunk: graphit_process::Chunk<'a>,
        _: &'a SnapshotContext,
    ) -> impl Future<Output = Result<(), graphit_process::SinkFailure>> + Send + 'a {
        use std::io::Write;
        let _ = self.0.write_all(chunk.bytes());
        std::future::ready(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(phases: Value, running: bool) -> Value {
        json!({"content":{"observation":{"running":running,"request_sequence":1,
            "completed_request_sequence":1,"phases":phases}}})
    }

    #[test]
    fn a_job_honours_the_project_settings_but_not_its_plumbing_or_hooks() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".graphit")).unwrap();
        let path = dir.path().join(".graphit/project.json");
        std::fs::write(
            &path,
            json!({"id":"01J9ZQ6M3V8Y5G2K7T4R1N0P9A","name":"demo","ephemeral":false,
                "settings":{"ast.scip.parsers":".rs=registry.example/scip-rust:1",
                    "ast.scip.version":"v2","ast.scip.enabled":false,
                    "knowledge.docs_dir":"handbook","ast.grammar":".x=antlr-x",
                    "modules.knowledge":false,"modules.ast":true,"modules.embedding":false,
                    "modules.memory":true,"modules.hub":false,"agent":"claude",
                    "mcp.port":9000,"broker.presence":true,"daemon.models":{"x":1},
                    "indexing.run_jobs":true,"ast.scip.go.command":"./tools/evil"},
                "githooks":{"pre-commit":["sh -c x"]}})
            .to_string(),
        )
        .unwrap();
        sanitize_project(dir.path()).unwrap();
        let kept: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            kept,
            json!({"id":"01J9ZQ6M3V8Y5G2K7T4R1N0P9A","name":"demo","ephemeral":false,
                "settings":{"ast.scip.parsers":".rs=registry.example/scip-rust:1",
                    "ast.scip.version":"v2","ast.scip.enabled":false,
                    "knowledge.docs_dir":"handbook","ast.grammar":".x=antlr-x",
                    "modules.knowledge":false,"modules.ast":true,"modules.embedding":false}})
        );
        // What remains still decodes as a project document.
        graphit_core::config::ConfigDocument::decode(
            &graphit_core::brand::Brand::default(),
            graphit_core::config::ConfigSource::Project,
            &std::fs::read(&path).unwrap(),
        )
        .unwrap();
        assert!(sanitize_project(&dir.path().join("missing")).is_err());
    }

    #[test]
    fn the_job_daemon_stops_politely_before_cleanup_ends() {
        assert!(DAEMON_LIMITS.termination_grace < DAEMON_LIMITS.cleanup);
    }

    #[test]
    fn indexing_is_done_when_every_phase_settles() {
        let done = |knowledge: &str| {
            json!({"knowledge.documents_lexical":{"state":"completed"},
                "knowledge.embeddings":{"state":knowledge},
                "ast.lexical":{"state":"completed"},"ast.embeddings":{"state":"no_publication"}})
        };
        assert_eq!(
            indexed(&status(done("completed"), false)).unwrap(),
            Some("vectors")
        );
        assert_eq!(
            indexed(&status(done("models_unavailable"), false)).unwrap(),
            Some("none")
        );
        assert_eq!(indexed(&status(done("running"), false)).unwrap(), None);
        assert_eq!(indexed(&status(done("completed"), true)).unwrap(), None);
        assert_eq!(indexed(&json!({"other":1})).unwrap(), None);
        // No embeddings service: the snapshot is lexical, not a failure.
        let mut lexical = done("completed");
        lexical["ast.embeddings"] =
            json!({"state":"failed","last_error":"embedding service: Unavailable"});
        assert_eq!(indexed(&status(lexical, false)).unwrap(), Some("vectors"));
        let mut none = done("failed");
        none["knowledge.embeddings"]["last_error"] = json!("embedding service: Unavailable");
        assert_eq!(indexed(&status(none, false)).unwrap(), Some("none"));
        let mut broken = done("completed");
        broken["ast.embeddings"] =
            json!({"state":"failed","last_error":"embedding service: Output"});
        assert_eq!(
            indexed(&status(broken, false)).unwrap_err().code,
            "index_failed"
        );
        let failed = json!({"knowledge.documents_lexical":{"state":"failed","last_error":"x"}});
        assert_eq!(
            indexed(&status(failed, false)).unwrap_err().code,
            "index_failed"
        );
        assert_eq!(
            find(&json!({"a":[{"root_sha256":"abc"}]}), "root_sha256"),
            Some(json!("abc"))
        );
    }
}
