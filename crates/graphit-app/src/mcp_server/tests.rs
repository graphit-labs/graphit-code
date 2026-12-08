//! MCP server artifacts against the real uv on PATH, with dependency-free PEP 723 servers
//! and a private uv cache per test (`UV_CACHE_DIR`), so nothing outside the test's folders
//! changes.
use super::*;
use graphit_core::brand::Brand;

/// A dependency-free MCP server over stdio. `TOOLS` and `MODE` are replaced per test.
const SERVER: &str = r#"# /// script
# requires-python = ">=3.8"
# dependencies = []
# ///
"""Echo tools for tests."""
import json
import sys
import time

TOOLS = [{"name": "echo", "description": "Echo the arguments", "inputSchema": {"type": "object"}}]
MODE = "answer"

if MODE == "silent":
    time.sleep(60)
if MODE == "exit":
    print("boom: the server gave up", file=sys.stderr, flush=True)
    sys.exit(3)
for line in sys.stdin:
    message = json.loads(line)
    if "id" not in message:
        continue
    method = message["method"]
    if method == "initialize":
        result = {"protocolVersion": message["params"]["protocolVersion"],
                  "capabilities": {"tools": {}}, "serverInfo": {"name": "echo", "version": "1"}}
    elif method == "tools/list":
        result = {"tools": TOOLS}
    elif method == "tools/call":
        result = {"content": [{"type": "text", "text": json.dumps(message["params"]["arguments"])}]}
    else:
        print(json.dumps({"jsonrpc": "2.0", "id": message["id"],
                          "error": {"code": -32601, "message": "unknown method"}}), flush=True)
        continue
    print(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": result}), flush=True)
"#;

struct Fixture {
    temp: tempfile::TempDir,
    cache: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let cache = temp.path().join("uv-cache");
        Self { temp, cache }
    }
    fn uv(&self, timeout: Duration) -> Uv {
        Uv::locate(Instant::now() + timeout, &Cancellation::default())
            .expect("uv on PATH: MCP server artifact tests run the real uv")
            .with_variable("UV_CACHE_DIR", self.cache.as_os_str())
    }
    /// `folder/server.py` from `SERVER` with `replace` applied, locked when `lock`.
    fn server(&self, folder: &Path, replace: &[(&str, &str)], lock: bool) -> PathBuf {
        fs::create_dir_all(folder).unwrap();
        let mut text = SERVER.to_owned();
        for (from, to) in replace {
            assert!(text.contains(from), "{from}");
            text = text.replace(from, to);
        }
        let script = folder.join(SCRIPT);
        fs::write(&script, text).unwrap();
        if lock {
            self.lock(&script);
        }
        script
    }
    fn lock(&self, script: &Path) {
        let status = std::process::Command::new(uv_path().unwrap())
            .args(["lock", "--quiet", "--script"])
            .arg(script)
            .env("UV_CACHE_DIR", &self.cache)
            .status()
            .unwrap();
        assert!(status.success());
    }
}

fn names(directory: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn publication_checks_the_folder_the_lock_and_an_mcp_answer() {
    let f = Fixture::new();
    let folder = f.temp.path().join("echo");
    let cwd = f.temp.path();
    let uv = f.uv(Duration::from_secs(300));

    // No lock: the folder check names the command that writes it.
    let script = f.server(&folder, &[], false);
    let missing = check_publication(&folder, cwd, &uv)
        .unwrap_err()
        .to_string();
    assert!(missing.contains("uv lock --script server.py"), "{missing}");

    f.lock(&script);
    assert_eq!(
        check_publication(&folder, cwd, &uv).unwrap(),
        "Echo tools for tests."
    );
    assert_eq!(uv.probe(&script, cwd).unwrap(), 1);

    // A lock written for other metadata is stale.
    f.server(&folder, &[(">=3.8", ">=3.9")], false);
    let stale = check_publication(&folder, cwd, &uv)
        .unwrap_err()
        .to_string();
    assert!(
        stale.contains("stale") && stale.contains("--check"),
        "{stale}"
    );
    f.server(&folder, &[], true);

    // Any other file refuses the folder.
    fs::write(folder.join("helper.py"), "").unwrap();
    let extra = check_publication(&folder, cwd, &uv)
        .unwrap_err()
        .to_string();
    assert!(extra.contains("helper.py"), "{extra}");
    fs::remove_file(folder.join("helper.py")).unwrap();

    // A server without tools, one that exits and one that never answers are refused.
    f.server(&folder, &[("TOOLS = [{", "TOOLS = [] and [{")], false);
    let empty = check_publication(&folder, cwd, &uv)
        .unwrap_err()
        .to_string();
    assert!(empty.contains("lists no tools"), "{empty}");
    f.server(
        &folder,
        &[(r#"MODE = "answer""#, r#"MODE = "exit""#)],
        false,
    );
    let exited = check_publication(&folder, cwd, &uv)
        .unwrap_err()
        .to_string();
    assert!(
        exited.contains("before answering") && exited.contains("boom: the server gave up"),
        "{exited}"
    );
    f.server(
        &folder,
        &[(r#"MODE = "answer""#, r#"MODE = "silent""#)],
        false,
    );
    let started = Instant::now();
    let silent = f
        .uv(Duration::from_secs(3))
        .probe(&script, cwd)
        .unwrap_err();
    assert_eq!(silent.kind(), io::ErrorKind::TimedOut, "{silent}");
    assert!(started.elapsed() < Duration::from_secs(30));
}

#[test]
fn install_swaps_a_folder_in_only_after_its_sync_succeeds() {
    let f = Fixture::new();
    let uv = f.uv(Duration::from_secs(300));
    let parent = f.temp.path().join("project/.graphit/mcp");
    let destination = parent.join("echo");
    let first = f.temp.path().join("first");
    f.server(&first, &[], true);
    let second = f.temp.path().join("second");
    f.server(
        &second,
        &[("Echo tools for tests.", "Echo tools, second release.")],
        true,
    );
    // The lock no longer matches the script's metadata: `--locked` refuses to sync.
    let broken = f.temp.path().join("broken");
    f.server(&broken, &[], true);
    f.server(&broken, &[(">=3.8", ">=3.9")], false);

    // A failed first install writes nothing, not even the parent folder.
    let error = install_folder(&parent, "echo", &broken, None, &uv).unwrap_err();
    assert!(error.to_string().contains("--locked"), "{error}");
    assert!(!parent.exists());

    assert_eq!(
        install_folder(&parent, "echo", &first, None, &uv).unwrap(),
        FolderChange::Created
    );
    assert!(same_files(&destination, &first).unwrap());
    assert_eq!(names(&parent), ["echo"]);
    // The installed folder's own environment exists: the offline check passes.
    uv.sync(&destination.join(SCRIPT), None, true).unwrap();
    assert_eq!(uv.probe(&destination.join(SCRIPT), &parent).unwrap(), 1);
    assert_eq!(
        install_folder(&parent, "echo", &first, Some(&first), &uv).unwrap(),
        FolderChange::Unchanged
    );

    // An update whose sync fails keeps the installed release and leaves no staging behind.
    install_folder(&parent, "echo", &broken, Some(&first), &uv).unwrap_err();
    assert!(same_files(&destination, &first).unwrap());
    assert_eq!(names(&parent), ["echo"]);

    assert_eq!(
        install_folder(&parent, "echo", &second, Some(&first), &uv).unwrap(),
        FolderChange::Updated
    );
    assert!(same_files(&destination, &second).unwrap());
    assert_eq!(names(&parent), ["echo"]);
    assert_eq!(names(&destination), [SCRIPT, LOCK]);

    // A folder the user changed is neither release: it is left alone.
    let edited = fs::read_to_string(destination.join(SCRIPT)).unwrap() + "# mine\n";
    fs::write(destination.join(SCRIPT), &edited).unwrap();
    let conflict = install_folder(&parent, "echo", &first, Some(&second), &uv).unwrap_err();
    assert_eq!(conflict.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(
        fs::read_to_string(destination.join(SCRIPT)).unwrap(),
        edited
    );

    assert!(remove_folder(&parent, "echo").unwrap());
    assert!(!parent.exists());
    assert!(!remove_folder(&parent, "echo").unwrap());
    assert!(remove_folder(&parent, "../echo").is_err());
}

#[test]
fn uv_missing_is_a_coded_failure_that_explains_the_install() {
    let error = failure(io::Error::new(io::ErrorKind::NotFound, UvMissing));
    let found = find(&error).unwrap();
    assert!(found.uv_missing);
    assert!(found.to_string().contains("docs.astral.sh/uv"));
    let wrapped = io::Error::other(error);
    assert!(find(&wrapped).is_some_and(|found| found.uv_missing));
    let other = failure(io::Error::new(io::ErrorKind::InvalidData, "stale"));
    assert!(!find(&other).unwrap().uv_missing);
}

fn project(f: &Fixture) -> (InstallationPaths, ProjectPaths) {
    let brand = Brand::default();
    let installation = InstallationPaths::resolve(
        brand.clone(),
        f.temp.path(),
        None,
        Some(&f.temp.path().join("installation")),
    )
    .unwrap();
    let root = f.temp.path().join("project");
    fs::create_dir_all(root.join(brand.directory())).unwrap();
    let project = ProjectPaths::at(&root, &installation).unwrap();
    (installation, project)
}

#[test]
fn add_writes_the_run_entry_for_the_projects_agents_and_removal_takes_exactly_those() {
    let f = Fixture::new();
    let (installation, project) = project(&f);
    let root = project.root().to_owned();
    // `init` configured Codex here: it owns a piece of the project's agent files.
    fs::write(
        project.brand_directory().join("hosts.json"),
        r#"{"records":{"AGENTS.md#block":{"path":"AGENTS.md","kind":{"kind":"block"},"hash":"x","owners":["codex"]}}}"#,
    )
    .unwrap();

    let missing = add("echo", &project, &installation, NativeBinding::Claude).unwrap_err();
    assert_eq!(missing.kind(), io::ErrorKind::NotFound);
    assert!(
        missing.to_string().contains("uv lock --script server.py"),
        "{missing}"
    );
    assert!(add("../echo", &project, &installation, NativeBinding::Claude).is_err());

    f.server(&project_folder(&project).join("echo"), &[], false);
    let report = add("echo", &project, &installation, NativeBinding::Claude).unwrap();
    assert_eq!(report["agents"], json!(["claude", "codex"]), "{report}");
    assert_eq!(report["conflicts"], json!([]));
    assert_eq!(report["name"], "echo");
    let claude: Value =
        serde_json::from_str(&fs::read_to_string(root.join(".mcp.json")).unwrap()).unwrap();
    assert_eq!(
        claude["mcpServers"]["echo"],
        json!({"type":"stdio","command":"graphit","args":["mcp","run","echo"]})
    );
    assert_eq!(
        artifact::identify(&root, "echo", "graphit").unwrap(),
        // Copilot, Qoder, CodeBuddy and Warp read the same `.mcp.json` as Claude Code.
        Identity::Server(vec![
            NativeBinding::Claude,
            NativeBinding::Codex,
            NativeBinding::Copilot,
            NativeBinding::Qoder,
            NativeBinding::CodeBuddy,
            NativeBinding::Warp,
        ])
    );
    // The entry owners are not agents: a later add still finds only the configured ones.
    assert_eq!(
        agents(&project, []).unwrap(),
        BTreeSet::from([NativeBinding::Codex])
    );
    let again = add("echo", &project, &installation, NativeBinding::Claude).unwrap();
    assert_eq!(again["changed"], json!([]), "{again}");

    // An agent without a project MCP file is reported, not failed.
    let cline = write_entries(
        &installation,
        &project,
        "echo",
        &BTreeSet::from([NativeBinding::Cline]),
    )
    .unwrap();
    assert_eq!(cline["unsupported"], json!(["cline"]));

    // The same name decorated differently in one agent is a conflict for publish.
    let codex = fs::read_to_string(root.join(".codex/config.toml")).unwrap();
    fs::write(
        root.join(".codex/config.toml"),
        codex.replace(
            "[mcp_servers.echo]",
            "[mcp_servers.echo]\nenv = { TOKEN = \"x\" }",
        ),
    )
    .unwrap();
    let diverging = artifact::identify(&root, "echo", "graphit").unwrap_err();
    assert!(diverging.to_string().contains("codex"), "{diverging}");

    // Removal takes the untouched entry and leaves the one the user changed.
    let removed = remove_entries(&installation, &project, "echo").unwrap();
    assert_eq!(
        removed["conflicts"].as_array().map(Vec::len),
        Some(1),
        "{removed}"
    );
    assert!(!root.join(".mcp.json").exists());
    assert!(
        fs::read_to_string(root.join(".codex/config.toml"))
            .unwrap()
            .contains("TOKEN")
    );
    assert_eq!(
        agents(&project, []).unwrap(),
        BTreeSet::from([NativeBinding::Codex])
    );
}

#[test]
fn run_resolves_the_project_folder_before_the_installation() {
    let f = Fixture::new();
    let (installation, project) = project(&f);
    let global = global_folder(&installation).join("echo");
    f.server(&global, &[], false);
    assert_eq!(
        resolve("echo", Some(&project), &installation).unwrap(),
        global
    );
    assert_eq!(resolve("echo", None, &installation).unwrap(), global);
    let local = project_folder(&project).join("echo");
    f.server(&local, &[], false);
    assert_eq!(
        resolve("echo", Some(&project), &installation).unwrap(),
        local
    );
    let missing = resolve("other", Some(&project), &installation).unwrap_err();
    assert_eq!(missing.kind(), io::ErrorKind::NotFound);
    assert!(resolve("a/b", Some(&project), &installation).is_err());
}
