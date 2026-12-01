//! An `index` job runs the daemon's own pipeline on a checkout of the job's commit.
//!
//! The job gets its own installation (`jobs/<id>/state`), so nothing it builds reaches the
//! worker's inventory, UI or Now. That installation is connected to the Broker exactly like
//! a Broker-connected daemon: a provider with the Broker's endpoint whose embeddings and
//! rerank go through the Broker, and a profile whose Broker key is the job token. The job
//! daemon (`graphit daemon foreground` on a checkout with the branch checked out, so the branch
//! is the project version) indexes AST
//! and Knowledge, embeds through the Broker when it serves embeddings, and publishes with
//! the daemon's own native publication. Its `PATH` holds only `git` and `graphit`, so it
//! never runs Docker (no SCIP) or other repository tooling.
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
    /// The job installation: configuration and the Broker profile holding the job token.
    pub(crate) fn prepare_installation(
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
        for (name, value) in settings {
            let key = ConfigKey::new(name).map_err(step("job_setup_failed"))?;
            store
                .set(key, value, Duration::from_secs(10), &cancel)
                .map_err(step("job_setup_failed"))?;
        }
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
            AccountArguments, AccountCommand, Command, LoginArguments, ProviderArguments,
            ProviderCommand, ProviderFields, ProviderType, ServiceMode,
        };
        let commands = [
            Command::Provider(Box::new(ProviderArguments {
                command: ProviderCommand::Add {
                    name: PROVIDER.into(),
                    kind: ProviderType::Local,
                    fields: ProviderFields {
                        broker_endpoint: Some(publication.provider_endpoint.clone()),
                        embedding_mode: Some(ServiceMode::Broker),
                        rerank_mode: Some(ServiceMode::Broker),
                        ..ProviderFields::default()
                    },
                },
            })),
            Command::Login(Box::new(LoginArguments {
                device: false,
                profile: PROFILE.into(),
                provider: PROVIDER.into(),
                username: Some(publication.author.clone()),
                organization: None,
                teams: Vec::new(),
                anonymous: false,
                s3_disabled: false,
                mcp_key: None,
                broker_key: Some(token.clone()),
                embedding_api_key: None,
                rerank_api_key: None,
                s3_access_key: None,
                s3_secret_key: None,
                s3_session_token: None,
                s3_expires_at: None,
                aws_profile: None,
            })),
            Command::Account(AccountArguments {
                command: AccountCommand::Use {
                    profile: PROFILE.into(),
                },
            }),
        ];
        for command in commands {
            let mut sink = Vec::new();
            let code = crate::auth_entry::run(
                command,
                &installation,
                &policy,
                &original,
                &mut sink,
                &mut io::sink(),
                |_| Ok(()),
            )
            .map_err(step("job_setup_failed"))?;
            if code != std::process::ExitCode::SUCCESS {
                return Err(StepError {
                    code: "job_setup_failed",
                    message: String::from_utf8_lossy(&sink).into_owned(),
                });
            }
        }
        Ok(installation)
    }

    /// A `PATH` directory with only `git` and `graphit` (and the model server beside it).
    fn job_path(&self, job_dir: &Path) -> io::Result<PathBuf> {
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
        if let Some(dir) = self.graphit.parent() {
            let server = dir.join("graphit-model-server");
            if server.is_file() {
                link(&server, "graphit-model-server")?;
            }
        }
        Ok(bin)
    }

    fn job_environment(&self, state: &Path, bin: &Path) -> Vec<(OsString, OsString)> {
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
            environment: self.job_environment(&daemon.state, &bin),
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
    ) -> Result<JobDaemon, StepError> {
        let bin = self.job_path(job_dir).map_err(step("job_setup_failed"))?;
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
            environment: self.job_environment(state, &bin),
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

    /// Publishes Knowledge then AST as `artifact_id` at `version`; returns each receipt.
    pub(crate) async fn publish(
        &self,
        daemon: &JobDaemon,
        job: &LeasedJob,
        cancel: &Cancellation,
    ) -> Result<Vec<Value>, StepError> {
        let publication = job.publication.as_ref().ok_or(StepError {
            code: "invalid_lease",
            message: "an index job needs a publication".into(),
        })?;
        let src = daemon.src.to_string_lossy().into_owned();
        let mut receipts = Vec::new();
        for kind in ["knowledge", "ast"] {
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
    if let Some((name, error)) = observation["phases"]
        .as_object()
        .into_iter()
        .flatten()
        .find(|(_, p)| p["state"] == "failed")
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
            "completed" | "no_publication" | "models_unavailable" | "disabled" | "no_corpus"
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
