//! Executable composition: active Broker -> sync -> installed skills and live MCP.
use super::*;

const ENTRY: &str = "skills/memory/entry.md";

async fn cli_output(f: &Fixture, args: &[&str]) -> Result<Output> {
    let mut command = tokio::process::Command::from(f.command());
    // This shared fixture retains main and feature for the same checkout path.
    // Select the intended version explicitly, as the MCP calls below also do.
    if matches!(args.first(), Some(&"sync" | &"skills" | &"hub")) {
        command.args(["--project-version", "main"]);
    }
    command.args(args).kill_on_drop(true);
    Ok(
        tokio::time::timeout(Duration::from_secs(30), command.output())
            .await
            .map_err(|cause| {
                io::Error::new(io::ErrorKind::TimedOut, format!("CLI {args:?}: {cause}"))
            })??,
    )
}

async fn cli_success(f: &Fixture, args: &[&str]) -> Result<Output> {
    let output = cli_output(f, args).await?;
    assert!(
        output.status.success(),
        "{args:?}: {}; daemon: {}",
        String::from_utf8_lossy(&output.stderr),
        fs::read_to_string(f._temp.path().join("daemon.log")).unwrap_or_default()
    );
    Ok(output)
}

async fn cli(f: &Fixture, args: &[&str]) -> Result<serde_json::Value> {
    let output = cli_success(f, args).await?;
    Ok(serde_json::from_slice(&output.stdout).map_err(|cause| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "CLI {args:?} did not return JSON: {cause}; stdout: {}",
                String::from_utf8_lossy(&output.stdout)
            ),
        )
    })?)
}

/// The memory module skill through the agent catalogue, for the daemon's current PROJECT (main).
async fn skill(f: &Fixture) -> Result<String> {
    let result = catalog_call(
        &f.paths,
        &f.paths.brand().mcp_tool_name(&["module", "skill"])?,
        json!({"module":"memory"}),
    )
    .await?;
    assert_ne!(result.is_error, Some(true), "{result:?}");
    Ok(result
        .structured_content
        .as_ref()
        .and_then(|value| value["content"].as_str())
        .ok_or("module skill content missing")?
        .to_owned())
}

fn installed(f: &Fixture) -> Result<String> {
    Ok(fs::read_to_string(
        f.projects[0]
            .root()
            .join(".agents/skills")
            .join(f.paths.brand().skill_name("memory")?)
            .join("SKILL.md"),
    )?)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compiled_broker_instructions_sync_specific_general_precedence_errors_and_local_isolation()
-> Result {
    let f = Fixture::new().await?;
    let cancellation = Cancellation::default();
    let config = ConfigStore::global(&f.paths)?;
    for (key, enabled) in [
        ("modules.embedding", false),
        ("modules.knowledge", false),
        ("modules.dream", false),
        ("broker.allow_loopback_http", true),
    ] {
        config.set(
            ConfigKey::new(key)?,
            json!(enabled),
            Duration::from_secs(5),
            &cancellation,
        )?;
    }
    let broker = memory_index_auth::Broker::start().await;
    broker.instruction_reply(
        200,
        json!({"templates":{ENTRY:"Broker first {{ brand }}."}}),
    );
    activate_memory_index_native_profile(&f, &broker)?;
    let daemon = f.daemon(&["--project-version", "main"]).await?;
    let result: Result = async {
        let default = skill(&f).await?;
        let first = format!("Broker first {}.", f.paths.brand().key());
        let updated = format!("Broker updated {}.", f.paths.brand().key());
        let global_body = format!("Global selected {}.", f.paths.brand().key());
        let project_body = format!("Project selected {}.", f.paths.brand().key());
        assert!(!default.contains("Broker first"));
        let initial_requests = broker.instruction_requests();
        let synced = cli(&f, &["sync", "--agent", "codex"]).await?;
        assert_eq!(
            synced["steps"]["broker_instructions"]["status"],
            "reconciled"
        );
        assert_eq!(broker.instruction_requests(), initial_requests + 1);
        assert_eq!(skill(&f).await?, first);
        assert!(installed(&f)?.contains(&first));

        let global = f.paths.root().join("rules").join(ENTRY);
        let project = f.projects[0]
            .root()
            .join(f.paths.brand().directory())
            .join("rules")
            .join(ENTRY);
        fs::create_dir_all(global.parent().ok_or("global parent")?)?;
        fs::write(&global, "Global selected {{ brand }}.")?;
        cli(&f, &["skills", "sync", "--agent", "codex"]).await?;
        assert_eq!(skill(&f).await?, global_body);
        assert!(installed(&f)?.contains(&global_body));
        fs::create_dir_all(project.parent().ok_or("project parent")?)?;
        fs::write(&project, "Project selected {{ brand }}.")?;
        cli(&f, &["skills", "sync", "--agent", "codex"]).await?;
        // Catalogue guidance is installation-neutral; the project rule reaches the synced files.
        assert_eq!(skill(&f).await?, global_body);
        assert!(installed(&f)?.contains(&project_body));
        fs::remove_file(project)?;
        assert_eq!(skill(&f).await?, global_body);
        fs::remove_file(global)?;
        assert_eq!(skill(&f).await?, first);

        broker.instruction_reply(
            200,
            json!({"templates":{ENTRY:"Broker updated {{ brand }}."}}),
        );
        cli(&f, &["skills", "sync", "--agent", "codex"]).await?;
        assert_eq!(skill(&f).await?, updated);
        assert!(installed(&f)?.contains(&updated));
        let cache = f.paths.root().join("broker-agent-instructions.json");
        let valid_cache = fs::read(&cache)?;
        let valid_installed = installed(&f)?;
        broker.instruction_reply(401, json!({"error":"unauthorized"}));
        let requests_before_denial = broker.instruction_requests();
        let denied = cli_output(&f, &["skills", "sync", "--agent", "codex"]).await?;
        assert!(!denied.status.success());
        assert_eq!(broker.instruction_requests(), requests_before_denial + 1);
        assert!(
            String::from_utf8_lossy(&denied.stdout).contains("401")
                || String::from_utf8_lossy(&denied.stderr).contains("401"),
            "{denied:?}"
        );
        assert_eq!(fs::read(&cache)?, valid_cache);
        assert_eq!(installed(&f)?, valid_installed);
        assert_eq!(skill(&f).await?, updated);

        broker.instruction_reply(503, json!({"error":"unavailable"}));
        let requests_before_unavailable = broker.instruction_requests();
        let failed = admin_call(
            &f.paths,
            &f.paths.brand().mcp_tool_name(&["sync"])?,
            json!({"project_dir":f.projects[0].root(),"project_version":"main","agent":"codex"}),
        )
        .await?;
        assert_eq!(failed.is_error, Some(true), "{failed:?}");
        assert_eq!(
            broker.instruction_requests(),
            requests_before_unavailable + 1
        );
        let failure = failed
            .structured_content
            .as_ref()
            .ok_or("sync error result missing")?;
        assert_eq!(
            failure["error"]["code"], "file_installation_failed",
            "{failure}"
        );
        assert_eq!(fs::read(&cache)?, valid_cache);
        assert_eq!(installed(&f)?, valid_installed);
        assert_eq!(skill(&f).await?, updated);

        broker.instruction_reply(200, json!({"templates":{}}));
        cli(&f, &["skills", "sync", "--agent", "codex"]).await?;
        assert_eq!(skill(&f).await?, default);
        assert!(!installed(&f)?.contains("Broker updated"));
        broker.instruction_reply(
            200,
            json!({"templates":{ENTRY:"Broker updated {{ brand }}."}}),
        );
        cli(&f, &["skills", "sync", "--agent", "codex"]).await?;
        assert_eq!(skill(&f).await?, updated);
        let restored_cache = fs::read(&cache)?;
        cli_success(&f, &["provider", "add", "fixture-local", "--type", "local"]).await?;
        cli_success(
            &f,
            &[
                "login",
                "--provider",
                "fixture-local",
                "--profile",
                "local-test",
                "--username",
                "fixture",
                "--mcp-key",
                "local-fixture-only",
            ],
        )
        .await?;
        let requests_before_local = broker.instruction_requests();
        assert_eq!(skill(&f).await?, default);
        cli(&f, &["skills", "sync", "--agent", "codex"]).await?;
        assert_eq!(broker.instruction_requests(), requests_before_local);
        assert_eq!(fs::read(&cache)?, restored_cache);
        assert_eq!(skill(&f).await?, default);
        assert!(!installed(&f)?.contains("Broker updated"));
        // A different provider must not parse or depend on another provider's cache.
        fs::write(&cache, b"not-a-json-broker-cache")?;
        assert_eq!(skill(&f).await?, default);
        Ok(())
    }
    .await;
    let stopped = daemon.stop("-TERM").await;
    broker.shutdown().await;
    match (result, stopped) {
        (Err(primary), _) => Err(primary),
        (Ok(()), stopped) => stopped,
    }
}

/// Record `HOOK` as installed from the active Broker, as a successful `hub install` would.
fn broker_installed(f: &Fixture, id: &str, provider: &str, producer: &str) -> Result {
    use graphit_core::{
        artifact_store::{ArtifactMode, CopyPolicy, PublicationScope},
        native_path::NativePath,
    };
    use graphit_fs::NodeKind;
    use graphit_hub::{
        ArtifactId, ArtifactType, ConcreteVersion, InstallationTarget, RemoteFileOrigin, SourceRef,
        registry::{
            HubRegistry, Installation, InstalledArtifact, InstalledBackend, InstalledPayload,
        },
    };
    let project = &f.projects[0];
    let identity = ProjectIdentityStore::at(project)
        .load()?
        .ok_or("identity")?;
    let policy = HubResourcePolicy::resolve(&ConfigSnapshot::new(
        f.paths.brand(),
        [HubResourcePolicy::distribution_defaults(f.paths.brand())?],
    )?)?;
    let limits = policy.projection();
    let id = ArtifactId::new(id, limits)?;
    let source = SourceRef::hub_cache(
        &f.paths,
        producer.parse()?,
        ArtifactType::Hook,
        id.clone(),
        None,
        ConcreteVersion::new("release/one", limits)?,
        limits,
    )?
    .with_remote_file_origin(
        RemoteFileOrigin::Broker {
            provider: provider.to_owned(),
        },
        [7; 32],
        limits,
    )?;
    let name = id.basename().to_owned();
    let entry = InstalledArtifact {
        consumer: PublicationScope::project(project, identity.id())?.publication_slot(),
        artifact_type: ArtifactType::Hook,
        id,
        installations: vec![Installation {
            target: InstallationTarget::Checkout,
            original_source: source,
            display: None,
            alias: None,
            entry_name: None,
            backend: InstalledBackend::Physical {
                mode: ArtifactMode::Copy(CopyPolicy::FollowLinks),
                node_kind: NodeKind::File,
                destination: NativePath::new(
                    project
                        .root()
                        .join(f.paths.brand().directory())
                        .join("hooks")
                        .join(&name),
                )?,
                name,
            },
            payload: InstalledPayload::Original,
            owners: graphit_hub::registry::Owners::direct(),
        }],
    };
    HubRegistry::project(project, &identity, policy.hub())?
        .writer(Duration::from_secs(30), &Cancellation::default())?
        .put_metadata(entry)?;
    Ok(())
}

async fn sync_failure(f: &Fixture, root: &str) -> Result<String> {
    let failed = admin_call(
        &f.paths,
        &f.paths.brand().mcp_tool_name(&["sync"])?,
        json!({"project_dir":root,"project_version":"main","agent":"codex"}),
    )
    .await?;
    assert_eq!(failed.is_error, Some(true), "{failed:?}");
    Ok(failed.structured_content.ok_or("sync failure")?.to_string())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compiled_broker_required_artifacts_sync_cache_and_refuse_removal() -> Result {
    const HOOK: &str = "fixture/policy.pre-commit.sh";
    let f = Fixture::new().await?;
    let cancellation = Cancellation::default();
    let config = ConfigStore::global(&f.paths)?;
    for (key, enabled) in [
        ("modules.embedding", false),
        ("modules.knowledge", false),
        ("modules.dream", false),
        ("broker.allow_loopback_http", true),
    ] {
        config.set(
            ConfigKey::new(key)?,
            json!(enabled),
            Duration::from_secs(5),
            &cancellation,
        )?;
    }
    let broker = memory_index_auth::Broker::start().await;
    activate_memory_index_native_profile(&f, &broker)?;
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
    let project = format!("{root}@main");
    let source = f._temp.path().join("policy-hook");
    fs::create_dir(&source)?;
    fs::write(source.join("policy.pre-commit.sh"), "#!/bin/sh\n")?;
    let installed = f.projects[0]
        .root()
        .join(f.paths.brand().directory())
        .join("hooks/policy.pre-commit.sh");
    let cache = f.paths.root().join("broker-required-artifacts.json");
    let required = json!({"v":1,"artifacts":[{"producer":producer,"artifact_type":"hook",
        "id":HOOK,"version":"release/one","exact":true}]});
    let remove = [
        "hub",
        "remove",
        "--type",
        "hook",
        "--id",
        HOOK,
        "--version",
        "release/one",
        "--project",
        &project,
    ];
    let daemon = f.daemon(&["--project-version", "main"]).await?;
    let result: Result = async {
        // An older Broker without the route requires nothing.
        let synced = cli(&f, &["sync", "--agent", "codex"]).await?;
        let step = &synced["steps"]["broker_required_artifacts"];
        assert_eq!(step["source"], "not_supported", "{synced}");
        assert_eq!(step["artifacts"], json!([]));

        // A local copy is not the Broker's: sync replaces it through `hub update`. This Broker
        // has no Hub storage, so the item fails and so does sync; the other steps still run.
        cli(&f, &["hub", "install-local", "--source-dir", source.to_str().ok_or("source UTF8")?,
            "--producer", &producer, "--kind", "hook", "--id", HOOK, "--version", "release/one",
            "--project-dir", &root]).await?;
        broker.required_reply(200, required.clone());
        let failure = sync_failure(&f, &root).await?;
        for expected in [
            r#""failed_step":"broker_required_artifacts""#,
            r#""source":"broker""#,
            r#""state":"failed""#,
            r#""cache":"not_attempted""#,
            r#""native""#,
        ] {
            assert!(failure.contains(expected), "{expected}: {failure}");
        }
        let cached: serde_json::Value = serde_json::from_slice(&fs::read(&cache)?)?;
        assert_eq!(cached["artifacts"][0]["id"], HOOK);
        let provider = cached["provider"].as_str().ok_or("cached provider")?.to_owned();
        // An unknown --provider is named as unknown, with the configured ones, on every hub
        // command that takes one.
        let other = "fixture/other.pre-commit.sh";
        let hub = |rest: &[&'static str]| -> Vec<String> {
            ["hub"].iter().chain(rest).map(|part| part.to_string()).collect()
        };
        for mut args in [
            hub(&["search", "--remote"]),
            hub(&["install", "--type", "hook"]),
            hub(&["update", "--type", "hook"]),
            hub(&["install-native", "--kind", "ast", "--version", "1.0.0"]),
            hub(&["publish", "--kind", "hook", "--version", "1.0.0", "--name", "Other"]),
            hub(&["publish-native", "--kind", "ast", "--version", "1.0.0", "--name", "Other"]),
            hub(&["unpublish", "--kind", "hook", "--version", "1.0.0"]),
            hub(&["set-latest", "--kind", "hook", "--version", "1.0.0"]),
        ] {
            args.extend(["--provider".into(), "nowhere".into()]);
            let command = args[1].clone();
            if command.ends_with("-native") {
                args.extend(["--id".into(), "fixture/other".into()]);
            } else if command != "search" {
                args.extend(["--id".into(), other.into()]);
            }
            if ["install", "update"].contains(&command.as_str()) {
                args.extend(["--project".into(), project.clone()]);
            }
            if ["publish", "publish-native"].contains(&command.as_str()) {
                args.extend(["--project-dir".into(), root.clone()]);
            } else if command != "search" {
                args.extend(["--producer".into(), producer.clone()]);
            }
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            // These select no project, so they take no project version either.
            let output = if ["install-native", "unpublish", "set-latest"].contains(&command.as_str()) {
                tokio::time::timeout(
                    Duration::from_secs(30),
                    tokio::process::Command::from(f.command()).args(&args).kill_on_drop(true).output(),
                )
                .await??
            } else {
                cli_output(&f, &args).await?
            };
            let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            assert!(!output.status.success(), "{args:?}: {text}");
            for expected in ["unknown_provider", "nowhere", &provider] {
                assert!(text.contains(expected), "{args:?} lacks {expected}: {text}");
            }
        }
        // That local copy may go, so sync can install the Broker's.
        cli(&f, &remove).await?;
        assert!(!installed.exists());

        // The Broker's copy in spec is kept without a download, and its removal names the
        // Broker policy on every ingress.
        broker_installed(&f, HOOK, &provider, &producer)?;
        let failure = sync_failure(&f, &root).await?;
        assert!(failure.contains(r#""state":"kept""#), "{failure}");
        let refused = cli_output(&f, &remove).await?;
        assert!(!refused.status.success());
        let text = format!("{}{}", String::from_utf8_lossy(&refused.stdout), String::from_utf8_lossy(&refused.stderr));
        assert!(text.contains("required_by_broker"), "{text}");
        let forget = admin_call(&f.paths, "graphit_hub_forget",
            json!({"artifact_type":"hook","scope":"project","id":HOOK,"project_dir":root,"project_version":"main"})).await?;
        assert_eq!(forget.is_error, Some(true), "{forget:?}");
        let forget = forget.structured_content.ok_or("forget refusal")?.to_string();
        assert!(forget.contains("required_by_broker") && forget.contains("Broker policy"), "{forget}");

        // An unreachable Broker leaves the cached list in force.
        broker.required_reply(503, json!({"error":"unavailable"}));
        let failure = sync_failure(&f, &root).await?;
        assert!(failure.contains(r#""source":"cache""#), "{failure}");
        assert!(!cli_output(&f, &remove).await?.status.success());

        // A refused credential fails the sync instead of falling back to the cache.
        broker.required_reply(401, json!({"error":"unauthorized"}));
        let failure = sync_failure(&f, &root).await?;
        assert!(!failure.contains(r#""source":"cache""#), "{failure}");

        // Once the Broker requires nothing, the artifact can be removed again.
        broker.required_reply(404, json!({}));
        let _ = sync_failure(&f, &root).await;
        assert!(!fs::read_to_string(&cache)?.contains(HOOK));
        cli(&f, &remove).await?;
        Ok(())
    }
    .await;
    let stopped = daemon.stop("-TERM").await;
    broker.shutdown().await;
    match (result, stopped) {
        (Err(primary), _) => Err(primary),
        (Ok(()), stopped) => stopped,
    }
}
