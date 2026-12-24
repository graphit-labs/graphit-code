//! Golden files for every agent: `UPDATE_GOLDEN=1` rewrites them from the renderers.
use super::*;
use crate::agents::{
    NativeBinding,
    apply::{self, State},
};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

pub(crate) fn roles() -> Vec<Role> {
    vec![
        Role {
            name: "graphit-scout".into(),
            description: "Recall and locate: answer from Memory, Task and AST.".into(),
            body: "You are the scout.".into(),
            read_only: true,
        },
        Role {
            name: "graphit-scribe".into(),
            description: "Transcribe decided content into Task and Memory.".into(),
            body: "You are the scribe.".into(),
            read_only: false,
        },
    ]
}

/// Render the agent's files with a fixed context. Kimi's global config goes under `home`.
pub(crate) fn rendered(binding: NativeBinding, home: &Path) -> Vec<HostFile> {
    rendered_for(binding, home, None)
}

/// As [`rendered`], for a project whose Claude instruction files decide the import target.
pub(crate) fn rendered_for(
    binding: NativeBinding,
    home: &Path,
    project: Option<&Path>,
) -> Vec<HostFile> {
    let hook_argv = move |event: HookEvent| {
        [
            "graphit",
            "_session-hook",
            "--engine",
            binding.as_str(),
            "--event",
            event.as_str(),
            "--project-dir",
            ".",
        ]
        .map(str::to_owned)
        .to_vec()
    };
    let args = ["mcp".to_owned(), "--stdio".to_owned()];
    let env_vars = ["GRAPHIT_GLOBAL_DIR".to_owned()];
    let roles = roles();
    let context = Context {
        brand: "graphit",
        mcp_command: "graphit",
        mcp_args: &args,
        mcp_env_vars: &env_vars,
        hook_argv: &hook_argv,
        mandates: "# graphit\n\nFollow the Graphit mandates.\n",
        roles: &roles,
        timeout_secs: 30,
        kimi_home: Some(home.join(".kimi-code")),
        claude_import: project.and_then(claude_import_target),
    };
    render(binding.spec(), &context)
}

fn tree(root: &Path, skip: &[&str]) -> BTreeMap<PathBuf, String> {
    fn walk(root: &Path, dir: &Path, skip: &[&str], out: &mut BTreeMap<PathBuf, String>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let relative = path.strip_prefix(root).unwrap().to_owned();
            if skip.iter().any(|s| relative == Path::new(s)) {
                continue;
            }
            if path.is_dir() {
                walk(root, &path, skip, out);
            } else {
                out.insert(relative, fs::read_to_string(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, skip, &mut out);
    out
}

fn install(project: &Path, home: &Path, binding: NativeBinding) -> apply::Report {
    let files = rendered(binding, home);
    let mut local = State::load(&project.join(".graphit/hosts.json")).unwrap();
    let mut global = State::load(&home.join("hosts.json")).unwrap();
    let owner = format!("{binding}@{}", project.display());
    let report = apply::install(
        project,
        "graphit",
        [binding.as_str(), &owner],
        &files,
        &mut [&mut local, &mut global],
    )
    .unwrap();
    local.save().unwrap();
    global.save().unwrap();
    report
}

fn uninstall(project: &Path, home: &Path, binding: NativeBinding) -> apply::Report {
    let mut local = State::load(&project.join(".graphit/hosts.json")).unwrap();
    let mut global = State::load(&home.join("hosts.json")).unwrap();
    let owner = format!("{binding}@{}", project.display());
    let report = apply::remove(
        project,
        "graphit",
        [binding.as_str(), &owner],
        &mut [&mut local, &mut global],
    )
    .unwrap();
    local.save().unwrap();
    global.save().unwrap();
    report
}

fn golden_dir(binding: NativeBinding) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden/agents")
        .join(binding.as_str())
}

#[test]
fn every_agent_matches_its_golden_files_and_reinstalls_idempotently() {
    let update = std::env::var_os("UPDATE_GOLDEN").is_some();
    for binding in NativeBinding::ALL {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let first = install(project.path(), home.path(), binding);
        assert!(first.conflicts.is_empty(), "{binding}: {first:?}");
        let again = install(project.path(), home.path(), binding);
        assert!(again.changed.is_empty(), "{binding} rewrote {again:?}");
        let mut actual = tree(project.path(), &[".graphit"]);
        for (path, content) in tree(home.path(), &["hosts.json"]) {
            actual.insert(Path::new("~").join(path), content);
        }
        let dir = golden_dir(binding);
        if update {
            let _ = fs::remove_dir_all(&dir);
            for (path, content) in &actual {
                let target = dir.join(path);
                fs::create_dir_all(target.parent().unwrap()).unwrap();
                fs::write(target, content).unwrap();
            }
        }
        let expected = tree(&dir, &[]);
        assert_eq!(
            actual.keys().collect::<Vec<_>>(),
            expected.keys().collect::<Vec<_>>(),
            "{binding}: generated file set differs (UPDATE_GOLDEN=1 to refresh)"
        );
        for (path, content) in &actual {
            assert_eq!(content, &expected[path], "{binding}: {}", path.display());
        }
        // Hook scripts must be executable.
        #[cfg(unix)]
        if let HookFamily::Scripts { dir } = binding.spec().hooks.family {
            use std::os::unix::fs::PermissionsExt;
            for entry in fs::read_dir(project.path().join(dir)).unwrap() {
                let mode = entry.unwrap().metadata().unwrap().permissions().mode();
                assert_eq!(mode & 0o111, 0o111, "{binding}");
            }
        }
        uninstall(project.path(), home.path(), binding);
        assert!(
            tree(project.path(), &[]).is_empty(),
            "{binding} left {:?}",
            tree(project.path(), &[])
        );
        assert!(tree(home.path(), &[]).is_empty(), "{binding}");
    }
}

#[test]
fn plugins_and_hook_files_run_the_hook_command_for_every_injecting_event() {
    let home = tempfile::tempdir().unwrap();
    for binding in NativeBinding::ALL {
        let files = rendered(binding, home.path());
        let text = format!("{files:?}");
        for hook in binding.spec().hooks.events {
            if binding.spec().hooks.family == HookFamily::KiroProfile {
                continue;
            }
            assert!(
                text.contains(&format!("--event {}", hook.event.as_str()))
                    || text.contains(&format!("\\\"{}\\\"", hook.event.as_str())),
                "{binding} misses {:?}",
                hook.event
            );
        }
    }
}

/// Render an agent's global install with a fixed context: hooks select the project from the
/// session's folder, so they carry no `--project-dir`.
fn rendered_global(binding: NativeBinding, home: &Path, plugin: &Path) -> Vec<HostFile> {
    let hook_argv = move |event: HookEvent| {
        [
            "graphit",
            "_session-hook",
            "--engine",
            binding.as_str(),
            "--event",
            event.as_str(),
        ]
        .map(str::to_owned)
        .to_vec()
    };
    let args = ["mcp".to_owned(), "--stdio".to_owned()];
    let roles = roles();
    let context = Context {
        brand: "graphit",
        mcp_command: "graphit",
        mcp_args: &args,
        mcp_env_vars: &[],
        hook_argv: &hook_argv,
        mandates: "# graphit\n\nFollow the Graphit mandates.\n",
        roles: &roles,
        timeout_secs: 30,
        kimi_home: Some(home.join(".kimi-code")),
        claude_import: None,
    };
    let global = crate::agents::global::global(binding).unwrap();
    let env = |_: &str| None;
    let root = global.resolve_root(&env, home, plugin);
    let skills = [Skill {
        name: "graphit-memory".into(),
        description: "Memory: what the project learns.".into(),
        body: "Read the full guide with graphit_module_skill.".into(),
    }];
    render_global(
        binding.spec(),
        &context,
        &global,
        &root,
        home,
        &skills,
        "1.2.3",
    )
}

#[test]
fn every_global_install_stays_in_the_users_configuration_and_removes_cleanly() {
    for binding in NativeBinding::ALL {
        let Some(global) = crate::agents::global::global(binding) else {
            assert_eq!(binding, NativeBinding::Hermes);
            continue;
        };
        let home = tempfile::tempdir().unwrap();
        let plugin = home.path().join(".graphit/agents").join(binding.as_str());
        let files = rendered_global(binding, home.path(), &plugin);
        assert!(!files.is_empty(), "{binding}");
        for file in &files {
            assert!(
                file.path().starts_with(home.path()),
                "{binding}: {}",
                file.path().display()
            );
        }
        let text = format!("{files:?}");
        assert!(!text.contains("--project-dir"), "{binding}");
        if global.mcp.is_some() {
            assert!(
                text.contains("\"mcp\", \"--stdio\"")
                    || text.contains("mcp --stdio")
                    || text.contains("\"--stdio\""),
                "{binding}: no MCP entry"
            );
        }
        if global.instructions.is_some() {
            assert!(
                text.contains("Follow the Graphit mandates"),
                "{binding}: no instructions"
            );
        }
        if global.skills.is_some() {
            assert!(
                files
                    .iter()
                    .any(|f| f.path().ends_with("graphit-memory/SKILL.md")),
                "{binding}"
            );
        }
        // A user's own settings in a shared file survive install and removal.
        let shared = files.iter().find_map(|file| match file {
            HostFile::Keys {
                path,
                format: Format::Json,
                ..
            } => Some(path.clone()),
            _ => None,
        });
        if let Some(path) = &shared {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "{\"theme\": \"dark\"}\n").unwrap();
        }
        let state_file = home.path().join(".graphit/hosts.json");
        let owner = format!("{binding}@global");
        let run = |files: &[HostFile]| {
            let mut local = State::default();
            let mut global = State::load(&state_file).unwrap();
            let report = apply::install(
                home.path(),
                "graphit",
                [binding.as_str(), &owner],
                files,
                &mut [&mut local, &mut global],
            )
            .unwrap();
            global.save().unwrap();
            report
        };
        let first = run(&files);
        assert!(first.conflicts.is_empty(), "{binding}: {first:?}");
        assert!(
            run(&files).changed.is_empty(),
            "{binding} rewrote on the second install"
        );
        let mut local = State::default();
        let mut state = State::load(&state_file).unwrap();
        apply::remove(
            home.path(),
            "graphit",
            [binding.as_str(), &owner],
            &mut [&mut local, &mut state],
        )
        .unwrap();
        state.save().unwrap();
        let left = tree(home.path(), &[]);
        match &shared {
            Some(path) => {
                let relative = path.strip_prefix(home.path()).unwrap();
                assert_eq!(left.keys().collect::<Vec<_>>(), vec![relative], "{binding}");
                assert!(left[relative].contains("dark"), "{binding}");
            }
            None => assert!(left.is_empty(), "{binding} left {:?}", left.keys()),
        }
    }
}

#[test]
fn the_claude_plugin_is_a_local_marketplace_with_hooks_mcp_roles_and_skills() {
    let home = tempfile::tempdir().unwrap();
    let plugin = home.path().join(".graphit/agents/claude");
    let files = rendered_global(NativeBinding::Claude, home.path(), &plugin);
    let paths: Vec<_> = files
        .iter()
        .map(|f| f.path().strip_prefix(&plugin).unwrap().to_owned())
        .collect();
    for expected in [
        ".claude-plugin/marketplace.json",
        "graphit/.claude-plugin/plugin.json",
        "graphit/.mcp.json",
        "graphit/hooks/hooks.json",
        "graphit/agents/graphit-scout.md",
        "graphit/skills/graphit-memory/SKILL.md",
    ] {
        assert!(
            paths.iter().any(|p| p == Path::new(expected)),
            "missing {expected}: {paths:?}"
        );
    }
    let mut local = State::default();
    let mut global = State::load(&home.path().join("hosts.json")).unwrap();
    apply::install(
        home.path(),
        "graphit",
        ["claude", "claude@global"],
        &files,
        &mut [&mut local, &mut global],
    )
    .unwrap();
    let hooks: Value =
        serde_json::from_str(&fs::read_to_string(plugin.join("graphit/hooks/hooks.json")).unwrap())
            .unwrap();
    let start = hooks["hooks"]["SessionStart"][0]["hooks"][0]["command"]
        .as_str()
        .unwrap();
    assert_eq!(
        start,
        "graphit _session-hook --engine claude --event SessionStart"
    );
    let mcp: Value =
        serde_json::from_str(&fs::read_to_string(plugin.join("graphit/.mcp.json")).unwrap())
            .unwrap();
    assert_eq!(mcp["mcpServers"]["graphit"]["command"], "graphit");
    let market: Value = serde_json::from_str(
        &fs::read_to_string(plugin.join(".claude-plugin/marketplace.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(market["plugins"][0]["source"], "./graphit");
}
