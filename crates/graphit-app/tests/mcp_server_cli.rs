//! `graphit mcp add` and `graphit mcp run` through the actual Main and the real uv, with a
//! dependency-free PEP 723 server, a private installation and a private uv cache.
use graphit_core::brand::Brand;
use serde_json::{Value, json};
use std::{
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const SERVER: &str = r#"# /// script
# requires-python = ">=3.8"
# dependencies = []
# ///
"""Echo tools for tests."""
import json
import os
import sys

print("echo server ready", file=sys.stderr, flush=True)
for line in sys.stdin:
    message = json.loads(line)
    if "id" not in message:
        continue
    method = message["method"]
    if method == "initialize":
        result = {"protocolVersion": message["params"]["protocolVersion"],
                  "capabilities": {"tools": {}}, "serverInfo": {"name": "echo", "version": "1"}}
    elif method == "tools/list":
        result = {"tools": [{"name": "echo", "inputSchema": {"type": "object"}}]}
    else:
        result = {"content": [{"type": "text", "text": os.environ.get("ECHO_TOKEN", "unset")}]}
    print(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": result}), flush=True)
"#;

struct Fixture {
    temp: tempfile::TempDir,
    global: PathBuf,
    project: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let global = temp.path().join("installation");
        let project = temp.path().join("project");
        fs::create_dir_all(project.join(Brand::default().directory())).unwrap();
        let project = fs::canonicalize(project).unwrap();
        Self {
            temp,
            global,
            project,
        }
    }
    /// The test's environment without Graphit's own variables, uv's cache kept private.
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_graphit"));
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GRAPHIT_") {
                command.env_remove(key);
            }
        }
        command
            .current_dir(&self.project)
            .env("UV_CACHE_DIR", self.temp.path().join("uv-cache"))
            .env_remove("VIRTUAL_ENV")
            .arg("--global-dir")
            .arg(&self.global)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }
    fn server(&self, folder: &Path) {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join("server.py"), SERVER).unwrap();
        let status = Command::new("uv")
            .args(["lock", "--quiet", "--script"])
            .arg(folder.join("server.py"))
            .env("UV_CACHE_DIR", self.temp.path().join("uv-cache"))
            .status()
            .expect("uv on PATH: MCP server artifact tests run the real uv");
        assert!(status.success());
    }
    /// `graphit mcp run <name>` fed `requests`, one JSON-RPC message per line, then EOF.
    fn run(&self, name: &str, requests: &[Value]) -> Output {
        let mut child = self
            .command(&["mcp", "run", name])
            .env("ECHO_TOKEN", "from-the-agent")
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        for request in requests {
            writeln!(stdin, "{request}").unwrap();
        }
        drop(stdin);
        child.wait_with_output().unwrap()
    }
}

fn answers(output: &Output) -> Vec<Value> {
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| serde_json::from_str(line.trim()).unwrap())
        .collect()
}

#[test]
fn mcp_add_writes_the_agents_entries_and_mcp_run_passes_stdio_and_environment_through() {
    let f = Fixture::new();
    let brand = f.project.join(Brand::default().directory());
    // `init` configured Codex in this project; the default agent is OpenCode.
    fs::write(
        brand.join("hosts.json"),
        r#"{"records":{"AGENTS.md#block":{"path":"AGENTS.md","kind":{"kind":"block"},"hash":"x","owners":["codex"]}}}"#,
    )
    .unwrap();

    let missing = f.command(&["mcp", "add", "echo"]).output().unwrap();
    assert!(!missing.status.success());
    assert!(
        String::from_utf8_lossy(&missing.stderr).contains("uv lock --script server.py"),
        "{}",
        String::from_utf8_lossy(&missing.stderr)
    );
    let unsafe_name = f.command(&["mcp", "run", "../echo"]).output().unwrap();
    assert!(!unsafe_name.status.success());

    f.server(&brand.join("mcp/echo"));
    let added = f
        .command(&["--json", "mcp", "add", "echo"])
        .output()
        .unwrap();
    assert!(
        added.status.success(),
        "{}",
        String::from_utf8_lossy(&added.stderr)
    );
    let report: Value = serde_json::from_slice(&added.stdout).unwrap();
    assert_eq!(report["agents"], json!(["codex", "opencode"]), "{report}");
    let opencode: Value =
        serde_json::from_str(&fs::read_to_string(f.project.join("opencode.json")).unwrap())
            .unwrap();
    assert_eq!(
        opencode["mcp"]["servers"]["echo"],
        json!({"type":"local","command":["graphit","mcp","run","echo"]})
    );
    let codex = fs::read_to_string(f.project.join(".codex/config.toml")).unwrap();
    assert!(codex.contains("[mcp_servers.echo]"), "{codex}");

    // The first run has no environment yet and syncs it; the second reuses it.
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"echo","arguments":{}}}),
    ];
    for _ in 0..2 {
        let output = f.run("echo", &requests);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let answers = answers(&output);
        assert_eq!(answers.len(), 3, "{answers:?}");
        assert_eq!(answers[0]["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(answers[1]["result"]["tools"][0]["name"], "echo");
        assert_eq!(answers[2]["result"]["content"][0]["text"], "from-the-agent");
        assert!(String::from_utf8_lossy(&output.stderr).contains("echo server ready"));
    }

    // A server installed for the machine runs where the project has none.
    f.server(&f.global.join("mcp/machine"));
    let output = f.run("machine", &requests[..1]);
    assert_eq!(
        answers(&output).len(),
        1,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    // Without uv on PATH nothing starts and the error says how to install it.
    let empty = f.temp.path().join("empty-path");
    fs::create_dir(&empty).unwrap();
    let output = f
        .command(&["mcp", "run", "echo"])
        .env("PATH", &empty)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("uv is not on PATH"), "{stderr}");
    assert!(output.stdout.is_empty());
}
