//! MCP server artifacts run through uv (`graphit_hub::mcp_server` holds their shape).
//!
//! - `graphit mcp run <name>` starts the server folder of the project, else the installation's,
//!   with `uv run --script --frozen --no-build --offline server.py`, stdio and environment
//!   inherited; a missing environment is synced first with `--locked --no-build`.
//! - `graphit mcp add <name>` writes the run entry for the project's agents.
//! - Publishing checks the folder, its lock, a frozen sync and an MCP `initialize` and
//!   `tools/list` answer with at least one tool.
//! - Installing stages the folder, syncs it into a private environment and swaps it in only
//!   when that sync succeeded; the agents' entries come last.
//!
//! uv is found on PATH and always started with an explicit argv, never through a shell.
use graphit_core::{
    file_io::SnapshotContext,
    file_lock::Cancellation,
    project_paths::{InstallationPaths, ProjectPaths},
};
use graphit_hub::{
    NativeBinding,
    agents::apply::{self, State},
    mcp_server::{self as artifact, Identity, LOCK, SCRIPT},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    ffi::OsString,
    fmt, fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// How long a frozen sync may take: it may download the locked packages.
const SYNC_TIMEOUT: Duration = Duration::from_secs(600);
/// How long `uv lock --check` may take.
const LOCK_TIMEOUT: Duration = Duration::from_secs(120);
/// How long a server may take to answer `initialize` and `tools/list`.
const PROBE_TIMEOUT: Duration = Duration::from_secs(60);
/// The most a server may print before it answers.
const PROBE_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
/// The uv output kept for an error message.
const DIAGNOSTIC_BYTES: usize = 4 * 1024;

/// uv is not on PATH.
#[derive(Debug)]
pub struct UvMissing;
impl fmt::Display for UvMissing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "uv is not on PATH, and MCP server artifacts run through it. Install uv \
             (https://docs.astral.sh/uv/getting-started/installation/): \
             `curl -LsSf https://astral.sh/uv/install.sh | sh` on Linux and macOS, \
             `powershell -c \"irm https://astral.sh/uv/install.ps1 | iex\"` or \
             `winget install --id=astral-sh.uv` on Windows, or `brew install uv`; then retry.",
        )
    }
}
impl std::error::Error for UvMissing {}

/// A uv command that did not succeed, with the end of what uv printed.
#[derive(Debug)]
pub struct UvFailure {
    pub command: String,
    pub detail: String,
}
impl fmt::Display for UvFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "`{}` failed", self.command)?;
        if !self.detail.is_empty() {
            write!(f, ": {}", self.detail)?;
        }
        Ok(())
    }
}
impl std::error::Error for UvFailure {}

/// An MCP server artifact operation that failed, with the whole explanation kept for the
/// tool result (`message`); `uv_missing` makes its code `uv_missing`.
#[derive(Debug)]
pub struct Failure {
    pub uv_missing: bool,
    message: String,
}
impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Failure {}

/// Keep `error`'s kind and explanation through the tool result.
pub fn failure(error: io::Error) -> io::Error {
    if find(&error).is_some() {
        return error;
    }
    let uv_missing = error.get_ref().is_some_and(|inner| inner.is::<UvMissing>());
    io::Error::new(
        error.kind(),
        Failure {
            uv_missing,
            message: error.to_string(),
        },
    )
}

/// The MCP server failure somewhere in `error`'s chain.
pub fn find(error: &io::Error) -> Option<&Failure> {
    let mut current: Option<&(dyn std::error::Error + 'static)> = error
        .get_ref()
        .map(|inner| inner as &(dyn std::error::Error + 'static));
    while let Some(inner) = current {
        if let Some(found) = inner.downcast_ref::<Failure>() {
            return Some(found);
        }
        current = match inner.downcast_ref::<io::Error>() {
            Some(io) => io
                .get_ref()
                .map(|inner| inner as &(dyn std::error::Error + 'static)),
            None => inner.source(),
        };
    }
    None
}

/// Add an MCP server failure's explanation (and the `uv_missing` code) to a tool error.
pub(crate) fn annotate(result: &mut rmcp::model::CallToolResult, error: &io::Error) {
    let Some(found) = find(error) else {
        return;
    };
    let Some(Value::Object(body)) = result.structured_content.as_mut() else {
        return;
    };
    let body = if body.get("error").is_some_and(Value::is_object) {
        body.get_mut("error")
            .and_then(Value::as_object_mut)
            .expect("error object")
    } else {
        body
    };
    body.insert("message".into(), found.to_string().into());
    if found.uv_missing {
        body.insert("code".into(), "uv_missing".into());
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

/// The uv executable on PATH (`uv.exe` on Windows).
pub fn uv_path() -> io::Result<PathBuf> {
    which::which("uv")
        .ok()
        .and_then(|path| std::path::absolute(path).ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, UvMissing))
}

/// The project folder of server artifacts.
pub fn project_folder(project: &ProjectPaths) -> PathBuf {
    project.brand_directory().join(artifact::DIRECTORY)
}
/// The installation's folder of server artifacts.
pub fn global_folder(installation: &InstallationPaths) -> PathBuf {
    installation.root().join(artifact::DIRECTORY)
}

/// The server folder `graphit mcp run <name>` starts: the project's, then the installation's.
pub fn resolve(
    name: &str,
    project: Option<&ProjectPaths>,
    installation: &InstallationPaths,
) -> io::Result<PathBuf> {
    artifact::validate_name(name)?;
    let candidates: Vec<PathBuf> = project
        .map(project_folder)
        .into_iter()
        .chain([global_folder(installation)])
        .map(|folder| folder.join(name))
        .collect();
    for folder in &candidates {
        if fs::symlink_metadata(folder.join(SCRIPT)).is_ok_and(|metadata| metadata.is_file()) {
            return Ok(folder.clone());
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!(
            "no MCP server {name:?}: looked for {}",
            candidates
                .iter()
                .map(|folder| folder.join(SCRIPT).display().to_string())
                .collect::<Vec<_>>()
                .join(" and ")
        ),
    ))
}

/// `graphit mcp run <name>`: start the server with stdio and the environment inherited.
/// On Unix this process becomes uv; elsewhere it waits for uv and returns its exit code.
pub fn run(
    name: &str,
    cwd: &Path,
    installation: &InstallationPaths,
) -> io::Result<std::process::ExitCode> {
    artifact::validate_name(name)?;
    let project = ProjectPaths::discover(cwd, installation).ok();
    let folder = resolve(name, project.as_ref(), installation)?;
    let uv = uv_path()?;
    let script = folder.join(SCRIPT);
    // A missing or stale environment is synced first; stdout stays clean for MCP.
    let check = std::process::Command::new(&uv)
        .args(["sync", "--script"])
        .arg(&script)
        .args(["--locked", "--no-build", "--offline", "--check", "--quiet"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()?;
    if !check.success() {
        let synced = std::process::Command::new(&uv)
            .args(["sync", "--script"])
            .arg(&script)
            .args(["--locked", "--no-build"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::inherit())
            .status()?;
        if !synced.success() {
            return Err(io::Error::other(UvFailure {
                command: format!("uv sync --script {} --locked --no-build", script.display()),
                detail: format!("exit {synced}; the environment needs the network once"),
            }));
        }
    }
    let mut command = std::process::Command::new(&uv);
    command
        .args(["run", "--script", "--frozen", "--no-build", "--offline"])
        .arg(&script);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(command.exec())
    }
    #[cfg(not(unix))]
    {
        let status = command.status()?;
        Ok(std::process::ExitCode::from(
            status
                .code()
                .and_then(|code| u8::try_from(code).ok())
                .unwrap_or(1),
        ))
    }
}

/// The agents a project's server entries are written for: the ones `init` configured in it
/// (they own pieces of its agent configs), plus `also`.
pub fn agents(
    project: &ProjectPaths,
    also: impl IntoIterator<Item = NativeBinding>,
) -> io::Result<BTreeSet<NativeBinding>> {
    let state = State::load(&project.brand_directory().join("hosts.json"))?;
    Ok(state
        .owners()
        .iter()
        .filter_map(|owner| owner.parse::<NativeBinding>().ok())
        .chain(also)
        .collect())
}

fn states(installation: &InstallationPaths, project: &ProjectPaths) -> io::Result<[State; 2]> {
    Ok([
        State::load(&project.brand_directory().join("hosts.json"))?,
        State::load(&installation.root().join("hosts.json"))?,
    ])
}
fn owners(project: &ProjectPaths, binding: NativeBinding, name: &str) -> [String; 2] {
    let owner = artifact::owner(binding, name);
    let global = format!("{owner}@{}", project.root().display());
    [owner, global]
}

/// Write `<binary> mcp run <name>` into each agent's project config. Agents without a
/// project MCP file are reported as `unsupported`; a piece the user changed is a conflict.
pub fn write_entries(
    installation: &InstallationPaths,
    project: &ProjectPaths,
    name: &str,
    agents: &BTreeSet<NativeBinding>,
) -> io::Result<Value> {
    artifact::validate_name(name)?;
    let program = project.brand().binary_name();
    let [mut local, mut global] = states(installation, project)?;
    let (mut written, mut unsupported) = (Vec::new(), Vec::new());
    let mut report = apply::Report::default();
    for binding in agents {
        let Some(file) = artifact::entry(*binding, name, program) else {
            unsupported.push(binding.as_str());
            continue;
        };
        let [owner, global_owner] = owners(project, *binding, name);
        let step = apply::install(
            project.root(),
            project.brand().key(),
            [&owner, &global_owner],
            &[file],
            &mut [&mut local, &mut global],
        )?;
        if step.conflicts.is_empty() {
            written.push(binding.as_str());
        }
        report.changed.extend(step.changed);
        report.unchanged.extend(step.unchanged);
        report.conflicts.extend(step.conflicts);
    }
    local.save()?;
    global.save()?;
    Ok(entries_report(written, unsupported, report))
}

/// Remove exactly the entries this server's installs wrote, for every agent.
pub fn remove_entries(
    installation: &InstallationPaths,
    project: &ProjectPaths,
    name: &str,
) -> io::Result<Value> {
    artifact::validate_name(name)?;
    let [mut local, mut global] = states(installation, project)?;
    let mut report = apply::Report::default();
    for binding in NativeBinding::ALL {
        let [owner, global_owner] = owners(project, binding, name);
        let step = apply::remove(
            project.root(),
            project.brand().key(),
            [&owner, &global_owner],
            &mut [&mut local, &mut global],
        )?;
        report.changed.extend(step.changed);
        report.conflicts.extend(step.conflicts);
    }
    local.save()?;
    global.save()?;
    Ok(entries_report(Vec::new(), Vec::new(), report))
}

fn entries_report(written: Vec<&str>, unsupported: Vec<&str>, mut report: apply::Report) -> Value {
    for list in [
        &mut report.changed,
        &mut report.unchanged,
        &mut report.conflicts,
    ] {
        list.sort();
        list.dedup();
    }
    json!({"agents": written, "unsupported": unsupported, "changed": report.changed,
        "conflicts": report.conflicts})
}

/// `graphit mcp add <name>`: the server folder must exist in the project or the installation.
pub fn add(
    name: &str,
    project: &ProjectPaths,
    installation: &InstallationPaths,
    configured: NativeBinding,
) -> io::Result<Value> {
    let folder = resolve(name, Some(project), installation).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!(
                    "{error}. Create {} with a PEP 723 block, then run `uv lock --script {SCRIPT}` \
                     in that folder",
                    project_folder(project).join(name).join(SCRIPT).display()
                ),
            )
        } else {
            error
        }
    })?;
    let agents = agents(project, [configured])?;
    let mut report = write_entries(installation, project, name, &agents)?;
    report["name"] = name.into();
    report["folder"] = json!(folder);
    Ok(report)
}

/// The full environment of this process, with `set` and without `unset`.
fn environment(set: &[(&str, &Path)], unset: &[&str]) -> Vec<(OsString, OsString)> {
    std::env::vars_os()
        .filter(|(key, _)| {
            let key = key.as_os_str();
            !unset.iter().any(|name| key == std::ffi::OsStr::new(name))
                && !set
                    .iter()
                    .any(|(name, _)| key == std::ffi::OsStr::new(name))
        })
        .chain(
            set.iter()
                .map(|(name, value)| (OsString::from(name), value.as_os_str().to_owned())),
        )
        .collect()
}

fn limits() -> graphit_process::Limits {
    graphit_process::Limits {
        stdin_bytes: 64 * 1024,
        stdout_bytes: PROBE_OUTPUT_BYTES,
        stderr_bytes: PROBE_OUTPUT_BYTES,
        termination_grace: Duration::from_secs(2),
        cleanup: Duration::from_secs(10),
    }
}

/// Run async process work from synchronous code, which may itself run inside a runtime:
/// the work gets its own thread and runtime.
fn blocking<T: Send, F: std::future::Future<Output = io::Result<T>>>(
    work: impl FnOnce() -> F + Send,
) -> io::Result<T> {
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?
                    .block_on(work())
            })
            .join()
            .map_err(|_| io::Error::other("uv supervision failed"))?
    })
}

fn tail(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim();
    let mut start = text.len().saturating_sub(DIAGNOSTIC_BYTES);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_owned()
}

/// One uv invocation with a deadline and the caller's cancellation.
pub struct Uv {
    program: PathBuf,
    cancellation: Cancellation,
    deadline: Instant,
    /// Variables set over the inherited environment (tests isolate uv's cache with it).
    overrides: Vec<(OsString, OsString)>,
}
impl Uv {
    /// uv from PATH, bounded by `deadline` and `cancellation`.
    pub fn locate(deadline: Instant, cancellation: &Cancellation) -> io::Result<Self> {
        Ok(Self {
            program: uv_path()?,
            cancellation: cancellation.clone(),
            deadline,
            overrides: Vec::new(),
        })
    }
    /// Set `key` for every uv this runs.
    #[cfg(test)]
    pub(crate) fn with_variable(mut self, key: &str, value: impl Into<OsString>) -> Self {
        self.overrides.push((key.into(), value.into()));
        self
    }
    fn context(&self, timeout: Duration) -> SnapshotContext {
        SnapshotContext::new(
            self.deadline.min(Instant::now() + timeout),
            self.cancellation.clone(),
        )
    }
    fn request(
        &self,
        args: Vec<OsString>,
        cwd: &Path,
        mut environment: Vec<(OsString, OsString)>,
    ) -> graphit_process::Request {
        environment.retain(|(key, _)| !self.overrides.iter().any(|(set, _)| set == key));
        environment.extend(self.overrides.iter().cloned());
        graphit_process::Request {
            program: self.program.clone(),
            args,
            cwd: cwd.to_owned(),
            environment,
            stdin: None,
            limits: limits(),
        }
    }
    fn command(
        &self,
        args: &[&str],
        script: &Path,
        tail_args: &[&str],
        environment: Vec<(OsString, OsString)>,
        timeout: Duration,
    ) -> io::Result<()> {
        let mut argv: Vec<OsString> = args.iter().map(OsString::from).collect();
        argv.push(script.as_os_str().to_owned());
        argv.extend(tail_args.iter().map(OsString::from));
        let shown = format!(
            "uv {} {} {}",
            args.join(" "),
            script.display(),
            tail_args.join(" ")
        );
        let cwd = script.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let request = self.request(argv, cwd, environment);
        let context = self.context(timeout);
        let failed = shown.trim().to_owned();
        let outcome = blocking(move || async move {
            graphit_process::run(
                request,
                graphit_process::Retention::Full,
                &mut graphit_process::IgnoreChunks,
                &context,
            )
            .await
            .map_err(|failure| {
                let detail = failure
                    .transcript
                    .as_ref()
                    .map(|transcript| tail(transcript.stderr()))
                    .unwrap_or_default();
                let kind = io::Error::from(failure).kind();
                io::Error::new(
                    kind,
                    UvFailure {
                        command: failed,
                        detail,
                    },
                )
            })
        })?;
        if outcome.status.success() {
            return Ok(());
        }
        let detail = outcome
            .transcript
            .as_ref()
            .map(|transcript| tail(transcript.stderr()))
            .unwrap_or_default();
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            UvFailure {
                command: shown.trim().to_owned(),
                detail: format!("exit {}: {detail}", outcome.status),
            },
        ))
    }
    /// `uv lock --script server.py --check`: the lock is current.
    pub fn lock_check(&self, script: &Path) -> io::Result<()> {
        self.command(
            &["lock", "--script"],
            script,
            &["--check"],
            environment(&[], &[]),
            LOCK_TIMEOUT,
        )
    }
    /// `uv sync --script server.py --locked --no-build`, into `environment` when given (an
    /// active virtual environment) and else into the script's own; `offline` uses only uv's
    /// cache.
    pub fn sync(&self, script: &Path, venv: Option<&Path>, offline: bool) -> io::Result<()> {
        let mut tail = vec!["--locked", "--no-build"];
        if venv.is_some() {
            tail.push("--active");
        }
        if offline {
            tail.push("--offline");
        }
        let environment = match venv {
            Some(venv) => environment(&[("VIRTUAL_ENV", venv)], &["UV_PROJECT_ENVIRONMENT"]),
            None => environment(&[], &["VIRTUAL_ENV"]),
        };
        self.command(
            &["sync", "--script"],
            script,
            &tail,
            environment,
            SYNC_TIMEOUT,
        )
    }
    /// Start the server with `uv run --script --frozen --no-build` and ask it for
    /// `initialize` and `tools/list`; the number of tools it lists.
    pub fn probe(&self, script: &Path, cwd: &Path) -> io::Result<usize> {
        let argv = ["run", "--script", "--frozen", "--no-build", "--offline"]
            .into_iter()
            .map(OsString::from)
            .chain([script.as_os_str().to_owned()])
            .collect();
        let request = self.request(argv, cwd, environment(&[], &["VIRTUAL_ENV"]));
        let context = self.context(PROBE_TIMEOUT);
        blocking(move || probe(request, context))
    }
}

async fn probe(request: graphit_process::Request, context: SnapshotContext) -> io::Result<usize> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    let mut child = graphit_process::spawn_piped(&request, graphit_process::Isolation::None)
        .map_err(io::Error::from)?;
    let mut stdin = child.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?;
    let stdout = child.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
    let mut stderr = child.stderr.take().ok_or(io::ErrorKind::BrokenPipe)?;
    let diagnostics = tokio::spawn(async move {
        let mut kept = Vec::new();
        let mut buffer = [0u8; 8192];
        while let Ok(read) = stderr.read(&mut buffer).await {
            if read == 0 {
                break;
            }
            kept.extend_from_slice(&buffer[..read]);
            if kept.len() > 2 * DIAGNOSTIC_BYTES {
                kept.drain(..kept.len() - DIAGNOSTIC_BYTES);
            }
        }
        kept
    });
    let conversation = async {
        let mut lines = BufReader::new(stdout.take(PROBE_OUTPUT_BYTES as u64)).lines();
        let mut answer = async |id: u64| -> io::Result<Value> {
            while let Some(line) = lines.next_line().await? {
                let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
                    continue;
                };
                if message.get("id") == Some(&json!(id)) && message.get("method").is_none() {
                    if let Some(error) = message.get("error") {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("the server answered request {id} with an error: {error}"),
                        ));
                    }
                    return message.get("result").cloned().ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("the server's answer to request {id} has no result"),
                        )
                    });
                }
            }
            Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the server closed its output before answering",
            ))
        };
        let send = async |stdin: &mut tokio::process::ChildStdin, message: Value| {
            let mut line = serde_json::to_vec(&message)?;
            line.push(b'\n');
            stdin.write_all(&line).await?;
            stdin.flush().await
        };
        send(
            &mut stdin,
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
                "protocolVersion":"2025-06-18","capabilities":{},
                "clientInfo":{"name":"graphit-hub-publish","version":env!("CARGO_PKG_VERSION")}}}),
        )
        .await?;
        let initialized = answer(1).await?;
        if initialized.get("protocolVersion").is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the server's initialize result has no protocolVersion",
            ));
        }
        send(
            &mut stdin,
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        )
        .await?;
        send(
            &mut stdin,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
        )
        .await?;
        let listed = answer(2).await?;
        let tools = listed
            .get("tools")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        if tools == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the server lists no tools: an MCP server artifact offers at least one",
            ));
        }
        Ok(tools)
    };
    let deadline = context.deadline().unwrap_or_else(Instant::now);
    let result = tokio::select! {
        result = conversation => result,
        () = tokio::time::sleep_until(deadline.into()) => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!("the server did not answer initialize and tools/list within {}s",
                PROBE_TIMEOUT.as_secs()),
        )),
        () = context.cancellation().cancelled() => Err(io::ErrorKind::Interrupted.into()),
    };
    drop(stdin);
    child.terminate().await;
    let stderr = diagnostics.await.unwrap_or_default();
    result.map_err(|error| {
        let detail = tail(&stderr);
        if detail.is_empty() {
            error
        } else {
            io::Error::new(error.kind(), format!("{error}; server stderr: {detail}"))
        }
    })
}

/// The full publication check of a project server folder; its description.
pub fn check_publication(folder: &Path, cwd: &Path, uv: &Uv) -> io::Result<String> {
    let checked = artifact::inspect(folder)?;
    uv.lock_check(&checked.script).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{error}; the lock is missing or stale: run `uv lock --script {SCRIPT}` in {}",
                folder.display()
            ),
        )
    })?;
    uv.sync(&checked.script, None, false)?;
    uv.probe(&checked.script, cwd)?;
    Ok(checked.description)
}

/// What a `mcp` publication reads when an agent of the project runs `<binary> mcp run <name>`
/// for the id's last segment: the server folder's two files, copied alone into a private
/// folder, and the description from the module docstring. `None` for other kinds and for a
/// config-only MCP server, which publishes from its resource as before.
pub(crate) fn publication_reader(
    paths: &ProjectPaths,
    kind: graphit_hub::ArtifactType,
    id: &graphit_hub::ArtifactId,
    policy: &graphit_hub::policy::HubResourcePolicy,
    original: &graphit_hub::policy::RequestContext<'_>,
) -> io::Result<Option<PublicationSource>> {
    read_publication(paths, kind, id, policy, original).map_err(failure)
}
/// A private copy of a server folder to publish, and its description.
pub(crate) type PublicationSource = (
    tempfile::TempDir,
    graphit_core::artifact_store::CapturedSourceReader,
    String,
);
fn read_publication(
    paths: &ProjectPaths,
    kind: graphit_hub::ArtifactType,
    id: &graphit_hub::ArtifactId,
    policy: &graphit_hub::policy::HubResourcePolicy,
    original: &graphit_hub::policy::RequestContext<'_>,
) -> io::Result<Option<PublicationSource>> {
    use graphit_core::artifact_store::{CapturedSourceReader, CopyPolicy, SourceReadLimits};
    if kind != graphit_hub::ArtifactType::Mcp {
        return Ok(None);
    }
    let name = id.basename();
    let folder = project_folder(paths).join(name);
    let has_folder = fs::symlink_metadata(&folder).is_ok();
    if artifact::validate_name(name).is_err() && !has_folder {
        return Ok(None);
    }
    match artifact::identify(paths.root(), name, paths.brand().binary_name())? {
        Identity::Server(_) => {}
        Identity::Absent | Identity::Config(_) if has_folder => {
            return Err(invalid(format!(
                "{} is not publishable: no agent of this project runs it. Run `{} mcp add {name}` \
                 to write its entries, then publish",
                folder.display(),
                paths.brand().binary_name()
            )));
        }
        Identity::Absent | Identity::Config(_) => return Ok(None),
    }
    original.check()?;
    let uv = Uv::locate(
        original.snapshot().required_deadline()?,
        original.cancellation(),
    )?;
    let description = check_publication(&folder, paths.root(), &uv)?;
    original.check()?;
    let owner = tempfile::Builder::new()
        .prefix("hub-mcp-server-")
        .tempdir()?;
    for file in [SCRIPT, LOCK] {
        fs::copy(folder.join(file), owner.path().join(file))?;
    }
    let reader = CapturedSourceReader::capture(
        owner.path(),
        graphit_fs::NodeKind::Directory,
        &policy.snapshot_policy(CopyPolicy::RejectEntryLinks, [])?,
        SourceReadLimits::new(64 * 1024, 64 * 1024, policy.copy().total_file_bytes_limit())?,
        std::sync::Arc::clone(original.snapshot()),
    )?;
    Ok(Some((owner, reader, description)))
}

/// Whether an artifact payload is a server folder (only `server.py` and its lock).
pub fn is_server_payload(directory: &Path) -> bool {
    let Ok(entries) = fs::read_dir(directory) else {
        return false;
    };
    let mut names: Vec<_> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.file_name())
        .collect();
    names.sort();
    names == [OsString::from(SCRIPT), OsString::from(LOCK)]
}

/// What installing a server folder changed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderChange {
    Created,
    Updated,
    Unchanged,
}

fn same_files(left: &Path, right: &Path) -> io::Result<bool> {
    for file in [SCRIPT, LOCK] {
        let (Ok(a), Ok(b)) = (fs::read(left.join(file)), fs::read(right.join(file))) else {
            return Ok(false);
        };
        if a != b {
            return Ok(false);
        }
    }
    Ok(artifact::inspect(left).is_ok())
}

/// Install the server folder `parent/name` from `source`. The new folder is staged next to
/// the old one and synced into a private environment; only when that sync succeeds is it
/// swapped in and its own environment created from uv's cache. A folder that is neither the
/// new release nor `previous` (the release installed before) is a conflict: nothing changes;
/// a `previous` that is `source` itself (a local folder installed by link) replaces it.
pub fn install_folder(
    parent: &Path,
    name: &str,
    source: &Path,
    previous: Option<&Path>,
    uv: &Uv,
) -> io::Result<FolderChange> {
    artifact::validate_name(name)?;
    artifact::inspect(source)?;
    let destination = parent.join(name);
    let exists = match fs::symlink_metadata(&destination) {
        Ok(_) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    if exists && same_files(&destination, source)? {
        uv.sync(&destination.join(SCRIPT), None, false)?;
        return Ok(FolderChange::Unchanged);
    }
    // A local source is edited in place: its previous release is the folder itself.
    let replaceable = match previous {
        Some(previous) if previous == source => true,
        Some(previous) => same_files(&destination, previous)?,
        None => false,
    };
    if exists && !replaceable {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!(
                "{} exists and is not the release installed before; remove or rename it first",
                destination.display()
            ),
        ));
    }
    let created_parent = !parent.exists();
    fs::create_dir_all(parent)?;
    let cleanup_parent = || {
        if created_parent {
            let _ = fs::remove_dir(parent);
        }
    };
    let staged = (|| -> io::Result<tempfile::TempDir> {
        let staging = tempfile::Builder::new()
            .prefix(&format!(".{name}.staging-"))
            .tempdir_in(parent)?;
        for file in [SCRIPT, LOCK] {
            fs::copy(source.join(file), staging.path().join(file))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(staging.path().join(file), fs::Permissions::from_mode(0o644))?;
            }
        }
        let venv = tempfile::Builder::new()
            .prefix("graphit-mcp-staging-")
            .tempdir()?;
        uv.sync(
            &staging.path().join(SCRIPT),
            Some(&venv.path().join("venv")),
            false,
        )?;
        Ok(staging)
    })();
    let staging = match staged {
        Ok(staging) => staging,
        Err(error) => {
            cleanup_parent();
            return Err(error);
        }
    };
    let backup = if exists {
        let backup = parent.join(format!(
            ".{name}.previous-{}",
            staging
                .path()
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.rsplit('-').next())
                .unwrap_or("old")
        ));
        fs::rename(&destination, &backup)?;
        Some(backup)
    } else {
        None
    };
    let staged = staging.keep();
    if let Err(error) = fs::rename(&staged, &destination) {
        let _ = fs::remove_dir_all(&staged);
        if let Some(backup) = &backup {
            fs::rename(backup, &destination)?;
        }
        cleanup_parent();
        return Err(error);
    }
    if let Err(error) = uv.sync(&destination.join(SCRIPT), None, true) {
        let _ = fs::remove_dir_all(&destination);
        match &backup {
            Some(backup) => fs::rename(backup, &destination)?,
            None => cleanup_parent(),
        }
        return Err(error);
    }
    if let Some(backup) = backup {
        fs::remove_dir_all(backup)?;
    }
    Ok(if exists {
        FolderChange::Updated
    } else {
        FolderChange::Created
    })
}

/// Remove an installed server folder; absent is fine.
pub fn remove_folder(parent: &Path, name: &str) -> io::Result<bool> {
    artifact::validate_name(name)?;
    let folder = parent.join(name);
    match fs::remove_dir_all(&folder) {
        Ok(()) => {
            // The parent goes with its last server.
            if fs::read_dir(parent).is_ok_and(|mut entries| entries.next().is_none()) {
                let _ = fs::remove_dir(parent);
            }
            Ok(true)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests;
