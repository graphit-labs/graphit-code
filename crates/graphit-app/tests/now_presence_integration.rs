#![cfg(target_os = "linux")]
//! Compiled Runtime consumers: two Runtimes keep their own PROJECT Now heads and shut down cleanly.
use crate::finite_cli::FiniteOutput;
use graphit_core::{
    brand::Brand,
    config::ConfigSnapshot,
    file_lock::Cancellation,
    installation_identity::InstallationIdentityStore,
    project_identity::{ProjectId, ProjectIdentityStore, ProjectMetadata},
    project_paths::{InstallationPaths, ProjectPaths},
};
use graphit_hub::policy::HubResourcePolicy;
use rmcp::{ServiceExt, model::CallToolRequestParams};
use rustix::process::{Pid, Signal};
use serde_json::{Value, json};
use std::{
    fs, io,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;
const WAIT: Duration = Duration::from_secs(60);

struct SeededTasks {
    ids: Vec<String>,
}

struct Installation {
    temporary: tempfile::TempDir,
    paths: InstallationPaths,
    project: ProjectPaths,
    project_id: ProjectId,
    version: String,
}
impl Installation {
    fn new(name: &str, version: &str) -> Result<Self> {
        let temporary = tempfile::tempdir()?;
        let paths = InstallationPaths::resolve(
            Brand::new(env!("GRAPHIT_COMPILED_BUILD_BRAND"))?,
            temporary.path(),
            None,
            Some(&temporary.path().join("installation")),
        )?;
        // The daemon admits only a private installation root.
        drop(graphit_fs::create_private_directory(paths.root())?);
        let root = temporary.path().join("project");
        fs::create_dir(&root)?;
        // The stdio proxy maintains the actual checkout before selecting a
        // requested view. Seed the branch that the runtime is meant to serve.
        let git = |args: &[&str]| -> io::Result<()> {
            let path = std::env::var_os("PATH").unwrap_or_default();
            let mut command =
                Command::new(which::which_in("git", Some(&path), &root).map_err(io::Error::other)?);
            let command = command
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap_or_default())
                .env("HOME", temporary.path())
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .current_dir(&root)
                .args(args);
            let output = std::thread::scope(|scope| {
                scope.spawn(|| command.finite_output()).join().unwrap()
            })?;
            if !output.status.success() {
                return Err(io::Error::other(format!(
                    "Git fixture {args:?}: {}",
                    String::from_utf8_lossy(&output.stderr)
                )));
            }
            Ok(())
        };
        git(&["init", "-b", "main", "--template="])?;
        git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "--allow-empty",
            "-m",
            "initial",
        ])?;
        git(&["switch", "-c", version])?;
        let project = ProjectPaths::at(&root, &paths)?;
        let project_id = ProjectIdentityStore::at(&project)
            .writer(Duration::from_secs(5), &Cancellation::default())?
            .ensure(&ProjectMetadata::new(name)?)?
            .id();
        Ok(Self {
            temporary,
            paths,
            project,
            project_id,
            version: version.into(),
        })
    }
    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_graphit"));
        command
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.temporary.path())
            .current_dir(self.project.root())
            .arg("--global-dir")
            .arg(self.paths.root())
            .args([
                "--project-version",
                &self.version,
                "-c",
                "agent=codex",
                "-c",
                "modules.ast=false",
                "-c",
                "broker.allow_loopback_http=true",
            ]);
        command
    }
    async fn daemon(&self) -> Result<Runtime> {
        let log = self.temporary.path().join("runtime.log");
        let child = self
            .command()
            .args(["daemon", "foreground"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(fs::File::create(&log)?)
            .spawn()?;
        let mut runtime = Runtime { child, log };
        let until = Instant::now() + WAIT;
        loop {
            if let Some(status) = runtime.child.try_wait()? {
                return Err(format!(
                    "Runtime startup exited {status}: {}",
                    fs::read_to_string(&runtime.log)?
                )
                .into());
            }
            if self.paths.root().join("daemon/mcp.json").exists() {
                break;
            }
            if Instant::now() >= until {
                return Err("Runtime discovery not ready".into());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok(runtime)
    }
    async fn call(&self, name: &str, mut arguments: Value) -> Result<Value> {
        // Task writes are catalogue tools on `/mcp` (JSON delivery for this client); Now is a
        // CLI operation on the admin mount (JSON).
        let catalog = name.starts_with("graphit_task_");
        if catalog {
            let root = self
                .project
                .root()
                .to_str()
                .ok_or("project root is not UTF-8")?;
            arguments["project"] = json!(format!("{root}@{}", self.version));
        }
        let Value::Object(arguments) = arguments else {
            return Err("MCP arguments must be an object".into());
        };
        use rmcp::transport::{
            StreamableHttpClientTransport,
            streamable_http_client::StreamableHttpClientTransportConfig,
        };
        let discovery: Value =
            serde_json::from_slice(&fs::read(self.paths.root().join("daemon/mcp.json"))?)?;
        let address: std::net::SocketAddr = discovery["address"]
            .as_str()
            .ok_or("Runtime discovery address missing")?
            .parse()?;
        let policy = HubResourcePolicy::resolve(&ConfigSnapshot::new(self.paths.brand(), [])?)?;
        let cancel = Cancellation::default();
        let original = policy.request_context(Instant::now(), &cancel)?;
        let mut headers = graphit_app::ast_source::runtime_headers(&self.paths, &original).await?;
        let mount = if catalog {
            headers.insert(
                reqwest::header::HeaderName::from_static("x-graphit-output"),
                reqwest::header::HeaderValue::from_static("json"),
            );
            "mcp"
        } else {
            "admin/mcp"
        };
        let sdk = ()
            .serve(StreamableHttpClientTransport::with_client(
                reqwest::Client::builder().no_proxy().build()?,
                StreamableHttpClientTransportConfig::with_uri(format!("http://{address}/{mount}"))
                    .custom_headers(headers),
            ))
            .await
            .map_err(|e| format!("MCP {name} initialize: {e}"))?;
        let result = tokio::time::timeout(
            WAIT,
            sdk.peer()
                .call_tool(CallToolRequestParams::new(name.to_owned()).with_arguments(arguments)),
        )
        .await
        .map_err(|e| format!("MCP {name} response: {e}"))?;
        sdk.cancel().await?;
        let result = result?;
        if result.is_error == Some(true) {
            let cause: String = result
                .content
                .iter()
                .filter_map(|c| c.as_text())
                .map(|c| c.text.as_str())
                .collect();
            return Err(format!(
                "MCP operation failed: {name}: {}",
                cause.replace(self.temporary.path().to_str().unwrap(), "<temporary>")
            )
            .into());
        }
        let text: String = result
            .content
            .iter()
            .filter_map(|c| c.as_text())
            .map(|c| c.text.as_str())
            .collect();
        Ok(serde_json::from_str(&text)?)
    }
    async fn seed_tasks(&self) -> Result<SeededTasks> {
        let session = self
            .call(
                "graphit_task_save",
                json!({"kind":"session","title":"Private integration session",
                    "description":"PRIVATE_SESSION_BODY"}),
            )
            .await?;
        let session_id = session["id"].as_str().ok_or("session id missing")?;
        let mut ids = Vec::new();
        for title in ["Café α", "Café β"] {
            let task = self
                .call(
                    "graphit_task_save",
                    json!({"kind":"task","session_id":session_id,"title":title,
                        "description":"PRIVATE_TASK_BODY"}),
                )
                .await?;
            let id = task["id"].as_str().ok_or("task id missing")?.to_owned();
            // In progress with an owner: an active head in Now.
            self.call("graphit_task_save", json!({"id":id,"status":"in_progress"}))
                .await?;
            ids.push(id);
        }
        Ok(SeededTasks { ids })
    }
    async fn local_now(&self) -> Result<Value> {
        self.call(
            "graphit_now",
            json!({"mode":"local","project_id":self.project_id,"version":self.version}),
        )
        .await
    }
    fn instance_id(&self) -> Result<String> {
        Ok(InstallationIdentityStore::new(&self.paths)?
            .load()?
            .unit_id()
            .ok_or("Runtime installation id missing")?
            .as_str()
            .into())
    }
    fn cleaned(&self) {
        assert!(!self.paths.root().join("daemon/mcp.json").exists());
        assert!(!self.paths.root().join("daemon/mcp.key").exists());
    }
}
struct Runtime {
    child: Child,
    log: std::path::PathBuf,
}
impl Runtime {
    async fn stop(&mut self, signal: Signal) -> Result {
        let pid = Pid::from_raw(i32::try_from(self.child.id())?).ok_or("invalid Runtime PID")?;
        rustix::process::kill_process(pid, signal)?;
        let until = Instant::now() + WAIT;
        loop {
            if let Some(status) = self.child.try_wait()? {
                assert_eq!(
                    status.code(),
                    Some(130),
                    "Runtime failed: {}",
                    fs::read_to_string(&self.log)?
                );
                return Ok(());
            }
            if Instant::now() >= until {
                return Err("Runtime did not join after signal".into());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn private_heads(now: &Value, installation: &Installation, ids: &[String]) {
    assert_eq!(now["project_id"], json!(installation.project_id));
    let section = &now["sections"]["tasks"];
    assert_eq!(section["availability"], "available");
    assert_eq!(section["total"], ids.len());
    assert_eq!(section["has_more"], false);
    let observed: Vec<_> = section["items"]
        .as_array()
        .expect("task heads")
        .iter()
        .map(|v| v["id"].as_str().expect("task head id"))
        .collect();
    for id in ids {
        assert!(observed.contains(&id.as_str()));
    }
    let wire = now.to_string();
    for private in [
        "PRIVATE_TASK_BODY",
        "PRIVATE_SESSION_BODY",
        installation.temporary.path().to_str().unwrap(),
    ] {
        assert!(!wire.contains(private), "Now leaked private data");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compiled_two_runtime_projects_versions_native_heads_and_owned_shutdown() -> Result {
    let a = Installation::new("integration-a", "feature/ação")?;
    let b = Installation::new("integration-b", "release/β")?;
    assert_ne!(a.project_id, b.project_id);
    let mut first = a.daemon().await?;
    let mut second = b.daemon().await?;
    assert_ne!(first.child.id(), second.child.id());
    assert_ne!(a.instance_id()?, b.instance_id()?);
    let a_ids = a.seed_tasks().await?.ids;
    let b_ids = b.seed_tasks().await?.ids;
    let now_a = a.local_now().await?;
    let now_b = b.local_now().await?;
    private_heads(&now_a, &a, &a_ids);
    private_heads(&now_b, &b, &b_ids);
    for id in &b_ids {
        assert!(!now_a.to_string().contains(id));
    }
    first.stop(Signal::TERM).await?;
    a.cleaned();
    assert!(
        second.child.try_wait()?.is_none(),
        "sibling Runtime was stopped"
    );
    private_heads(&b.local_now().await?, &b, &b_ids);
    second.stop(Signal::INT).await?;
    b.cleaned();
    Ok(())
}
