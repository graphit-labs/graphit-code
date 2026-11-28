use crate::finite_cli;
use finite_cli::FiniteOutput;
use std::{fs, process::Command};

fn command(root: &std::path::Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_graphit"));
    command.current_dir(root).env_clear();
    // Cargo-built binaries use the prepared native DLL loader environment.
    #[cfg(windows)]
    for name in ["SYSTEMROOT", "PATH"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command
}

#[test]
fn public_help_lists_current_commands_without_setup() {
    let root = tempfile::tempdir().unwrap();
    for args in [vec!["--help"], vec!["-h"], vec!["help"]] {
        let output = command(root.path())
            .args(args)
            .finite_output()
            .expect("capture Graphit CLI output");
        assert_eq!(
            output.status.code(),
            Some(0),
            "Graphit CLI {:?}: status={:?}",
            env!("CARGO_BIN_EXE_graphit"),
            output.status,
        );
        assert!(output.stderr.is_empty());
        let help = String::from_utf8(output.stdout).unwrap();
        assert!(help.contains("Graphit Code: Manage project context"));
        assert!(help.contains(env!("GRAPHIT_COMPILED_BUILD_BRAND")));
        assert!(help.contains("package"));
        assert!(help.contains("--version"));
        assert!(help.contains("--help"));
    }
    assert!(fs::read_dir(root.path()).unwrap().next().is_none());
}

#[test]
fn help_ignores_invalid_runtime_configuration_and_metadata() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("graphit.json");
    fs::write(&config, b"invalid fixture configuration").unwrap();
    let expected = command(root.path())
        .arg("--help")
        .finite_output()
        .expect("capture Graphit CLI output");
    let output = command(root.path())
        .env("HOME", root.path())
        .env("USERPROFILE", root.path())
        .env("GRAPHIT_BUILD_BRAND", "runtime override")
        .env("GRAPHIT_BUILD_VERSION", "runtime override")
        .arg("--help")
        .finite_output()
        .expect("capture Graphit CLI output");
    assert_eq!(
        output.status.code(),
        Some(0),
        "Graphit CLI {:?}: status={:?}",
        env!("CARGO_BIN_EXE_graphit"),
        output.status,
    );
    assert_eq!(output.stdout, expected.stdout);
    assert!(output.stderr.is_empty());
    assert_eq!(fs::read(config).unwrap(), b"invalid fixture configuration");
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
fn nested_package_help_and_version_conflicts_use_the_central_parser() {
    let root = tempfile::tempdir().unwrap();
    let output = command(root.path())
        .args(["package", "--help"])
        .finite_output()
        .expect("capture Graphit CLI output");
    assert_eq!(
        output.status.code(),
        Some(0),
        "Graphit CLI {:?}: status={:?}",
        env!("CARGO_BIN_EXE_graphit"),
        output.status,
    );
    assert!(output.stderr.is_empty());
    let help = String::from_utf8(output.stdout).unwrap();
    for name in ["export", "inspect", "import"] {
        assert!(help.contains(name));
    }
    for args in [
        vec!["--version", "package"],
        vec!["--version", "package", "inspect", "--input", "absent.zip"],
    ] {
        let output = command(root.path())
            .args(args)
            .finite_output()
            .expect("capture Graphit CLI output");
        assert_eq!(
            output.status.code(),
            Some(2),
            "Graphit CLI {:?}: status={:?}",
            env!("CARGO_BIN_EXE_graphit"),
            output.status,
        );
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }
    assert!(fs::read_dir(root.path()).unwrap().next().is_none());
}

#[test]
fn human_config_is_default_and_json_is_explicit() {
    let root = tempfile::tempdir().unwrap();
    let installation = root.path().join("installation");
    for (json, expected) in [
        (false, "Configuration saved."),
        (true, "{\"changed\":false}"),
    ] {
        let mut cli = command(root.path());
        cli.args(["--global-dir"]).arg(&installation).args([
            "config",
            "--global",
            "set",
            "custom.test",
            "hello",
        ]);
        if json {
            cli.arg("--json");
        }
        let output = cli.finite_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), expected);
    }
    let values = command(root.path())
        .arg("--global-dir")
        .arg(&installation)
        .args(["config", "--global", "get", "custom.test"])
        .finite_output()
        .unwrap();
    let text = String::from_utf8(values.stdout).unwrap();
    assert!(text.contains("Value: hello"), "{text}");
    assert!(text.contains("Source: global"), "{text}");
    assert!(!text.contains("{\"kind\""));
}

#[test]
fn record_commands_have_lean_help_and_reject_usage_without_startup() {
    let root = tempfile::tempdir().unwrap();
    for (path, expected) in [
        (
            vec!["task", "find"],
            vec!["[TEXT]", "--status <STATUS>", "--project <PROJECT>"],
        ),
        (vec!["task", "get"], vec!["<ID>", "--history", "--comments"]),
        (
            vec!["task", "save"],
            vec![
                "--kind <KIND>",
                "--acceptance <ACCEPTANCE>",
                "--reference <TYPE:ID:RELATION>",
            ],
        ),
        (
            vec!["task", "note"],
            vec!["<ID>", "<BODY>", "--next-step <NEXT_STEP>"],
        ),
        (vec!["task", "export"], vec!["--output <FILE>"]),
        (
            vec!["memory", "search"],
            vec!["[TEXT]", "--mandatory[=<MANDATORY>]", "--scope <SCOPE>"],
        ),
        (vec!["memory", "list"], vec!["[TEXT]"]),
        (vec!["memory", "get"], vec!["<ID>", "--history"]),
        (
            vec!["memory", "save"],
            vec![
                "--body-file <FILE>",
                "--tag <TAG>",
                "--important[=<IMPORTANT>]",
            ],
        ),
        (vec!["memory", "delete"], vec!["<ID>"]),
        (
            vec!["references"],
            vec!["<ID>", "--kind <KIND>", "--direction <DIRECTION>"],
        ),
        (
            vec!["knowledge", "list"],
            vec!["--view <VIEW>", "--cursor <CURSOR>"],
        ),
        (
            vec!["ast", "source"],
            vec!["--path <PATH>", "--entity <ENTITY>", "--start <START>"],
        ),
        (vec!["hub", "install"], vec!["--type <KIND>", "--id <ID>"]),
        (
            vec!["index", "run"],
            vec!["--wait-ms <MILLISECONDS>", "exits 3", "--module"],
        ),
        (vec!["projects", "list"], vec!["[QUERY]"]),
    ] {
        let output = command(root.path())
            .args(&path)
            .args(["--json", "--help"])
            .finite_output()
            .unwrap();
        assert!(output.status.success(), "{path:?}: {output:?}");
        assert!(output.stderr.is_empty());
        let help = String::from_utf8(output.stdout).unwrap();
        let help = help.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(help.contains("Usage:"));
        for expected in expected {
            assert!(
                help.contains(expected),
                "{path:?}: missing {expected}: {help}"
            );
        }
        for removed in [
            "--idempotency-key",
            "--lease-ms",
            "--expected-revision",
            "--claim-token",
            "--reason",
            "--check",
        ] {
            assert!(!help.contains(removed), "{path:?} still offers {removed}");
        }
    }
    for args in [
        vec!["task", "claim-task"],
        vec!["task", "query"],
        vec!["task", "get"],
        vec!["task", "save", "--status", "done"],
        vec!["task", "save", "--reference", "bad"],
        vec!["memory", "create", "--title", "Missing body"],
        vec!["memory", "mandatory", "--value", "true"],
        vec!["memory", "save", "--body", "a", "--body-file", "b"],
        vec!["references", "T1"],
        vec!["knowledge", "get"],
        vec!["ast", "source"],
        vec!["projects", "show"],
        vec!["projects", "list", "--project-version", "main"],
        vec![
            "projects",
            "label-set",
            "--project-id",
            "01ARZ3NDEKTSV4RRFFQ69G5FAV",
            "--key",
            "service",
        ],
    ] {
        let output = command(root.path()).args(&args).finite_output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }
    assert!(std::fs::read_dir(root.path()).unwrap().next().is_none());
}
