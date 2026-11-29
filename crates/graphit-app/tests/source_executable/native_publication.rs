//! Real CLI -> Runtime MCP -> local Source publication and local Hub installs.
use super::*;
use graphit_core::artifact_store::{ArtifactMode, ArtifactStore, PublicationScope};
use graphit_hub::ArtifactType;

const KNOWLEDGE_ONE: &str = "exportableword first literal body.";
const KNOWLEDGE_TWO: &str = "exportableword second literal body.";

/// The AST graph is queryable and Knowledge FTS finds `word`, which only the
/// current version of the published document contains (`first` or `second`).
async fn wait_productive_sources(f: &Fixture, word: &str) -> Result {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let graph = f
            .command()
            .env("GRAPHIT_MODULES__AST", "true")
            .args(["ast", "schema", "--project-version", "main"])
            .output()?;
        let knowledge = f
            .command()
            .env("GRAPHIT_MODULES__AST", "true")
            .args([
                "knowledge",
                "search",
                word,
                "--mode",
                "fts",
                "--project-version",
                "main",
            ])
            .output()?;
        let payload = serde_json::from_slice::<serde_json::Value>(&knowledge.stdout).ok();
        if graph.status.success()
            && knowledge.status.success()
            && payload.as_ref().is_some_and(|p| {
                p["native"]["state"] == "hits"
                    && p["native"]["hits"].as_array().is_some_and(|hits| {
                        hits.iter().any(|hit| hit["title"] == "Published Knowledge")
                    })
            })
        {
            return Ok(());
        }
        if Instant::now() >= until {
            return Err(io::Error::other(format!(
                "productive source publication did not reach Knowledge FTS for {word:?}: graph status: {}; stderr: {}; payload: {}; knowledge status: {}; stderr: {}; payload: {}; daemon: {}",
                graph.status,
                String::from_utf8_lossy(&graph.stderr),
                String::from_utf8_lossy(&graph.stdout),
                knowledge.status,
                String::from_utf8_lossy(&knowledge.stderr),
                String::from_utf8_lossy(&knowledge.stdout),
                fs::read_to_string(f._temp.path().join("daemon.log"))
                    .unwrap_or_else(|error| format!("unavailable: {error}"))
            ))
            .into());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn ast_daemon_without_compiler(f: &Fixture) -> Result<Command> {
    let git_path = f._temp.path().join("git-only-bin");
    fs::create_dir(&git_path)?;
    std::os::unix::fs::symlink(which::which("git")?, git_path.join("git"))?;
    let mut command = f.command();
    command
        .env("PATH", git_path)
        .env("GRAPHIT_MODULES__AST", "true")
        .args(["daemon", "foreground", "--project-version", "main"]);
    Ok(command)
}

/// The same productive AST prerequisite, isolated from remote Hub startup and shutdown.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compiled_native_ast_initial_source_publishes_before_remote_hub() -> Result {
    let f = Fixture::new().await?;
    fs::write(
        f.projects[0].root().join("initial.rs"),
        "pub fn initial() {}\n",
    )?;
    let cancel = Cancellation::default();
    for module in [
        "agents",
        "hooks",
        "memory",
        "knowledge",
        "embedding",
        "dream",
    ] {
        ConfigStore::global(&f.paths)?.set(
            ConfigKey::new(&format!("modules.{module}"))?,
            json!(false),
            Duration::from_secs(5),
            &cancel,
        )?;
    }
    let daemon = f.daemon_command(ast_daemon_without_compiler(&f)?).await?;
    let result: Result = async {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let graph = f.command().env("GRAPHIT_MODULES__AST", "true")
                .args(["ast", "schema", "--project-version", "main"]).output()?;
            if graph.status.success() {
                let schema:serde_json::Value=serde_json::from_slice(&graph.stdout)?;
                if schema["nodes"].as_array().is_some_and(|nodes|!nodes.is_empty()) { return Ok(()); }
            }
            if Instant::now() >= until {
                return Err(io::Error::other(format!("productive AST schema unavailable: status {}; stderr {}; payload {}; daemon {}",
                    graph.status,String::from_utf8_lossy(&graph.stderr),String::from_utf8_lossy(&graph.stdout),
                    fs::read_to_string(f._temp.path().join("daemon.log")).unwrap_or_else(|cause|cause.to_string()))).into());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }.await;
    let stopped = daemon.stop("-TERM").await;
    match (result, stopped) {
        (Err(primary), Err(cleanup)) => {
            Err(io::Error::other(format!("{primary}; Main stop failed: {cleanup}")).into())
        }
        (Err(primary), _) => Err(primary),
        (Ok(()), stopped) => stopped,
    }
}

/// Real Source watcher update, independent of remote publication and Broker startup.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compiled_native_knowledge_file_update_reaches_current_fts() -> Result {
    let f = Fixture::new().await?;
    fs::write(
        f.projects[0].root().join("initial.rs"),
        "pub fn initial() {}\n",
    )?;
    fs::create_dir(f.projects[0].root().join("docs"))?;
    let document = f.projects[0].root().join("docs/published.md");
    let body = |text: &str| {
        format!(
            "---\nid: published-note\ntitle: Published Knowledge\n---\n# Published Knowledge\n{text}\n"
        )
    };
    fs::write(&document, body(KNOWLEDGE_ONE))?;
    let cancel = Cancellation::default();
    for module in ["agents", "hooks", "memory", "embedding", "dream"] {
        ConfigStore::global(&f.paths)?.set(
            ConfigKey::new(&format!("modules.{module}"))?,
            json!(false),
            Duration::from_secs(5),
            &cancel,
        )?;
    }
    ConfigStore::global(&f.paths)?.set(
        ConfigKey::new("modules.knowledge")?,
        json!(true),
        Duration::from_secs(5),
        &cancel,
    )?;
    let daemon = f.daemon_command(ast_daemon_without_compiler(&f)?).await?;
    let result: Result = async {
        wait_productive_sources(&f, "first").await?;
        fs::write(&document, body(KNOWLEDGE_TWO))?;
        wait_productive_sources(&f, "second").await
    }
    .await;
    let stopped = daemon.stop("-TERM").await;
    match (result, stopped) {
        (Err(primary), Err(cleanup)) => {
            Err(io::Error::other(format!("{primary}; Main stop failed: {cleanup}")).into())
        }
        (Err(primary), _) => Err(primary),
        (Ok(()), stopped) => stopped,
    }
}

#[path = "native_publication/local_file_install.rs"]
mod local_file_install;
