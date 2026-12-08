//! Compiled CLI and MCP use a real local source and the actual PROJECT writer.
use super::*;
use graphit_hub::{
    InstallationTarget, SourceOrigin,
    registry::{HubRegistry, InstalledBackend, InstalledPayload},
};
const SKILL: &str = "fixture/local-skill";
const AGENT: &str = "fixture/local-agent";
const VERSION: &str = "release/one";
fn success(f: &Fixture, args: &[&str]) -> Result<serde_json::Value> {
    let output = f
        .command()
        .args(["--project-version", "main"])
        .args(args)
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "local install CLI failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ))
        .into());
    }
    let value: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(value["status"], "ok");
    Ok(value)
}
fn physical(
    f: &Fixture,
    kind: ArtifactType,
    id: &str,
) -> Result<(graphit_hub::registry::Installation, std::path::PathBuf)> {
    let project = &f.projects[0];
    let identity = ProjectIdentityStore::at(project)
        .load()?
        .ok_or("consumer identity")?;
    let policy = HubResourcePolicy::resolve(&ConfigSnapshot::new(
        f.paths.brand(),
        [HubResourcePolicy::distribution_defaults(f.paths.brand())?],
    )?)?;
    let registry = HubRegistry::project(project, &identity, policy.hub())?;
    let scope = PublicationScope::project(project, identity.id())?;
    let store = ArtifactStore::new(scope, policy.artifacts());
    let slot = store.publication_slot();
    let entry = registry
        .load()?
        .get_for_consumer(&slot, kind, id)
        .and_then(|entry| {
            entry.installations.iter().find(|entry| {
                entry.target == InstallationTarget::for_artifact(NativeBinding::Codex, kind)
            })
        })
        .cloned()
        .ok_or("missing local installation")?;
    let key = InstallationTarget::for_artifact(NativeBinding::Codex, kind).key(kind, id)?;
    let destination = store
        .load()?
        .ok_or("missing physical catalog")?
        .entries()
        .iter()
        .find(|entry| entry.key() == &key && entry.publication_slot() == slot)
        .ok_or("missing local physical entry")?
        .destination()
        .to_owned();
    Ok((entry, destination))
}
async fn denied_runtime(f: &Fixture, selection: serde_json::Value) -> Result {
    use rmcp::{
        model::ProtocolVersion,
        service::{ClientLifecycleMode, ClientServiceExt},
        transport::{
            StreamableHttpClientTransport,
            streamable_http_client::StreamableHttpClientTransportConfig,
        },
    };
    let discovery: serde_json::Value =
        serde_json::from_slice(&fs::read(f.paths.root().join("daemon/mcp.json"))?)?;
    let uri = format!(
        "http://{}/admin/mcp",
        discovery["address"].as_str().ok_or("discovery address")?
    );
    let mut headers = std::collections::HashMap::new();
    headers.insert(
        axum::http::header::AUTHORIZATION,
        axum::http::HeaderValue::from_static("Bearer invalid-runtime-fixture-credential"),
    );
    headers.insert(
        axum::http::HeaderName::from_static("x-graphit-auth-origin"),
        axum::http::HeaderValue::from_static("runtime"),
    );
    let client = ()
        .serve_with_lifecycle(
            StreamableHttpClientTransport::with_client(
                reqwest::Client::builder().no_proxy().build()?,
                StreamableHttpClientTransportConfig::with_uri(uri).custom_headers(headers),
            ),
            ClientLifecycleMode::Discover {
                preferred_versions: vec![ProtocolVersion::LATEST],
            },
        )
        .await?;
    let result: Result = async {
        let denied = client
            .peer()
            .call_tool(
                CallToolRequestParams::new("graphit_hub_install_local")
                    .with_arguments(selection.as_object().unwrap().clone()),
            )
            .await?;
        assert_eq!(denied.is_error, Some(true));
        let denied = denied
            .structured_content
            .ok_or("missing authority refusal")?;
        assert_eq!(
            denied["error"]["code"],
            "authentication_or_permission_denied"
        );
        let denied = client
            .peer()
            .call_tool(
                CallToolRequestParams::new("graphit_sync").with_arguments(
                    json!({"project_dir":f.projects[0].root()})
                        .as_object()
                        .unwrap()
                        .clone(),
                ),
            )
            .await?;
        assert_eq!(denied.is_error, Some(true));
        let denied = denied.structured_content.ok_or("sync authority refusal")?;
        assert_eq!(
            denied["error"]["code"],
            "authentication_or_permission_denied"
        );
        Ok(())
    }
    .await;
    let cleanup: Result = client.cancel().await.map(|_| ()).map_err(Into::into);
    result.and(cleanup)
}
async fn mcp_agent(f: &Fixture, source: &std::path::Path, producer: &str) -> Result {
    let selection = json!({"source_dir":source,"producer":producer,"artifact_type":"agent","id":AGENT,"version":VERSION,"project_dir":f.projects[0].root(),"project_version":"main","binding":"codex","alias":"local-worker","mode":"copy"});
    let canonical_agent = fs::read(source.join("AGENT.md"))?;
    let mut denied_selection = selection.clone();
    denied_selection["source_dir"] = source
        .join("missing-source")
        .to_string_lossy()
        .as_ref()
        .into();
    denied_runtime(f, denied_selection).await?;
    let (kind, root) = (ArtifactType::Agent, f.projects[0].root());
    for (field, value) in [
        ("global", json!(true)),
        ("project_version", json!("not-monitored")),
    ] {
        let mut invalid = selection.clone();
        invalid[field] = value;
        invalid["source_dir"] = source
            .join("missing-source")
            .to_string_lossy()
            .as_ref()
            .into();
        let denied = admin_call(&f.paths, "graphit_hub_install_local", invalid).await?;
        assert_eq!(denied.is_error, Some(true));
        let denied = denied
            .structured_content
            .ok_or("missing selection refusal")?;
        assert_ne!(
            denied["error"]["code"], "artifact_not_found",
            "selection must fail before reading a missing source"
        );
        assert!(physical(f, kind, AGENT).is_err());
    }
    // Generated/rendered publications have only their effective destination;
    // no retained payload exists to serve as a symlink target.
    let mut linked = selection.clone();
    linked["mode"] = "link".into();
    let refused = admin_call(&f.paths, "graphit_hub_install_local", linked).await?;
    assert_eq!(refused.is_error, Some(true));
    let refused = refused
        .structured_content
        .ok_or("missing linked publication refusal")?;
    assert_eq!(refused["error"]["code"], "invalid_arguments");
    assert!(physical(f, kind, AGENT).is_err());
    assert_eq!(fs::read(source.join("AGENT.md"))?, canonical_agent);
    let installed = admin_call(&f.paths, "graphit_hub_install_local", selection.clone()).await?;
    assert_ne!(
        installed.is_error,
        Some(true),
        "{:?}",
        installed.structured_content
    );
    assert_eq!(
        installed.structured_content.ok_or("missing local result")?["status"],
        "ok"
    );
    let (entry, destination) = physical(f, kind, AGENT)?;
    assert_eq!(entry.original_source.origin(), SourceOrigin::LocalLink);
    assert_eq!(entry.original_source.directory().as_path(), source);
    assert!(matches!(
        entry.backend,
        InstalledBackend::Physical {
            mode: ArtifactMode::Copy(_),
            ..
        }
    ));
    assert!(matches!(entry.payload, InstalledPayload::Derived(_)));
    let body = fs::read_to_string(&destination)?;
    assert!(body.contains("local agent rendered"));
    assert!(!body.contains("{{brand}}"));
    assert!(fs::symlink_metadata(&destination)?.file_type().is_file());
    let project = format!("{}@main", root.display());
    let removed = catalog_call(
        &f.paths,
        "graphit_hub_install",
        json!({"action":"remove","type":"agent","id":AGENT,"version":VERSION,"project":project}),
    )
    .await?;
    assert_ne!(removed.is_error, Some(true), "{removed:?}");
    assert!(!destination.try_exists()?);
    assert_eq!(fs::read(source.join("AGENT.md"))?, canonical_agent);
    Ok(())
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compiled_local_hub_install_reapplies_and_removes_without_touching_source() -> Result {
    let f = Fixture::new().await?;
    for module in [
        "agents",
        "hooks",
        "memory",
        "ast",
        "knowledge",
        "embedding",
        "dream",
    ] {
        ConfigStore::global(&f.paths)?.set(
            ConfigKey::new(&format!("modules.{module}"))?,
            json!(false),
            Duration::from_secs(5),
            &Cancellation::default(),
        )?;
    }
    let skill = f._temp.path().join("canonical-skill");
    let agent = f._temp.path().join("canonical-agent");
    fs::create_dir_all(skill.join("assets"))?;
    fs::create_dir(&agent)?;
    let skill = fs::canonicalize(skill)?;
    let agent = fs::canonicalize(agent)?;
    fs::write(
        skill.join("SKILL.md"),
        "---\nname: local-skill\ndescription: Local canonical instructions\n---\nfirst {{brand}} local instructions\n",
    )?;
    fs::write(skill.join("assets/companion.txt"), "companion one")?;
    fs::write(
        agent.join("AGENT.md"),
        "---\nname: local-worker\ndescription: Canonical local worker\nread_only: true\n---\nlocal agent rendered {{brand}}\n",
    )?;
    let producer = ProjectIdentityStore::at(&f.projects[1])
        .load()?
        .ok_or("producer identity")?
        .id()
        .to_string();
    let daemon = f.daemon(&["--project-version", "main"]).await?;
    let result: Result = async {
        let selected_source = skill.join("..").join(skill.file_name().ok_or("source directory name")?);
        let source = selected_source.to_str().ok_or("source UTF8")?;
        let project = f.projects[0].root().to_str().ok_or("project UTF8")?;
        let args = ["hub","install-local","--source-dir",source,"--producer",&producer,"--kind","skill","--id",SKILL,"--version",VERSION,"--agent","codex"];
        let installed = success(&f, &[&args[..], &["--alias","local-alias"]].concat())?;
        assert_eq!(installed["source"], "local");
        let (entry, destination) = physical(&f, ArtifactType::Skill, SKILL)?;
        assert_eq!(entry.original_source.origin(), SourceOrigin::LocalLink);
        assert_eq!(entry.original_source.producer().to_string(), producer);
        assert_eq!(entry.original_source.directory().as_path(), skill);
        assert_eq!(entry.original_source.version().as_str(), VERSION);
        assert_eq!(entry.alias.as_deref(), Some("local-alias"));
        assert!(matches!(entry.backend, InstalledBackend::Physical { mode: ArtifactMode::Copy(_), .. }));
        assert!(fs::read_to_string(destination.join("SKILL.md"))?.contains(&format!("first {} local instructions", f.paths.brand().key())));
        assert_eq!(fs::read_to_string(destination.join("assets/companion.txt"))?, "companion one");
        fs::write(skill.join("SKILL.md"), "---\nname: local-skill\ndescription: Updated canonical instructions\n---\nsecond {{brand}} local instructions\n")?;
        fs::write(skill.join("assets/companion.txt"), "companion two")?;
        let synced = success(&f, &["hub", "sync", "--agent", "codex"])?;
        assert_eq!(synced["operation"], "sync");
        assert_eq!(synced["items"].as_array().ok_or("synced local artifacts")?.len(), 1);
        let (entry, reapplied) = physical(&f, ArtifactType::Skill, SKILL)?;
        assert_eq!(entry.alias.as_deref(), Some("local-alias"));
        assert_eq!(reapplied, destination);
        assert!(fs::read_to_string(destination.join("SKILL.md"))?.contains(&format!("second {} local instructions", f.paths.brand().key())));
        assert_eq!(fs::read_to_string(destination.join("assets/companion.txt"))?, "companion two");
        let rule = f._temp.path().join("canonical-rule");
        fs::create_dir_all(&rule)?;
        fs::write(rule.join("RULE.md"), "Local rule original, not a SkillDescriptor")?;
        success(&f, &["hub","install-local","--source-dir",rule.to_str().ok_or("rule path")?,"--producer",&producer,"--kind","rule","--id","fixture/local-rule","--version",VERSION,"--project-dir",project,"--agent","codex"])?;
        let synced = success(&f, &["hub","sync","--agent","codex"])?;
        assert_eq!(synced["items"].as_array().ok_or("original FILE sync items")?.len(), 2);
        assert!(synced["items"].as_array().unwrap().iter().all(|item| item["status"] == "ok"));
        success(&f, &["hub","remove","--type","skill","--id",SKILL,"--version",VERSION,"--project",project])?;
        assert!(!destination.exists());
        assert!(skill.join("SKILL.md").exists());
        assert_eq!(fs::read_to_string(skill.join("assets/companion.txt"))?, "companion two");
        mcp_agent(&f, &agent, &producer).await?;
        fs::create_dir_all(&destination)?;
        fs::write(destination.join("foreign.txt"), "must remain")?;
        let refused = f.command().args(["--project-version","main"]).args(args).args(["--alias", "local-alias"]).output()?;
        assert!(!refused.status.success());
        assert_eq!(fs::read_to_string(destination.join("foreign.txt"))?, "must remain");
        Ok(())
    }.await;
    let stopped = daemon.stop("-TERM").await;
    match (result, stopped) {
        (Err(primary), Err(cleanup)) => {
            Err(io::Error::other(format!("{primary}; daemon cleanup: {cleanup}")).into())
        }
        (Err(primary), _) => Err(primary),
        (Ok(()), stopped) => stopped,
    }
}

const HOOK: &str = "fixture/lint.pre-commit.sh";

fn githooks(f: &Fixture) -> Result<serde_json::Value> {
    Ok(ConfigStore::project(&f.projects[0])?
        .load()?
        .get::<serde_json::Value>(&ConfigKey::new("githooks")?)?
        .unwrap_or_default())
}

fn registered(f: &Fixture, event: &str) -> Result<bool> {
    let key = format!("hook.{}--{event}.command", f.paths.brand().key());
    Ok(Fixture::git(f._temp.path(), f.projects[0].root())
        .args(["config", "--local", "--get", &key])
        .output()?
        .status
        .success())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compiled_hook_artifact_installs_runs_from_githooks_updates_and_removes() -> Result {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new().await?;
    for module in [
        "agents",
        "hooks",
        "memory",
        "task",
        "ast",
        "knowledge",
        "embedding",
        "dream",
    ] {
        ConfigStore::global(&f.paths)?.set(
            ConfigKey::new(&format!("modules.{module}"))?,
            json!(false),
            Duration::from_secs(5),
            &Cancellation::default(),
        )?;
    }
    // An entry the user wrote stays first and untouched.
    ConfigStore::project(&f.projects[0])?.set(
        ConfigKey::new("githooks")?,
        json!({"pre-commit":["make lint"]}),
        Duration::from_secs(5),
        &Cancellation::default(),
    )?;
    let source = f._temp.path().join("canonical-hook");
    fs::create_dir(&source)?;
    let source = fs::canonicalize(source)?;
    let script = source.join("lint.pre-commit.sh");
    fs::write(&script, "#!/bin/sh\necho one\n")?;
    fs::set_permissions(&script, fs::Permissions::from_mode(0o644))?;
    let producer = ProjectIdentityStore::at(&f.projects[1])
        .load()?
        .ok_or("producer identity")?
        .id()
        .to_string();
    let root = f.projects[0]
        .root()
        .to_str()
        .ok_or("project UTF8")?
        .to_owned();
    let installed = f.projects[0]
        .root()
        .join(f.paths.brand().directory())
        .join("hooks/lint.pre-commit.sh");
    let command = format!(
        "bash ./{}/hooks/lint.pre-commit.sh",
        f.paths.brand().directory()
    );
    let daemon = f.daemon(&["--project-version", "main"]).await?;
    let result: Result = async {
        let source_dir = source.to_str().ok_or("source UTF8")?;
        let install = ["hub", "install-local", "--source-dir", source_dir, "--producer", &producer,
            "--kind", "hook", "--id", HOOK, "--version", VERSION, "--project-dir", &root];
        // The name must end in a Git event.
        let unnamed = f.command().args(["--project-version", "main"])
            .args(["hub", "install-local", "--source-dir", source_dir, "--producer", &producer,
                "--kind", "hook", "--id", "fixture/lint", "--version", VERSION, "--project-dir", &root])
            .output()?;
        assert!(!unnamed.status.success());
        assert!(!installed.exists());

        success(&f, &install)?;
        assert_eq!(fs::read_to_string(&installed)?, "#!/bin/sh\necho one\n");
        assert_ne!(fs::metadata(&installed)?.permissions().mode() & 0o111, 0);
        assert_eq!(githooks(&f)?, json!({"pre-commit":["make lint", command]}));
        assert!(registered(&f, "pre-commit")?);
        let (entry, destination) = physical(&f, ArtifactType::Hook, HOOK)?;
        assert_eq!(entry.target, InstallationTarget::Checkout);
        assert_eq!(destination, installed);

        // Sync reapplies the source in place and keeps exactly one entry.
        fs::write(&script, "#!/bin/sh\necho two\n")?;
        success(&f, &["hub", "sync", "--project-dir", &root])?;
        assert_eq!(fs::read_to_string(&installed)?, "#!/bin/sh\necho two\n");
        assert_eq!(githooks(&f)?, json!({"pre-commit":["make lint", command]}));

        // A local edit is a conflict, never overwritten.
        fs::write(&installed, "#!/bin/sh\necho mine\n")?;
        fs::write(&script, "#!/bin/sh\necho three\n")?;
        let conflict = f.command().args(["--project-version", "main"])
            .args(["hub", "sync", "--project-dir", &root]).output()?;
        assert!(!conflict.status.success());
        assert_eq!(fs::read_to_string(&installed)?, "#!/bin/sh\necho mine\n");
        fs::write(&installed, "#!/bin/sh\necho two\n")?;

        let project = format!("{root}@main");
        let removed = catalog_call(&f.paths, "graphit_hub_install",
            json!({"action":"remove","type":"hook","id":HOOK,"version":VERSION,"project":project})).await?;
        assert_ne!(removed.is_error, Some(true), "{removed:?}");
        assert!(!installed.exists());
        assert_eq!(githooks(&f)?, json!({"pre-commit":["make lint"]}));
        assert!(registered(&f, "pre-commit")?);

        // Forget hands the file and its entry to the user.
        success(&f, &install)?;
        success(&f, &["hub", "forget", "--kind", "hook", "--id", HOOK, "--project-dir", &root])?;
        assert!(installed.exists());
        assert!(physical(&f, ArtifactType::Hook, HOOK).is_err());
        assert_eq!(githooks(&f)?, json!({"pre-commit":["make lint", command]}));

        // The last entry of an event takes the event and, when empty, `githooks` with it.
        let push = f._temp.path().join("canonical-push");
        fs::create_dir(&push)?;
        fs::write(push.join("check.pre-push.sh"), "#!/bin/sh\n")?;
        ConfigStore::project(&f.projects[0])?.unset(
            ConfigKey::new("githooks")?, Duration::from_secs(5), &Cancellation::default())?;
        success(&f, &["hub", "install-local", "--source-dir", push.to_str().ok_or("push UTF8")?,
            "--producer", &producer, "--kind", "hook", "--id", "fixture/check.pre-push.sh",
            "--version", VERSION, "--project-dir", &root])?;
        assert!(registered(&f, "pre-push")?);
        let removed = catalog_call(&f.paths, "graphit_hub_install",
            json!({"action":"remove","type":"hook","id":"fixture/check.pre-push.sh","version":VERSION,"project":project})).await?;
        assert_ne!(removed.is_error, Some(true), "{removed:?}");
        assert_eq!(githooks(&f)?, serde_json::Value::Null);
        assert!(!registered(&f, "pre-push")?);
        Ok(())
    }.await;
    let stopped = daemon.stop("-TERM").await;
    match (result, stopped) {
        (Err(primary), Err(cleanup)) => {
            Err(io::Error::other(format!("{primary}; daemon cleanup: {cleanup}")).into())
        }
        (Err(primary), _) => Err(primary),
        (Ok(()), stopped) => stopped,
    }
}

const MCP_SERVER: &str = r#"# /// script
# requires-python = ">=3.8"
# dependencies = []
# ///
"""Echo tools, first release."""
import json
import sys

for line in sys.stdin:
    message = json.loads(line)
    if "id" not in message:
        continue
    if message["method"] == "initialize":
        result = {"protocolVersion": message["params"]["protocolVersion"],
                  "capabilities": {"tools": {}}, "serverInfo": {"name": "echo", "version": "1"}}
    else:
        result = {"tools": [{"name": "echo", "inputSchema": {"type": "object"}}]}
    print(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": result}), flush=True)
"#;

/// Whether this project records an installation of the MCP artifact `id`.
fn recorded(f: &Fixture, id: &str) -> Result<bool> {
    let listed = f
        .command()
        .args(["--project-version", "main"])
        .args(["hub", "search", "--type", "mcp"])
        .output()?;
    if !listed.status.success() {
        return Err(io::Error::other(String::from_utf8_lossy(&listed.stderr).into_owned()).into());
    }
    Ok(String::from_utf8_lossy(&listed.stdout).contains(&format!("\"{id}\"")))
}

/// A server folder with its lock, written by the real uv in the fixture's own cache.
fn mcp_server_source(f: &Fixture, name: &str, script: &str) -> Result<std::path::PathBuf> {
    let source = f._temp.path().join(name);
    fs::create_dir(&source)?;
    let source = fs::canonicalize(source)?;
    fs::write(source.join("server.py"), script)?;
    let locked = Command::new("uv")
        .args(["lock", "--quiet", "--script"])
        .arg(source.join("server.py"))
        .env("UV_CACHE_DIR", f._temp.path().join(".cache/uv"))
        .status()?;
    assert!(locked.success());
    Ok(source)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compiled_mcp_server_artifact_syncs_before_it_installs_updates_and_removes() -> Result {
    let f = Fixture::new().await?;
    for module in [
        "agents",
        "hooks",
        "memory",
        "task",
        "ast",
        "knowledge",
        "embedding",
        "dream",
    ] {
        ConfigStore::global(&f.paths)?.set(
            ConfigKey::new(&format!("modules.{module}"))?,
            json!(false),
            Duration::from_secs(5),
            &Cancellation::default(),
        )?;
    }
    let source = mcp_server_source(&f, "canonical-echo", MCP_SERVER)?;
    // The lock was written for other metadata: `uv sync --locked` refuses it.
    let broken = mcp_server_source(&f, "canonical-broken", MCP_SERVER)?;
    fs::write(
        broken.join("server.py"),
        MCP_SERVER.replace(">=3.8", ">=3.9"),
    )?;
    let producer = ProjectIdentityStore::at(&f.projects[1])
        .load()?
        .ok_or("producer identity")?
        .id()
        .to_string();
    let root = f.projects[0]
        .root()
        .to_str()
        .ok_or("project UTF8")?
        .to_owned();
    let folders = f.projects[0]
        .root()
        .join(f.paths.brand().directory())
        .join("mcp");
    let codex = f.projects[0].root().join(".codex/config.toml");
    let entry = |name: &str| {
        fs::read_to_string(&codex).is_ok_and(|text| text.contains(&format!("[mcp_servers.{name}]")))
    };
    let daemon = f.daemon(&["--project-version", "main"]).await?;
    let result: Result = async {
        let install = |source: &std::path::Path, id: &str| -> Result<std::process::Output> {
            Ok(f.command().args(["--project-version", "main"])
                .args(["hub", "install-local", "--source-dir", source.to_str().ok_or("UTF8")?,
                    "--producer", &producer, "--kind", "mcp", "--id", id, "--version", VERSION,
                    "--project-dir", &root, "--agent", "codex"])
                .output()?)
        };
        // A failed sync writes nothing: no folder, no entry, no record.
        let failed = install(&broken, "fixture/broken")?;
        assert!(!failed.status.success());
        let failure = String::from_utf8_lossy(&failed.stdout).into_owned()
            + &String::from_utf8_lossy(&failed.stderr);
        assert!(failure.contains("--locked"), "{failure}");
        assert!(!folders.join("broken").exists());
        assert!(!entry("broken"));
        assert!(!recorded(&f, "fixture/broken")?);

        let installed = install(&source, "fixture/echo")?;
        assert!(installed.status.success(), "{}", String::from_utf8_lossy(&installed.stderr));
        let echo = folders.join("echo");
        assert_eq!(fs::read_to_string(echo.join("server.py"))?, MCP_SERVER);
        assert!(echo.join("server.py.lock").is_file());
        assert!(entry("echo"));
        assert!(recorded(&f, "fixture/echo")?);
        // The installed folder has its environment: the agent's command starts it offline.
        let mut run = f.command_output(false).args(["mcp", "run", "echo"])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        {
            use std::io::Write as _;
            let mut stdin = run.stdin.take().ok_or("stdin")?;
            writeln!(stdin, "{}", json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))?;
        }
        let ran = run.wait_with_output()?;
        assert!(String::from_utf8_lossy(&ran.stdout).contains("\"echo\""),
            "{}", String::from_utf8_lossy(&ran.stderr));

        // Sync stages the new release, syncs it and swaps it in.
        let second = MCP_SERVER.replace("first release", "second release");
        fs::write(source.join("server.py"), &second)?;
        success(&f, &["hub", "sync", "--project-dir", &root, "--agent", "codex"])?;
        assert_eq!(fs::read_to_string(echo.join("server.py"))?, second);
        // A release whose sync fails leaves the installed one.
        fs::write(source.join("server.py"), second.replace(">=3.8", ">=3.9"))?;
        let refused = f.command().args(["--project-version", "main"])
            .args(["hub", "sync", "--project-dir", &root, "--agent", "codex"]).output()?;
        let refusal = String::from_utf8_lossy(&refused.stdout).into_owned()
            + &String::from_utf8_lossy(&refused.stderr);
        assert!(refusal.contains("--locked"), "{refusal}");
        assert_eq!(fs::read_to_string(echo.join("server.py"))?, second);
        let leftovers: Vec<_> = fs::read_dir(&folders)?.map(|entry| entry.map(|entry| entry.file_name())).collect::<io::Result<_>>()?;
        assert_eq!(leftovers, ["echo"]);
        fs::write(source.join("server.py"), &second)?;

        let project = format!("{root}@main");
        let removed = catalog_call(&f.paths, "graphit_hub_install",
            json!({"action":"remove","type":"mcp","id":"fixture/echo","version":VERSION,"project":project})).await?;
        assert_ne!(removed.is_error, Some(true), "{removed:?}");
        assert!(!folders.exists());
        assert!(!entry("echo"));
        assert!(!recorded(&f, "fixture/echo")?);
        assert_eq!(fs::read_to_string(source.join("server.py"))?, second);
        Ok(())
    }.await;
    let stopped = daemon.stop("-TERM").await;
    match (result, stopped) {
        (Err(primary), Err(cleanup)) => {
            Err(io::Error::other(format!("{primary}; daemon cleanup: {cleanup}")).into())
        }
        (Err(primary), _) => Err(primary),
        (Ok(()), stopped) => stopped,
    }
}
