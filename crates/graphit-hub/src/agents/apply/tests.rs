use super::*;
use crate::agents::{
    NativeBinding,
    files::tests::{rendered, rendered_for},
};

struct Project {
    root: tempfile::TempDir,
    home: tempfile::TempDir,
}
impl Project {
    fn new() -> Self {
        Self {
            root: tempfile::tempdir().unwrap(),
            home: tempfile::tempdir().unwrap(),
        }
    }
    fn path(&self, relative: &str) -> PathBuf {
        self.root.path().join(relative)
    }
    fn write(&self, relative: &str, text: &str) {
        let path = self.path(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn read(&self, relative: &str) -> String {
        fs::read_to_string(self.path(relative)).unwrap_or_default()
    }
    fn states(&self) -> (State, State) {
        (
            State::load(&self.path(".graphit/hosts.json")).unwrap(),
            State::load(&self.home.path().join("hosts.json")).unwrap(),
        )
    }
    fn install(&self, binding: NativeBinding) -> Report {
        let files = rendered_for(binding, self.home.path(), Some(self.root.path()));
        let (mut local, mut global) = self.states();
        let report = install(
            self.root.path(),
            "graphit",
            [binding.as_str(), "global"],
            &files,
            &mut [&mut local, &mut global],
        )
        .unwrap();
        local.save().unwrap();
        global.save().unwrap();
        report
    }
    fn remove(&self, binding: NativeBinding) -> Report {
        let (mut local, mut global) = self.states();
        let report = remove(
            self.root.path(),
            "graphit",
            [binding.as_str(), "global"],
            &mut [&mut local, &mut global],
        )
        .unwrap();
        local.save().unwrap();
        global.save().unwrap();
        report
    }
}

#[test]
fn foreign_content_survives_install_and_removal() {
    let project = Project::new();
    let agents = "# Team rules\n\nUse tabs.\n";
    project.write("AGENTS.md", agents);
    let settings = r#"{
  // user comment
  "permissions": {"allow": ["Bash(ls)"]},
  "hooks": {"SessionStart": [{"matcher": "", "hooks": [{"type": "command", "command": "echo mine"}]}]}
}
"#;
    project.write(".claude/settings.json", settings);
    project.write(
        ".codex/config.toml",
        "# my config\nmodel = \"gpt\"\n\n[mcp_servers.other]\ncommand = \"other\"\n",
    );
    project.write(
        ".vibe/config.toml",
        "[[mcp_servers]]\nname = \"other\"\ntransport = \"stdio\"\ncommand = \"other\"\n",
    );
    for binding in [
        NativeBinding::Claude,
        NativeBinding::Codex,
        NativeBinding::Vibe,
    ] {
        assert!(project.install(binding).conflicts.is_empty());
    }
    let text = project.read(".claude/settings.json");
    assert!(text.contains("// user comment") && text.contains("echo mine"));
    assert!(text.contains("_session-hook --engine claude --event SessionStart"));
    assert!(project.read("AGENTS.md").starts_with(agents.trim_end()));
    assert!(project.read("AGENTS.md").contains("<!-- graphit:begin -->"));
    assert!(
        project
            .read(".codex/config.toml")
            .contains("[mcp_servers.graphit]")
    );
    assert!(
        project
            .read(".vibe/config.toml")
            .contains("name = \"other\"")
    );
    for binding in [
        NativeBinding::Claude,
        NativeBinding::Codex,
        NativeBinding::Vibe,
    ] {
        project.remove(binding);
    }
    assert_eq!(project.read("AGENTS.md"), agents);
    let text = project.read(".claude/settings.json");
    assert!(text.contains("// user comment") && text.contains("echo mine"));
    assert!(!text.contains("_session-hook"));
    assert_eq!(
        project.read(".codex/config.toml"),
        "# my config\nmodel = \"gpt\"\n\n[mcp_servers.other]\ncommand = \"other\"\n"
    );
    assert!(!project.read(".vibe/config.toml").contains("graphit"));
    assert!(!project.path(".graphit/hosts.json").exists());
}

#[test]
fn user_edits_are_conflicts_and_are_left_alone() {
    let project = Project::new();
    project.install(NativeBinding::Copilot);
    // Edit the managed block, the MCP entry and an owned file.
    let agents = project.read("AGENTS.md").replace("Follow", "Please follow");
    project.write("AGENTS.md", &agents);
    let mcp = project.read(".mcp.json").replace("--stdio", "--http");
    project.write(".mcp.json", &mcp);
    let hooks = project
        .read(".github/hooks/graphit.json")
        .replace("30", "99");
    project.write(".github/hooks/graphit.json", &hooks);
    let report = project.install(NativeBinding::Copilot);
    for path in ["AGENTS.md", ".mcp.json", ".github/hooks/graphit.json"] {
        assert!(report.conflicts.contains(&PathBuf::from(path)), "{path}");
    }
    assert_eq!(project.read("AGENTS.md"), agents);
    assert_eq!(project.read(".mcp.json"), mcp);
    let report = project.remove(NativeBinding::Copilot);
    assert!(
        report
            .conflicts
            .contains(&PathBuf::from(".github/hooks/graphit.json"))
    );
    assert_eq!(project.read(".github/hooks/graphit.json"), hooks);
}

#[test]
fn a_foreign_file_at_an_owned_path_is_a_conflict() {
    let project = Project::new();
    project.write(".grok/hooks/graphit.json", "{\"mine\": true}\n");
    let report = project.install(NativeBinding::Grok);
    assert_eq!(
        report.conflicts,
        vec![PathBuf::from(".grok/hooks/graphit.json")]
    );
    assert_eq!(
        project.read(".grok/hooks/graphit.json"),
        "{\"mine\": true}\n"
    );
}

#[test]
fn agents_sharing_a_file_resolve_one_entry_until_the_last_is_removed() {
    let project = Project::new();
    project.install(NativeBinding::Claude);
    project.install(NativeBinding::Copilot);
    project.install(NativeBinding::Warp);
    let mcp = project.read(".mcp.json");
    assert_eq!(mcp.matches("\"graphit\": {").count(), 1, "{mcp}");
    assert_eq!(
        project.read("AGENTS.md").matches("graphit:begin").count(),
        1
    );
    project.remove(NativeBinding::Claude);
    assert!(project.read(".mcp.json").contains("graphit"));
    assert!(!project.path("CLAUDE.md").exists());
    assert!(!project.path(".claude/settings.json").exists());
    project.remove(NativeBinding::Copilot);
    assert!(project.read(".mcp.json").contains("graphit"));
    project.remove(NativeBinding::Warp);
    assert!(!project.path(".mcp.json").exists());
    assert!(!project.path("AGENTS.md").exists());
}

#[test]
fn earlier_graphit_entries_are_adopted_and_old_hooks_replaced() {
    let project = Project::new();
    // What an earlier version wrote: same key, different shape, an old hook command.
    project.write(
        ".mcp.json",
        r#"{"mcpServers": {"graphit": {"command": "graphit", "args": ["mcp"]}}}"#,
    );
    project.write(
        ".claude/settings.json",
        r#"{"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "graphit _session-hook --engine claude --event Stop"}]}],
"BeforeAgent": [{"hooks": [{"type": "command", "command": "graphit _session-hook --engine claude --event BeforeAgent"}]}]}}"#,
    );
    let report = project.install(NativeBinding::Claude);
    assert!(report.conflicts.is_empty(), "{report:?}");
    let settings = project.read(".claude/settings.json");
    assert_eq!(settings.matches("--event Stop").count(), 1, "{settings}");
    assert!(project.read(".mcp.json").contains("--stdio"));
}

#[test]
fn stale_pieces_are_removed_when_an_agent_stops_rendering_them() {
    let project = Project::new();
    let files = rendered(NativeBinding::Cline, project.home.path());
    let (mut local, mut global) = project.states();
    install(
        project.root.path(),
        "graphit",
        ["cline", "global"],
        &files,
        &mut [&mut local, &mut global],
    )
    .unwrap();
    assert!(project.path(".cline/hooks/TaskStart").exists());
    let fewer: Vec<_> = files
        .into_iter()
        .filter(|file| !file.path().starts_with(".cline/hooks"))
        .collect();
    let report = install(
        project.root.path(),
        "graphit",
        ["cline", "global"],
        &fewer,
        &mut [&mut local, &mut global],
    )
    .unwrap();
    assert!(
        report
            .changed
            .contains(&PathBuf::from(".cline/hooks/TaskStart"))
    );
    assert!(!project.path(".cline/hooks").exists());
}

#[test]
fn kimi_global_hooks_stay_while_another_project_uses_them() {
    let project = Project::new();
    let files = rendered(NativeBinding::Kimi, project.home.path());
    let (mut local, mut global) = project.states();
    for owner in ["kimi@/a", "kimi@/b"] {
        install(
            project.root.path(),
            "graphit",
            ["kimi", owner],
            &files,
            &mut [&mut local, &mut global],
        )
        .unwrap();
    }
    let config = project.home.path().join(".kimi-code/config.toml");
    remove(
        project.root.path(),
        "graphit",
        ["kimi", "kimi@/a"],
        &mut [&mut local, &mut global],
    )
    .unwrap();
    assert!(
        fs::read_to_string(&config)
            .unwrap()
            .contains("_session-hook")
    );
    remove(
        project.root.path(),
        "graphit",
        ["kimi", "kimi@/b"],
        &mut [&mut local, &mut global],
    )
    .unwrap();
    assert!(!config.exists());
}

#[test]
fn claude_gets_no_claude_file_when_none_exists() {
    let project = Project::new();
    project.install(NativeBinding::Claude);
    assert!(project.read("AGENTS.md").contains("graphit:begin"));
    for file in ["CLAUDE.md", ".claude/CLAUDE.md", "CLAUDE.local.md"] {
        assert!(!project.path(file).exists(), "{file}");
    }
}

#[test]
fn an_existing_claude_file_gets_the_import_in_preference_order() {
    for (existing, target) in [
        (&["CLAUDE.md", ".claude/CLAUDE.md"][..], "CLAUDE.md"),
        (
            &[".claude/CLAUDE.md", "CLAUDE.local.md"][..],
            ".claude/CLAUDE.md",
        ),
        (&["CLAUDE.local.md"][..], "CLAUDE.local.md"),
    ] {
        let project = Project::new();
        for file in existing {
            project.write(file, "# Mine\n");
        }
        project.install(NativeBinding::Claude);
        assert!(project.read(target).starts_with("# Mine\n"));
        assert!(project.read(target).contains("@AGENTS.md"), "{target}");
        for other in existing.iter().filter(|file| **file != target) {
            assert_eq!(project.read(other), "# Mine\n");
        }
        project.remove(NativeBinding::Claude);
        assert_eq!(project.read(target), "# Mine\n");
    }
}

#[test]
fn sync_follows_claude_files_added_or_left_only_with_the_block() {
    let project = Project::new();
    // An earlier Graphit version created CLAUDE.md holding only its block.
    let files = vec![HostFile::Block {
        path: "CLAUDE.md".into(),
        body: "@AGENTS.md".into(),
    }];
    let (mut local, mut global) = project.states();
    install(
        project.root.path(),
        "graphit",
        ["claude", "global"],
        &files,
        &mut [&mut local, &mut global],
    )
    .unwrap();
    local.save().unwrap();
    assert!(project.path("CLAUDE.md").exists());
    project.install(NativeBinding::Claude);
    assert!(
        !project.path("CLAUDE.md").exists(),
        "a block-only CLAUDE.md is removed"
    );
    // The user adds a CLAUDE.md later: the next sync imports AGENTS.md there.
    project.write("CLAUDE.md", "# Team notes\n");
    project.install(NativeBinding::Claude);
    let text = project.read("CLAUDE.md");
    assert!(text.starts_with("# Team notes\n") && text.contains("@AGENTS.md"));
    let again = project.install(NativeBinding::Claude);
    assert!(again.changed.is_empty(), "{again:?}");
}
