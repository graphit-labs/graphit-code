//! Repository indexing jobs leased from a Broker.
//!
//! A daemon runs jobs only when `indexing.run_jobs` is true (the default) **and**
//! `indexing.worker_credential_file` names a readable worker credential. A dedicated worker
//! (`graphit daemon --worker` or `daemon.mode: worker`) runs nothing else: no listener, MCP,
//! UI, Now or inventory. A daemon without a credential never reads `indexing.ssh` or
//! `indexing.cache`.
//!
//! Git runs as the system `git` with OpenSSH and the worker's own key, or over HTTPS with
//! the worker's own token ([`git`]). Each repository has a bare clone in the worker's cache
//! ([`cache`]). An `index` job indexes a checkout of the job's commit, on its branch, with
//! the daemon's own pipeline in an isolated installation and publishes with the job's token
//! ([`index_run`]). Repositories with SCIP on are indexed only by workers with a sandbox
//! ([`sandbox`]).
mod broker;
mod cache;
pub mod git;
mod index_run;
mod jobs;
pub mod sandbox;
#[cfg(test)]
mod tests;
pub mod wire;

pub use broker::{BrokerClient, BrokerError};
pub use cache::{Cache, CacheLimits};

use graphit_core::{
    config::{ConfigKey, ConfigSnapshot},
    file_lock::Cancellation,
    project_paths::InstallationPaths,
};
use secrecy::SecretString;
use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use wire::{LeaseRequest, SshPublicKey, WorkerRegistration};

/// Every configuration key this module reads; the daemon captures them from the
/// environment (`GRAPHIT_INDEXING__RUN_JOBS`, …).
pub const CONFIG_KEYS: &[&str] = &[
    "daemon.mode",
    "indexing.run_jobs",
    "indexing.broker_provider",
    "indexing.worker_credential_file",
    "indexing.work_dir",
    "indexing.concurrency",
    "indexing.job_timeout",
    "indexing.allowed_hosts",
    "indexing.ssh.key_file",
    "indexing.ssh.known_hosts_file",
    "indexing.ssh.config_file",
    "indexing.ssh.connect_timeout",
    "indexing.cache.max_bytes",
    "indexing.cache.max_repositories",
    "indexing.cache.fetch_timeout",
    "indexing.cache.max_fetch_bytes",
    "indexing.https.token_file",
    "indexing.https.username",
    "indexing.https.hosts",
    "indexing.https.ca_file",
    "indexing.scip.sandbox",
    "indexing.scip.docker_host",
    "indexing.scip.image_repository",
    "indexing.scip.version",
    "indexing.scip.pull",
    "indexing.scip.memory",
    "indexing.scip.cpus",
    "indexing.scip.pids",
    "indexing.scip.tmpfs_size",
    "indexing.scip.timeout",
];

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}
fn key(name: &str) -> io::Result<ConfigKey> {
    ConfigKey::new(name)
}
fn text(config: &ConfigSnapshot, name: &str) -> io::Result<Option<String>> {
    Ok(config
        .get::<String>(&key(name)?)?
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty()))
}
/// A duration as seconds or with a unit: `90`, `90s`, `15m`, `1h`.
pub fn parse_duration(value: &str) -> io::Result<Duration> {
    let value = value.trim();
    let (number, unit) = value
        .find(|c: char| !c.is_ascii_digit())
        .map_or((value, ""), |i| value.split_at(i));
    let n: u64 = number.parse().map_err(|_| invalid("invalid duration"))?;
    let seconds = match unit.trim() {
        "" | "s" => n,
        "m" => n * 60,
        "h" => n * 3600,
        _ => return Err(invalid("invalid duration")),
    };
    if seconds == 0 {
        return Err(invalid("a duration must be positive"));
    }
    Ok(Duration::from_secs(seconds))
}
/// A byte size, plain or with a binary unit: `1048576`, `512MiB`, `20GiB`.
pub fn parse_bytes(value: &str) -> io::Result<u64> {
    let value = value.trim();
    let (number, unit) = value
        .find(|c: char| !c.is_ascii_digit())
        .map_or((value, ""), |i| value.split_at(i));
    let n: u64 = number.parse().map_err(|_| invalid("invalid size"))?;
    let scale: u64 = match unit.trim() {
        "" | "B" => 1,
        "KiB" => 1 << 10,
        "MiB" => 1 << 20,
        "GiB" => 1 << 30,
        "TiB" => 1 << 40,
        _ => return Err(invalid("invalid size")),
    };
    n.checked_mul(scale)
        .filter(|v| *v > 0)
        .ok_or_else(|| invalid("invalid size"))
}
fn duration(config: &ConfigSnapshot, name: &str, default: Duration) -> io::Result<Duration> {
    let key = key(name)?;
    if let Some(seconds) = config.get::<u64>(&key).ok().flatten() {
        return parse_duration(&seconds.to_string());
    }
    text(config, name)?.map_or(Ok(default), |v| parse_duration(&v))
}
fn bytes(config: &ConfigSnapshot, name: &str, default: u64) -> io::Result<u64> {
    let key = key(name)?;
    if let Some(n) = config.get::<u64>(&key).ok().flatten() {
        return parse_bytes(&n.to_string());
    }
    text(config, name)?.map_or(Ok(default), |v| parse_bytes(&v))
}

/// Whether this process is a dedicated worker.
pub fn worker_mode(config: &ConfigSnapshot, flag: bool) -> io::Result<bool> {
    match text(config, "daemon.mode")?.as_deref() {
        _ if flag => Ok(true),
        None | Some("daemon") => Ok(false),
        Some("worker") => Ok(true),
        Some(_) => Err(invalid("daemon.mode must be daemon or worker")),
    }
}

/// The settings a daemon that runs jobs needs; `None` when it runs none.
#[derive(Clone, Debug)]
pub struct WorkerSettings {
    pub broker_provider: String,
    pub credential_file: PathBuf,
    pub work_dir: PathBuf,
    pub concurrency: usize,
    pub job_timeout: Duration,
    pub allowed_hosts: Vec<String>,
    pub key_file: Option<PathBuf>,
    pub known_hosts_file: PathBuf,
    pub config_file: Option<PathBuf>,
    pub connect_timeout: Duration,
    pub cache: CacheLimits,
    pub https: Option<HttpsSettings>,
    pub ca_file: Option<PathBuf>,
    pub scip: sandbox::ScipSettings,
}

/// `indexing.https.*`: one token, sent only to `hosts`.
#[derive(Clone, Debug)]
pub struct HttpsSettings {
    pub token_file: PathBuf,
    pub username: String,
    /// `host` or `host:port`.
    pub hosts: Vec<String>,
}

impl WorkerSettings {
    /// Reads `indexing.*`. Returns `None` when `run_jobs` is false or no credential file is
    /// set; only then are the SSH and cache settings read and checked.
    pub fn read(
        config: &ConfigSnapshot,
        installation: &InstallationPaths,
        home: &Path,
    ) -> io::Result<Option<Self>> {
        let run_jobs = config
            .get::<bool>(&key("indexing.run_jobs")?)?
            .unwrap_or(true);
        let Some(credential_file) = text(config, "indexing.worker_credential_file")? else {
            return Ok(None);
        };
        if !run_jobs {
            return Ok(None);
        }
        let path = |value: String| -> PathBuf {
            let path = PathBuf::from(value);
            if path.is_absolute() {
                path
            } else {
                installation.root().join(path)
            }
        };
        let ssh = home.join(".ssh");
        let allowed_hosts = config
            .get::<Vec<String>>(&key("indexing.allowed_hosts")?)?
            .unwrap_or_default();
        let https = match text(config, "indexing.https.token_file")? {
            Some(file) => {
                let hosts = config
                    .get::<Vec<String>>(&key("indexing.https.hosts")?)?
                    .filter(|hosts| !hosts.is_empty())
                    .unwrap_or_else(|| allowed_hosts.clone());
                if hosts.is_empty()
                    || hosts.iter().any(|host| {
                        host.is_empty()
                            || !host.bytes().all(|b| {
                                b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':')
                            })
                    })
                {
                    return Err(invalid(
                        "indexing.https.hosts (or indexing.allowed_hosts) names the hosts the \
                         HTTPS token is sent to",
                    ));
                }
                Some(HttpsSettings {
                    token_file: path(file),
                    username: text(config, "indexing.https.username")?
                        .unwrap_or_else(|| "x-access-token".into()),
                    hosts: hosts.iter().map(|h| h.to_ascii_lowercase()).collect(),
                })
            }
            None => None,
        };
        let scip = sandbox::ScipSettings {
            mode: sandbox::SandboxMode::parse(text(config, "indexing.scip.sandbox")?.as_deref())?,
            docker_host: text(config, "indexing.scip.docker_host")?,
            image_repository: text(config, "indexing.scip.image_repository")?
                .unwrap_or_else(|| "ghcr.io/graphit-labs/graphit-scip".into()),
            version: text(config, "indexing.scip.version")?.unwrap_or_else(|| "v1".into()),
            pull: match text(config, "indexing.scip.pull")?.as_deref() {
                None => "missing".into(),
                Some(pull @ ("missing" | "never" | "always")) => pull.into(),
                Some(_) => {
                    return Err(invalid(
                        "indexing.scip.pull must be missing, never or always",
                    ));
                }
            },
            memory_bytes: bytes(config, "indexing.scip.memory", 4 << 30)?,
            cpus: config
                .get::<u32>(&key("indexing.scip.cpus")?)?
                .unwrap_or(2)
                .clamp(1, 256),
            pids: config
                .get::<u64>(&key("indexing.scip.pids")?)?
                .unwrap_or(1024)
                .clamp(16, 1 << 20),
            tmpfs_bytes: bytes(config, "indexing.scip.tmpfs_size", 4 << 30)?,
            timeout: duration(config, "indexing.scip.timeout", Duration::from_secs(1800))?,
        };
        let settings = Self {
            broker_provider: text(config, "indexing.broker_provider")?
                .ok_or_else(|| invalid("indexing.broker_provider names the Broker provider"))?,
            credential_file: path(credential_file),
            work_dir: text(config, "indexing.work_dir")?
                .map(path)
                .unwrap_or_else(|| installation.root().join("indexing")),
            concurrency: config
                .get::<usize>(&key("indexing.concurrency")?)?
                .unwrap_or(1)
                .clamp(1, 16),
            job_timeout: duration(config, "indexing.job_timeout", Duration::from_secs(3600))?,
            allowed_hosts,
            key_file: text(config, "indexing.ssh.key_file")?.map(path),
            known_hosts_file: text(config, "indexing.ssh.known_hosts_file")?
                .map(path)
                .unwrap_or_else(|| ssh.join("known_hosts")),
            config_file: match text(config, "indexing.ssh.config_file")? {
                Some(file) => Some(path(file)),
                None => Some(ssh.join("config")).filter(|f| f.is_file()),
            },
            connect_timeout: duration(
                config,
                "indexing.ssh.connect_timeout",
                Duration::from_secs(15),
            )?,
            cache: CacheLimits {
                max_bytes: bytes(config, "indexing.cache.max_bytes", 20 << 30)?,
                max_repositories: config
                    .get::<usize>(&key("indexing.cache.max_repositories")?)?
                    .unwrap_or(200)
                    .max(1),
                fetch_timeout: duration(
                    config,
                    "indexing.cache.fetch_timeout",
                    Duration::from_secs(600),
                )?,
                max_fetch_bytes: bytes(config, "indexing.cache.max_fetch_bytes", 8 << 30)?,
            },
            ca_file: text(config, "indexing.https.ca_file")?.map(path),
            https,
            scip,
        };
        Ok(Some(settings))
    }

    /// Fails with a clear message when a file the worker needs is missing or unsafe.
    pub fn check_files(&self) -> io::Result<()> {
        let readable = |path: &Path, what: &str| {
            std::fs::File::open(path)
                .map(drop)
                .map_err(|e| invalid(format!("{what} {} is not readable: {e}", path.display())))
        };
        let private = |path: &Path, what: &str, code: &str| -> io::Result<()> {
            readable(path, what)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(path)?.permissions().mode();
                if mode & 0o077 != 0 {
                    return Err(invalid(format!(
                        "{code}: {} must not be readable by group or others",
                        path.display()
                    )));
                }
            }
            let _ = (what, code);
            Ok(())
        };
        readable(&self.credential_file, "the worker credential")?;
        readable(&self.known_hosts_file, "known_hosts")?;
        if let Some(key) = &self.key_file {
            private(key, "the SSH key", "ssh_key_permissions")?;
        }
        if let Some(https) = &self.https {
            private(
                &https.token_file,
                "the HTTPS token",
                "https_token_permissions",
            )?;
        }
        if let Some(ca) = &self.ca_file {
            readable(ca, "the HTTPS CA file")?;
        }
        if let Some(config) = &self.config_file {
            readable(config, "the ssh config")?;
        }
        Ok(())
    }
}

/// The Broker endpoint of `provider` in the installation's auth.json.
pub fn broker_endpoint(installation: &InstallationPaths, provider: &str) -> io::Result<String> {
    use graphit_auth::profile::{ProfileLimits, ProviderKind};
    let limits = ProfileLimits {
        bytes: 1 << 20,
        nodes: 1 << 16,
        scalar_bytes: 1 << 16,
        collection_entries: 1024,
        providers: 1024,
        profiles: 1024,
    };
    let store = graphit_auth::store::AuthStore::new(installation.root(), limits)
        .map_err(io::Error::other)?;
    let snapshot = store.load().map_err(io::Error::other)?;
    let record = snapshot
        .document()
        .providers()
        .iter()
        .find(|p| p.name() == provider)
        .ok_or_else(|| invalid(format!("no provider {provider} in auth.json")))?;
    match &record.config().kind {
        ProviderKind::Broker(broker)
        | ProviderKind::Local {
            broker: Some(broker),
            ..
        } => Ok(broker.endpoint.clone()),
        ProviderKind::Local { broker: None, .. } => {
            Err(invalid(format!("provider {provider} has no Broker")))
        }
    }
}

/// The running worker: its Broker client, git settings, cache and identity.
pub struct Worker {
    pub(crate) settings: WorkerSettings,
    pub(crate) broker: BrokerClient,
    pub(crate) cache: Cache,
    pub(crate) id: String,
    /// The `graphit` executable that runs job daemons.
    pub(crate) graphit: PathBuf,
    /// The worker's own environment, from which job daemons get `PATH`.
    pub(crate) environment: Vec<(OsString, OsString)>,
    pub(crate) home: PathBuf,
    /// `docker`, when on `PATH`: SCIP runs only through it, in the sandbox.
    pub(crate) docker: Option<PathBuf>,
    /// The sandbox found at the last registration.
    pub(crate) sandbox: std::sync::Mutex<Option<&'static str>>,
    /// Set when the sandbox went away: the worker registers again without it.
    pub(crate) reregister: std::sync::atomic::AtomicBool,
}

impl Worker {
    /// Prepares the worker from settings: reads the credential, resolves `git`, sweeps
    /// leftover job directories and keeps a stable worker ID in `work_dir/worker.json`.
    pub fn start(
        installation: &InstallationPaths,
        settings: WorkerSettings,
        environment: Vec<(OsString, OsString)>,
        home: PathBuf,
    ) -> io::Result<Self> {
        settings.check_files()?;
        let credential = std::fs::read_to_string(&settings.credential_file)?;
        let credential = credential.trim();
        if credential.is_empty() {
            return Err(invalid("the worker credential file is empty"));
        }
        let endpoint = broker_endpoint(installation, &settings.broker_provider)?;
        let broker = BrokerClient::new(&endpoint, SecretString::from(credential.to_owned()))?;
        let var = |name: &str| {
            environment
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
        };
        let path = var("PATH").unwrap_or_else(|| "/usr/local/bin:/usr/bin:/bin".into());
        let git = which::which_in("git", Some(&path), &home)
            .map_err(|_| invalid("git is not on PATH"))?;
        let docker = which::which_in("docker", Some(&path), &home).ok();
        let https = match &settings.https {
            Some(https) => {
                let token = std::fs::read_to_string(&https.token_file)?;
                let token = token.trim();
                if token.is_empty() || token.chars().any(char::is_control) {
                    return Err(invalid("the HTTPS token file is empty or not one line"));
                }
                Some(git::HttpsCredential {
                    username: https.username.clone(),
                    token: SecretString::from(token.to_owned()),
                    hosts: https.hosts.clone(),
                })
            }
            None => None,
        };
        let git = git::GitSettings {
            git,
            home: home.clone(),
            path,
            ssh_auth_sock: var("SSH_AUTH_SOCK"),
            key_file: settings.key_file.clone(),
            known_hosts_file: settings.known_hosts_file.clone(),
            config_file: settings.config_file.clone(),
            connect_timeout: settings.connect_timeout,
            https,
            ca_file: settings.ca_file.clone(),
        };
        std::fs::create_dir_all(&settings.work_dir)?;
        let jobs = settings.work_dir.join("jobs");
        let _ = std::fs::remove_dir_all(&jobs);
        std::fs::create_dir_all(&jobs)?;
        let cache = Cache::new(&settings.work_dir, settings.cache.clone(), git)?;
        let id = worker_id(&settings.work_dir)?;
        Ok(Self {
            graphit: std::env::current_exe()?,
            settings,
            broker,
            cache,
            id,
            environment,
            home,
            docker,
            sandbox: std::sync::Mutex::new(None),
            reregister: std::sync::atomic::AtomicBool::new(false),
        })
    }
    /// The SCIP sandbox available now, if any; remembered for the next registration.
    pub(crate) async fn detect_sandbox(&self) -> Option<&'static str> {
        let path = self.cache.git().path.clone();
        let inherited = self
            .environment
            .iter()
            .find(|(k, _)| k == "DOCKER_HOST")
            .map(|(_, v)| v.clone());
        let env = self
            .settings
            .scip
            .docker_environment(&path, &self.home, inherited.as_ref());
        let found = self.settings.scip.detect(self.docker.as_ref(), &env).await;
        if let Ok(mut sandbox) = self.sandbox.lock() {
            if *sandbox != found {
                self.reregister
                    .store(true, std::sync::atomic::Ordering::Relaxed);
            }
            *sandbox = found;
        }
        found
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    /// Records in `work_dir/health` that a lease poll or heartbeat reached the Broker;
    /// `graphit daemon status` and container health checks read its age.
    pub(crate) fn healthy(&self) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let record = serde_json::json!({
            "worker_id": self.id,
            "pid": std::process::id(),
            "last_contact": now,
        });
        let _ = std::fs::write(
            self.settings.work_dir.join("health"),
            record.to_string().as_bytes(),
        );
    }

    /// Public fingerprints of the worker's key, for the console. Never key material.
    async fn public_keys(&self) -> Vec<SshPublicKey> {
        let candidates: Vec<PathBuf> = match &self.settings.key_file {
            Some(key) => vec![key.clone()],
            None => ["id_ed25519", "id_ecdsa", "id_rsa"]
                .iter()
                .map(|name| self.home.join(".ssh").join(name))
                .filter(|path| path.is_file())
                .collect(),
        };
        let mut keys = Vec::new();
        for key in candidates {
            if let Some(found) = fingerprint(&self.cache.git().path, &key).await {
                keys.push(found);
            }
        }
        keys
    }

    async fn register(&self, active: u32, last_error: Option<String>) -> Result<(), BrokerError> {
        let scip_sandbox = self.detect_sandbox().await;
        self.reregister
            .store(false, std::sync::atomic::Ordering::Relaxed);
        let registration = WorkerRegistration {
            hostname: hostname(),
            code_version: env!("CARGO_PKG_VERSION").to_owned(),
            capacity: u32::try_from(self.settings.concurrency).unwrap_or(1),
            active_jobs: active,
            ssh_public_keys: self.public_keys().await,
            last_error_code: last_error,
            // The hosts this worker may reach: the Broker leases it only their repositories.
            hosts: self
                .settings
                .allowed_hosts
                .iter()
                .map(|host| host.to_ascii_lowercase())
                .collect(),
            scip_sandbox: scip_sandbox.map(str::to_owned),
        };
        self.broker.register(&self.id, &registration).await
    }

    /// Leases and runs jobs until `cancel`, at most `concurrency` at once. On cancellation it
    /// stops leasing and lets running jobs finish (or their leases expire).
    pub async fn run(self: Arc<Self>, cancel: Cancellation) -> io::Result<()> {
        let mut registered = false;
        let mut running = tokio::task::JoinSet::new();
        let mut last_error: Option<String> = None;
        let mut backoff = Duration::from_secs(1);
        loop {
            if cancel.is_cancelled() {
                break;
            }
            while running.try_join_next().is_some() {}
            if registered
                && self
                    .reregister
                    .swap(false, std::sync::atomic::Ordering::Relaxed)
            {
                registered = false;
            }
            if !registered {
                match self
                    .register(
                        u32::try_from(running.len()).unwrap_or(0),
                        last_error.clone(),
                    )
                    .await
                {
                    Ok(()) => {
                        registered = true;
                        self.healthy();
                    }
                    Err(error) => {
                        eprintln!("indexing worker: registration failed: {error}");
                        pause(&cancel, backoff).await;
                        backoff = (backoff * 2).min(Duration::from_secs(60));
                        continue;
                    }
                }
            }
            if running.len() >= self.settings.concurrency {
                let _ = running.join_next().await;
                continue;
            }
            let request = LeaseRequest {
                worker_id: self.id.clone(),
                kinds: ["probe", "scan", "index", "retire", "prune", "gc"]
                    .map(String::from)
                    .to_vec(),
                wait_ms: 20_000,
            };
            let leased = tokio::select! {
                leased = self.broker.lease(&request) => leased,
                () = cancel.cancelled() => break,
            };
            match leased {
                Ok(Some(job)) => {
                    backoff = Duration::from_secs(1);
                    let worker = self.clone();
                    let cancel = cancel.clone();
                    running.spawn(async move {
                        let code = worker.run_job(job, cancel).await;
                        if let Some(code) = code {
                            eprintln!("indexing worker: job failed: {code}");
                        }
                    });
                }
                Ok(None) => {
                    backoff = Duration::from_secs(1);
                    self.healthy();
                }
                Err(BrokerError::Refused(404, code)) if code == "worker_not_registered" => {
                    registered = false;
                }
                Err(error) => {
                    eprintln!("indexing worker: lease failed: {error}");
                    last_error = Some("lease_failed".into());
                    pause(&cancel, backoff).await;
                    backoff = (backoff * 2).min(Duration::from_secs(60));
                }
            }
        }
        while running.join_next().await.is_some() {}
        Ok(())
    }
}

/// A worker's last contact with the Broker counts as healthy for this long; lease polls
/// return at least every 25 seconds.
const HEALTHY_FOR: Duration = Duration::from_secs(120);

/// The worker's health for `graphit daemon status`: `None` when this installation runs no
/// indexing jobs.
pub fn health(
    config: &ConfigSnapshot,
    installation: &InstallationPaths,
    home: &Path,
) -> io::Result<Option<serde_json::Value>> {
    let Some(settings) = WorkerSettings::read(config, installation, home)? else {
        return Ok(None);
    };
    let record: Option<serde_json::Value> = std::fs::read(settings.work_dir.join("health"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let last = record.as_ref().and_then(|r| r["last_contact"].as_u64());
    let age = last.map(|at| now.saturating_sub(at));
    Ok(Some(serde_json::json!({
        "worker_id": record.as_ref().and_then(|r| r["worker_id"].as_str().map(str::to_owned)),
        "pid": record.as_ref().and_then(|r| r["pid"].as_u64()),
        "last_contact_age_seconds": age,
        "healthy": age.is_some_and(|age| age <= HEALTHY_FOR.as_secs()),
        "work_dir": settings.work_dir,
    })))
}

async fn pause(cancel: &Cancellation, duration: Duration) {
    tokio::select! {
        () = tokio::time::sleep(duration) => {},
        () = cancel.cancelled() => {},
    }
}

fn hostname() -> String {
    whoami::hostname().unwrap_or_else(|_| "unknown".into())
}

/// `work_dir/worker.json` keeps the worker ID stable across restarts.
fn worker_id(work_dir: &Path) -> io::Result<String> {
    #[derive(serde::Deserialize, serde::Serialize)]
    struct Stored {
        worker_id: String,
    }
    let path = work_dir.join("worker.json");
    if let Ok(bytes) = std::fs::read(&path)
        && let Ok(stored) = serde_json::from_slice::<Stored>(&bytes)
    {
        return Ok(stored.worker_id);
    }
    let id = format!(
        "worker-{}",
        ulid::Ulid::generate().to_string().to_ascii_lowercase()
    );
    std::fs::write(
        &path,
        serde_json::to_vec(&Stored {
            worker_id: id.clone(),
        })?,
    )?;
    Ok(id)
}

/// `ssh-keygen -lf <key>` of the public half (`.pub` beside it, or derived from the key).
async fn fingerprint(path: &OsString, key: &Path) -> Option<SshPublicKey> {
    let keygen = |args: &[&std::ffi::OsStr]| {
        let mut command = tokio::process::Command::new("ssh-keygen");
        command.env_clear().env("PATH", path).args(args);
        command
    };
    let public = PathBuf::from(format!("{}.pub", key.display()));
    // The derived public half lives in a temporary file only while it is read.
    let derived;
    let source = if public.is_file() {
        public
    } else {
        let output = keygen(&["-y".as_ref(), "-f".as_ref(), key.as_os_str()])
            .output()
            .await
            .ok()
            .filter(|o| o.status.success())?;
        derived = tempfile::NamedTempFile::new().ok()?;
        std::fs::write(derived.path(), &output.stdout).ok()?;
        derived.path().to_owned()
    };
    let output = keygen(&[
        "-l".as_ref(),
        "-E".as_ref(),
        "sha256".as_ref(),
        "-f".as_ref(),
        source.as_os_str(),
    ])
    .output()
    .await
    .ok()
    .filter(|o| o.status.success())?;
    parse_fingerprint(&String::from_utf8_lossy(&output.stdout))
}
/// `256 SHA256:abc… comment (ED25519)`.
fn parse_fingerprint(text: &str) -> Option<SshPublicKey> {
    let mut parts = text.trim().splitn(3, ' ');
    let _bits = parts.next()?;
    let fingerprint = parts.next()?.to_owned();
    let rest = parts.next().unwrap_or_default();
    let (comment, key_type) = match rest.rsplit_once(" (") {
        Some((comment, kind)) => (comment.to_owned(), kind.trim_end_matches(')').to_owned()),
        None => (
            String::new(),
            rest.trim_matches(|c| c == '(' || c == ')').to_owned(),
        ),
    };
    fingerprint.starts_with("SHA256:").then_some(SshPublicKey {
        key_type,
        fingerprint,
        comment,
    })
}

#[cfg(test)]
mod settings_tests {
    use super::*;

    #[test]
    fn durations_and_sizes_parse_with_units() {
        assert_eq!(parse_duration("90").unwrap(), Duration::from_secs(90));
        assert_eq!(parse_duration("15m").unwrap(), Duration::from_secs(900));
        assert_eq!(parse_duration("1h").unwrap(), Duration::from_secs(3600));
        assert!(parse_duration("0s").is_err());
        assert!(parse_duration("1d").is_err());
        assert_eq!(parse_bytes("20GiB").unwrap(), 20 << 30);
        assert_eq!(parse_bytes("512MiB").unwrap(), 512 << 20);
        assert_eq!(parse_bytes("1024").unwrap(), 1024);
        assert!(parse_bytes("1GB").is_err());
    }

    #[test]
    fn fingerprints_are_read_from_ssh_keygen_output() {
        let key = parse_fingerprint("256 SHA256:AbC worker@host (ED25519)\n").unwrap();
        assert_eq!(
            (
                key.key_type.as_str(),
                key.fingerprint.as_str(),
                key.comment.as_str()
            ),
            ("ED25519", "SHA256:AbC", "worker@host")
        );
        assert!(parse_fingerprint("nonsense").is_none());
    }
}
