use super::*;
use crate::agents::apply::{State, install, remove};

fn write_entries(root: &Path, name: &str, bindings: &[NativeBinding]) -> apply::Report {
    let mut project = State::load(&root.join(".graphit/hosts.json")).unwrap();
    let mut global = State::default();
    let mut report = apply::Report::default();
    for binding in bindings {
        let files: Vec<_> = entry(*binding, name, "graphit").into_iter().collect();
        let owner = owner(*binding, name);
        let step = install(
            root,
            "graphit",
            [&owner, &owner],
            &files,
            &mut [&mut project, &mut global],
        )
        .unwrap();
        report.changed.extend(step.changed);
        report.conflicts.extend(step.conflicts);
    }
    project.save().unwrap();
    report
}

#[test]
fn names_are_one_safe_path_segment() {
    for name in ["db", "read-only_db", "db.v2", "A1"] {
        validate_name(name).unwrap();
    }
    for name in [
        "",
        ".hidden",
        "-x",
        "a/b",
        "a\\b",
        "..",
        "a..b",
        "con",
        "NUL.x",
        "a b",
        "é",
        &"x".repeat(65),
    ] {
        assert!(validate_name(name).is_err(), "{name:?}");
    }
}

#[test]
fn every_agent_spells_the_run_command_and_reads_it_back_as_a_server() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let bindings: Vec<_> = NativeBinding::ALL
        .into_iter()
        .filter(|binding| entry(*binding, "db", "graphit").is_some())
        .collect();
    assert!(bindings.contains(&NativeBinding::KiroV3));
    assert!(!bindings.contains(&NativeBinding::Cline));
    let report = write_entries(root, "db", &bindings);
    assert!(report.conflicts.is_empty(), "{report:?}");
    for binding in &bindings {
        assert_eq!(
            read(root, *binding, "db", "graphit").unwrap(),
            Some(Entry::Server),
            "{binding:?}"
        );
    }
    let claude: Value =
        serde_json::from_str(&fs::read_to_string(root.join(".mcp.json")).unwrap()).unwrap();
    assert_eq!(
        claude["mcpServers"]["db"],
        json!({"type":"stdio","command":"graphit","args":["mcp","run","db"]})
    );
    let codex = fs::read_to_string(root.join(".codex/config.toml")).unwrap();
    assert!(codex.contains("[mcp_servers.db]"), "{codex}");
    let opencode: Value =
        serde_json::from_str(&fs::read_to_string(root.join("opencode.json")).unwrap()).unwrap();
    assert_eq!(
        opencode["mcp"]["servers"]["db"],
        json!({"type":"local","command":["graphit","mcp","run","db"]})
    );
    let kiro: Value =
        serde_json::from_str(&fs::read_to_string(root.join(".kiro/settings/mcp.json")).unwrap())
            .unwrap();
    assert_eq!(
        kiro["mcpServers"]["db"],
        json!({"command":"graphit","args":["mcp","run","db"]})
    );
    match identify(root, "db", "graphit").unwrap() {
        Identity::Server(found) => assert_eq!(found, bindings),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        identify(root, "other", "graphit").unwrap(),
        Identity::Absent
    );

    // Removal takes exactly the entries each owner wrote.
    let mut project = State::load(&root.join(".graphit/hosts.json")).unwrap();
    let mut global = State::default();
    for binding in &bindings {
        let owner = owner(*binding, "db");
        remove(
            root,
            "graphit",
            [&owner, &owner],
            &mut [&mut project, &mut global],
        )
        .unwrap();
    }
    project.save().unwrap();
    assert_eq!(identify(root, "db", "graphit").unwrap(), Identity::Absent);
    assert!(!root.join(".mcp.json").exists());
}

#[test]
fn diverging_or_decorated_entries_are_conflicts_and_plain_servers_stay_config() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write_entries(root, "db", &[NativeBinding::Claude]);
    // Codex runs something else under the same name.
    fs::create_dir_all(root.join(".codex")).unwrap();
    fs::write(
        root.join(".codex/config.toml"),
        "[mcp_servers.db]\ncommand = \"python\"\nargs = [\"db.py\"]\n",
    )
    .unwrap();
    let error = identify(root, "db", "graphit").unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    let message = error.to_string();
    assert!(
        message.contains("claude") && message.contains("codex"),
        "{message}"
    );

    // The run command with an environment is refused, whatever the other agents say.
    fs::write(
        root.join(".codex/config.toml"),
        "[mcp_servers.db]\ncommand = \"graphit\"\nargs = [\"mcp\", \"run\", \"db\"]\nenv = { TOKEN = \"x\" }\n",
    )
    .unwrap();
    let message = identify(root, "db", "graphit").unwrap_err().to_string();
    assert!(
        message.contains("exactly `graphit mcp run db`"),
        "{message}"
    );

    // The same plain server spelled by two agents is one config-only MCP.
    fs::write(
        root.join(".codex/config.toml"),
        "[mcp_servers.db]\ncommand = \"python\"\nargs = [\"db.py\"]\n",
    )
    .unwrap();
    fs::write(
        root.join(".mcp.json"),
        r#"{"mcpServers": {"db": {"type": "stdio", "command": "python", "args": ["db.py"]}}}"#,
    )
    .unwrap();
    fs::write(
        root.join("opencode.json"),
        r#"{"mcp": {"servers": {"db": {"type": "local", "command": ["python", "db.py"]}}}}"#,
    )
    .unwrap();
    assert_eq!(
        identify(root, "db", "graphit").unwrap(),
        Identity::Config(vec![
            NativeBinding::Claude,
            NativeBinding::Codex,
            NativeBinding::OpenCode,
            NativeBinding::Copilot,
            NativeBinding::Qoder,
            NativeBinding::CodeBuddy,
            NativeBinding::Warp,
        ])
    );
}

const SCRIPT_TEXT: &str = "#!/usr/bin/env python3\n# /// script\n# requires-python = \">=3.10\"\n# dependencies = []\n# ///\n\"\"\"Read-only access to the orders database.\n\nLonger text that is not the description.\n\"\"\"\nimport sys\n";

#[test]
fn script_metadata_and_docstring_follow_pep_723_and_python() {
    let metadata = script_metadata(SCRIPT_TEXT).unwrap();
    assert_eq!(metadata["requires-python"].as_str(), Some(">=3.10"));
    assert!(script_metadata("print(1)\n").is_err());
    assert!(script_metadata("# /// script\n# dependencies = []\n").is_err());
    assert!(
        script_metadata("# /// script\n# x = 1\n# ///\n# /// script\n# y = 2\n# ///\n").is_err()
    );
    assert!(script_metadata("# /// script\n# dependencies = [\n# ///\n").is_err());
    // A tool block is not the script block.
    assert!(script_metadata("# /// tool\n# x = 1\n# ///\n").is_err());

    assert_eq!(
        docstring(SCRIPT_TEXT).as_deref(),
        Some("Read-only access to the orders database.")
    );
    assert_eq!(
        docstring("# c\n\nr'''Multi\n   line summary.\n\nRest.'''\n").as_deref(),
        Some("Multi line summary.")
    );
    assert_eq!(docstring("'One line.'\n").as_deref(), Some("One line."));
    assert_eq!(docstring("import sys\n\"\"\"Not first.\"\"\"\n"), None);
    assert_eq!(docstring("\"\"\"   \"\"\"\n"), None);
}

#[test]
fn a_folder_holds_only_its_script_and_lock() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("db");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join(SCRIPT), SCRIPT_TEXT).unwrap();
    let missing = inspect(&folder).unwrap_err().to_string();
    assert!(missing.contains("uv lock --script server.py"), "{missing}");
    fs::write(folder.join(LOCK), "version = 1\n").unwrap();
    let checked = inspect(&folder).unwrap();
    assert_eq!(
        checked.description,
        "Read-only access to the orders database."
    );
    assert_eq!(checked.script, folder.join(SCRIPT));

    fs::write(folder.join("helper.py"), "").unwrap();
    let extra = inspect(&folder).unwrap_err().to_string();
    assert!(extra.contains("helper.py"), "{extra}");
    fs::remove_file(folder.join("helper.py")).unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(folder.join(SCRIPT), fs::Permissions::from_mode(0o755)).unwrap();
        let executable = inspect(&folder).unwrap_err().to_string();
        assert!(executable.contains("executable"), "{executable}");
        fs::set_permissions(folder.join(SCRIPT), fs::Permissions::from_mode(0o644)).unwrap();
        std::os::unix::fs::symlink(folder.join(SCRIPT), temp.path().join("link")).unwrap();
        fs::remove_file(folder.join(LOCK)).unwrap();
        std::os::unix::fs::symlink(temp.path().join("link"), folder.join(LOCK)).unwrap();
        assert!(inspect(&folder).is_err());
        fs::remove_file(folder.join(LOCK)).unwrap();
        fs::write(folder.join(LOCK), "version = 1\n").unwrap();
    }

    fs::write(folder.join(SCRIPT), "import sys\n").unwrap();
    assert!(
        inspect(&folder)
            .unwrap_err()
            .to_string()
            .contains("PEP 723")
    );
    fs::write(
        folder.join(SCRIPT),
        "# /// script\n# dependencies = []\n# ///\nimport sys\n",
    )
    .unwrap();
    assert!(
        inspect(&folder)
            .unwrap_err()
            .to_string()
            .contains("docstring")
    );
    let large = vec![b'#'; MAX_SCRIPT_BYTES as usize + 1];
    fs::write(folder.join(SCRIPT), large).unwrap();
    assert_eq!(
        inspect(&folder).unwrap_err().kind(),
        io::ErrorKind::FileTooLarge
    );
}
