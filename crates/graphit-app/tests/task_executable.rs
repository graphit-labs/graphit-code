#![cfg(target_os = "linux")]
//! The compiled Task and Memory CLI against an actual daemon: find, get, save, note, export.
#[path = "task_executable/git_hooks.rs"]
mod git_hooks;
use graphit_app::foreground_source::ForegroundSource;
use graphit_core::{
    brand::Brand,
    config::{ConfigKey, ConfigSnapshot, ConfigStore},
    file_lock::Cancellation,
    project_identity::{ProjectIdentityStore, ProjectMetadata},
    project_paths::{InstallationPaths, ProjectPaths},
};
use graphit_daemon::project_bootstrap::ProjectBootstrapInput;
use graphit_hub::{NativeBinding, policy::HubResourcePolicy};
use serde_json::{Value, json};
use std::{
    fs, io,
    process::{Child, Command, Output, Stdio},
    time::{Duration, Instant},
};
type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

struct Fixture {
    temp: tempfile::TempDir,
    paths: InstallationPaths,
    projects: Vec<ProjectPaths>,
}
impl Fixture {
    /// Two registered projects; the first is a Git checkout with `main` and `feature`.
    async fn new() -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let brand = Brand::new(env!("GRAPHIT_COMPILED_BUILD_BRAND"))?;
        let paths = InstallationPaths::resolve(
            brand.clone(),
            temp.path(),
            None,
            Some(&temp.path().join("installation")),
        )?;
        let cancel = Cancellation::default();
        let mut projects = Vec::new();
        for name in ["current", "sibling"] {
            let root = temp.path().join(name);
            fs::create_dir(&root)?;
            let project = ProjectPaths::at(&root, &paths)?;
            ProjectIdentityStore::at(&project)
                .writer(Duration::from_secs(5), &cancel)?
                .ensure(&ProjectMetadata::new(name)?)?;
            projects.push(project);
        }
        let fixture = Self {
            temp,
            paths,
            projects,
        };
        fixture.git(&["init", "-b", "main"])?;
        fixture.commit("initial")?;
        fixture.git(&["branch", "feature"])?;
        let config = ConfigSnapshot::new(&brand, [])?;
        let policy = HubResourcePolicy::resolve(&config)?;
        let original = policy.request_context(Instant::now(), &cancel)?;
        let inputs = [
            (&fixture.projects[0], "main"),
            (&fixture.projects[0], "feature"),
            (&fixture.projects[1], ""),
        ]
        .map(|(project, explicit_version)| ProjectBootstrapInput {
            project,
            explicit_version,
            pin: None,
            detached_base: "",
        });
        let owner = ForegroundSource::start(
            &fixture.paths,
            &inputs,
            0,
            &config,
            NativeBinding::Codex,
            &original,
        )?;
        owner.shutdown().await?;
        ConfigStore::global(&fixture.paths)?.set(
            ConfigKey::new("agent")?,
            json!("codex"),
            Duration::from_secs(5),
            &cancel,
        )?;
        Ok(fixture)
    }
    fn git(&self, args: &[&str]) -> Result<String> {
        let output = Command::new("git")
            .args(args)
            .current_dir(self.projects[0].root())
            .output()?;
        if !output.status.success() {
            return Err(
                io::Error::other(String::from_utf8_lossy(&output.stderr).into_owned()).into(),
            );
        }
        Ok(String::from_utf8(output.stdout)?)
    }
    fn commit(&self, message: &str) -> Result<String> {
        let identity = [
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
        ];
        let args = [&identity[..], &["commit", "--allow-empty", "-m", message]].concat();
        self.git(&args)
    }
    /// The compiled CLI in the first checkout with an isolated installation.
    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_graphit"));
        command
            .current_dir(self.projects[0].root())
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.temp.path())
            .env("GRAPHIT_MODULES__AST", "false")
            .env(
                self.paths
                    .brand()
                    .environment_variable("GLOBAL_DIR")
                    .unwrap(),
                self.paths.root(),
            );
        command
    }
    fn output(&self, args: &[&str]) -> Result<Output> {
        Ok(self.command().arg("--json").args(args).output()?)
    }
    /// One successful `--json` command: its stdout as JSON, nothing on stderr.
    fn json(&self, args: &[&str]) -> Result<Value> {
        let output = self.output(args)?;
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stderr.is_empty(), "{args:?}");
        Ok(serde_json::from_slice(&output.stdout)?)
    }
    /// One failing `--json` command: exit 1, no stdout, `{error:{code,message}}` on stderr.
    fn error(&self, args: &[&str]) -> Result<Value> {
        let output = self.output(args)?;
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        let error: Value = serde_json::from_slice(&output.stderr)?;
        assert!(error["error"]["code"].is_string() && error["error"]["message"].is_string());
        Ok(error)
    }
    async fn daemon(&self) -> Result<Daemon> {
        let log = self.temp.path().join("daemon.log");
        let child = self
            .command()
            .args(["daemon", "foreground", "--project-version", "main"])
            .stdout(Stdio::null())
            .stderr(fs::File::create(&log)?)
            .spawn()?;
        let mut daemon = Daemon { child, log };
        let until = Instant::now() + Duration::from_secs(20);
        while !self.paths.root().join("daemon/mcp.json").exists() {
            if let Some(status) = daemon.child.try_wait()? {
                let log = fs::read_to_string(&daemon.log)?;
                return Err(io::Error::other(format!("daemon {status}: {log}")).into());
            }
            if Instant::now() >= until {
                return Err(io::Error::other("daemon discovery did not become ready").into());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok(daemon)
    }
}
struct Daemon {
    child: Child,
    log: std::path::PathBuf,
}
impl Daemon {
    async fn stop(mut self) -> Result {
        let pid = rustix::process::Pid::from_raw(i32::try_from(self.child.id())?)
            .ok_or("invalid daemon PID")?;
        rustix::process::kill_process(pid, rustix::process::Signal::INT)
            .map_err(io::Error::from)?;
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(status) = self.child.try_wait()? {
                assert_eq!(
                    status.code(),
                    Some(130),
                    "{}",
                    fs::read_to_string(&self.log)?
                );
                return Ok(());
            }
            if Instant::now() >= until {
                return Err(io::Error::other("daemon did not join on signal").into());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}
impl Drop for Daemon {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
fn id(value: &Value) -> &str {
    value["id"].as_str().expect("record id")
}
fn ids(page: &Value) -> Vec<&str> {
    page["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(id)
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn task_cli_finds_gets_saves_notes_and_exports() -> Result {
    let f = Fixture::new().await?;
    let daemon = f.daemon().await?;
    let session = f.json(&[
        "task",
        "save",
        "--kind",
        "session",
        "--title",
        "CLI session",
        "--description",
        "Compiled CLI",
        "--strategy",
        "One call per command",
    ])?;
    assert_eq!(session.as_object().unwrap().len(), 2, "{session}");
    let session = id(&session).to_owned();
    let task = f.json(&[
        "task",
        "save",
        "--kind",
        "task",
        "--session-id",
        &session,
        "--title",
        "Lean task",
        "--description",
        "Catalogue CLI",
        "--task-type",
        "TASK",
        "--priority",
        "1",
        "--acceptance",
        "find, get, save, note and export work",
        "--due-date",
        "2026-12-31",
    ])?;
    assert_eq!(task["status"], "open");
    let task = id(&task).to_owned();

    assert!(ids(&f.json(&["task", "find", "--kind", "task"])?).contains(&task.as_str()));
    assert!(ids(&f.json(&["task", "find", "Lean"])?).contains(&task.as_str()));
    assert!(ids(&f.json(&["task", "find", "--kind", "session"])?).contains(&session.as_str()));

    let note = f.json(&[
        "task",
        "note",
        &task,
        "Reached the daemon",
        "--next-step",
        "Complete",
    ])?;
    assert_eq!(id(&note), task);
    f.json(&[
        "task",
        "note",
        &task,
        "Keep calls lean",
        "--kind",
        "decision",
    ])?;
    let done = f.json(&["task", "save", "--id", &task, "--status", "completed"])?;
    assert_eq!(done["status"], "completed");
    let read = f.json(&["task", "get", &task, "--history", "--comments"])?;
    let text = read.to_string();
    for expected in [
        "Lean task",
        "Reached the daemon",
        "Keep calls lean",
        "completed",
        "2026-12-31",
    ] {
        assert!(text.contains(expected), "missing {expected}: {text}");
    }
    assert!(
        f.json(&["task", "get", &session])?
            .to_string()
            .contains(&task)
    );

    // Records follow the checkout's Git branch: `feature` does not see `main` records.
    let feature = f.json(&[
        "--project-version",
        "feature",
        "task",
        "find",
        "--kind",
        "task",
    ])?;
    assert!(!ids(&feature).contains(&task.as_str()));

    let dump = f.json(&["task", "export"])?;
    assert_eq!(ids(&json!({"items":dump["sessions"]})), [session.as_str()]);
    assert_eq!(ids(&json!({"items":dump["tasks"]})), [task.as_str()]);
    assert!(dump["tasks"][0].to_string().contains("Keep calls lean"));
    let file = f.temp.path().join("tasks.json");
    let output = f.output(&["task", "export", "--output", file.to_str().unwrap()])?;
    assert!(output.status.success() && output.stdout.is_empty());
    assert_eq!(serde_json::from_slice::<Value>(&fs::read(&file)?)?, dump);

    let error = f.error(&["task", "get", "00000000000000000000000000"])?;
    assert!(!error.to_string().contains("next"), "{error}");
    let human = f
        .command()
        .args(["task", "get", "00000000000000000000000000"])
        .output()?;
    assert_eq!(human.status.code(), Some(1));
    assert_eq!(String::from_utf8(human.stderr)?.lines().count(), 1);
    daemon.stop().await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn memory_cli_searches_gets_saves_and_deletes_in_both_scopes() -> Result {
    let f = Fixture::new().await?;
    let daemon = f.daemon().await?;
    let body = f.temp.path().join("memory.md");
    fs::write(&body, "Durable CLI memory.\nSecond line.")?;
    let saved = f.json(&[
        "memory",
        "save",
        "--title",
        "CLI memory",
        "--body-file",
        body.to_str().unwrap(),
        "--classification",
        "decision",
        "--tag",
        "cli",
        "--mandatory",
    ])?;
    assert_eq!(saved.as_object().unwrap().len(), 2, "{saved}");
    let memory = id(&saved).to_owned();
    let read = f.json(&["memory", "get", &memory])?;
    assert!(read.to_string().contains("Durable CLI memory."), "{read}");
    assert!(
        f.json(&["memory", "list", "--mandatory"])?
            .to_string()
            .contains(&memory)
    );
    assert!(
        f.json(&["memory", "search", "Durable"])?
            .to_string()
            .contains(&memory)
    );

    let changed = f.json(&[
        "memory",
        "save",
        "--id",
        &memory,
        "--important",
        "--title",
        "Renamed",
    ])?;
    assert!(changed["revision"].as_u64() > saved["revision"].as_u64());
    assert!(
        f.json(&["memory", "list", "--important"])?
            .to_string()
            .contains("Renamed")
    );
    let history = f.json(&["memory", "get", &memory, "--history"])?;
    assert!(history.to_string().contains("CLI memory"), "{history}");

    f.json(&["memory", "delete", &memory])?;
    assert!(!f.json(&["memory", "list"])?.to_string().contains(&memory));

    let user = f.json(&[
        "memory", "save", "--scope", "user", "--title", "Personal", "--body", "Mine",
    ])?;
    let user = id(&user).to_owned();
    assert!(
        f.json(&["memory", "list", "--scope", "user"])?
            .to_string()
            .contains(&user)
    );
    assert!(!f.json(&["memory", "list"])?.to_string().contains(&user));
    f.error(&["memory", "list", "--scope", "user", "--project", "current"])?;
    daemon.stop().await
}
