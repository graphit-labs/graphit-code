//! Worker jobs against a fake Broker and a local repository reached through the SSH path:
//! a stand-in `ssh` on `PATH` records its arguments and runs the remote command locally.
use super::{
    BrokerClient, Cache, CacheLimits, Worker, WorkerSettings,
    git::GitSettings,
    wire::{
        BranchFilters, CompleteRequest, JobLease, LeasedJob, LeasedProject, LeasedRepository,
        Publication,
    },
};
use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    routing::{post, put},
};
use graphit_core::file_lock::Cancellation;
use secrecy::SecretString;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    time::Duration,
};

const PROJECT: &str = "01J9ZQ6M3V8Y5G2K7T4R1N0P9A";

#[derive(Default)]
struct Fake {
    completed: Mutex<Vec<(String, CompleteRequest)>>,
    beats: Mutex<u32>,
}
async fn broker(fake: Arc<Fake>) -> String {
    async fn complete(
        State(fake): State<Arc<Fake>>,
        axum::extract::Path(id): axum::extract::Path<String>,
        Json(request): Json<CompleteRequest>,
    ) -> Json<Value> {
        fake.completed.lock().unwrap().push((id, request));
        Json(json!({"state":"succeeded"}))
    }
    async fn heartbeat(State(fake): State<Arc<Fake>>) -> Json<Value> {
        *fake.beats.lock().unwrap() += 1;
        Json(json!({"lease_expires_at":"2030-01-01T00:00:00Z"}))
    }
    let app = Router::new()
        .route(
            "/v1/indexing/workers/{id}",
            put(|| async { StatusCode::NO_CONTENT }),
        )
        .route(
            "/v1/indexing/jobs/lease",
            post(|| async { StatusCode::NO_CONTENT }),
        )
        .route("/v1/indexing/jobs/{id}/heartbeat", post(heartbeat))
        // A job installation signs in with its job token: the bot, a service identity.
        .route(
            "/v1/identity",
            axum::routing::get(|| async {
                Json(json!({"issuer":"local","subject":"graphit-indexer",
                    "username":"graphit-indexer","name":null,"organization":null,"teams":[],
                    "kind":"service","expires_in":3600}))
            }),
        )
        .route("/v1/indexing/jobs/{id}/complete", post(complete))
        .with_state(fake);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{address}")
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// An origin with `main` (marked) and `plain` (no marker); returns (origin, main, plain).
fn origin(root: &Path) -> (PathBuf, String, String) {
    let work = root.join("work");
    std::fs::create_dir_all(work.join(".graphit")).unwrap();
    git(&work, &["init", "-q", "-b", "main"]);
    std::fs::write(
        work.join(".graphit/project.json"),
        format!(r#"{{"id":"{PROJECT}","name":"demo","ephemeral":false}}"#),
    )
    .unwrap();
    std::fs::write(work.join("README.md"), "# demo\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "one"]);
    let main = git(&work, &["rev-parse", "HEAD"]);
    git(&work, &["checkout", "-q", "-b", "plain"]);
    git(&work, &["rm", "-q", "-r", ".graphit"]);
    git(&work, &["commit", "-q", "-m", "unmarked"]);
    let plain = git(&work, &["rev-parse", "HEAD"]);
    git(&work, &["checkout", "-q", "main"]);
    let origin = root.join("origin.git");
    git(
        root,
        &[
            "clone",
            "-q",
            "--bare",
            work.to_str().unwrap(),
            origin.to_str().unwrap(),
        ],
    );
    (origin, main, plain)
}

/// A stand-in `ssh`: records its arguments, then runs the remote command locally.
fn fake_ssh(bin: &Path) {
    std::fs::create_dir_all(bin).unwrap();
    let script = bin.join("ssh");
    std::fs::write(
        &script,
        "#!/bin/sh\nprintf '%s\\n' \"$@\" >> \"$(dirname \"$0\")/argv\"\nwhile [ $# -gt 1 ]; do shift; done\nexec sh -c \"$1\"\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn worker(root: &Path, endpoint: &str) -> Arc<Worker> {
    worker_with(root, endpoint, PathBuf::from("/nonexistent/graphit"))
}
fn worker_with(root: &Path, endpoint: &str, graphit: PathBuf) -> Arc<Worker> {
    let bin = root.join("bin");
    fake_ssh(&bin);
    let key = root.join("id_ed25519");
    std::fs::write(&key, "not a real key").unwrap();
    let known_hosts = root.join("known_hosts");
    std::fs::write(&known_hosts, "").unwrap();
    let path = std::env::join_paths(std::iter::once(bin.clone()).chain(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    )))
    .unwrap();
    let git = GitSettings {
        git: which::which("git").unwrap(),
        home: root.into(),
        path: path.clone(),
        ssh_auth_sock: None,
        key_file: Some(key.clone()),
        known_hosts_file: known_hosts.clone(),
        config_file: None,
        connect_timeout: Duration::from_secs(5),
        https: None,
        ca_file: None,
    };
    let limits = CacheLimits {
        max_bytes: 1 << 30,
        max_repositories: 10,
        fetch_timeout: Duration::from_secs(60),
        max_fetch_bytes: 1 << 30,
    };
    let work_dir = root.join("work_dir");
    let settings = WorkerSettings {
        broker_endpoint: endpoint.into(),
        credential: SecretString::from("gb_sc_worker"),
        work_dir: work_dir.clone(),
        concurrency: 1,
        job_timeout: Duration::from_secs(120),
        allowed_hosts: Vec::new(),
        key_file: Some(key),
        known_hosts_file: known_hosts,
        config_file: None,
        connect_timeout: Duration::from_secs(5),
        cache: limits.clone(),
        https: None,
        ca_file: None,
    };
    Arc::new(Worker {
        cache: Cache::new(&work_dir, limits, git).unwrap(),
        broker: BrokerClient::new(endpoint, SecretString::from("gb_sc_worker")).unwrap(),
        settings,
        id: "worker-test".into(),
        graphit,
        environment: vec![("PATH".into(), path)],
        home: root.into(),
        docker: None,
    })
}

/// `job` whose publication (and job installation sign-in) goes to the fake Broker.
fn at(mut job: LeasedJob, endpoint: &str) -> LeasedJob {
    if let Some(publication) = job.publication.as_mut() {
        publication.provider_endpoint = endpoint.into();
    }
    job
}
fn job(kind: &str, origin: &Path, branch: Option<&str>, commit: Option<&str>) -> LeasedJob {
    LeasedJob {
        job: JobLease {
            id: format!(
                "01J9ZQ6M3V8Y5G2K7T4R1N0{}",
                match kind {
                    "probe" => "AAA",
                    "scan" => "BBB",
                    "retire" => "DDD",
                    "prune" => "EEE",
                    "gc" => "FFF",
                    _ => "CCC",
                }
            ),
            kind: kind.into(),
            attempt: 1,
            lease_expires_at: "2030-01-01T00:00:00Z".into(),
            deadline: "2030-01-01T00:00:00Z".into(),
            lease_ttl_ms: 8_000,
        },
        repository: LeasedRepository {
            id: "01J9ZQ6M3V8Y5G2K7T4R1N0REP".into(),
            url: format!("ssh://git@localhost{}", origin.display()),
            provider: "generic".into(),
            default_branch: Some("main".into()),
            branches: BranchFilters::default(),
            submodules: false,
            partial_clone: false,
        },
        branch: branch.map(str::to_owned),
        commit: commit.map(str::to_owned),
        project: (kind != "probe" && kind != "scan").then(|| LeasedProject {
            id: PROJECT.into(),
            name: "demo".into(),
            is_default_branch: true,
        }),
        publication: (kind != "probe" && kind != "scan").then(|| Publication {
            provider_endpoint: "http://127.0.0.1:1".into(),
            artifact_id: "branch/main".into(),
            version: "000000000000".into(),
            name: "demo".into(),
            description: "Branch".into(),
            tags: Vec::new(),
            author: "graphit-indexer".into(),
            retain: 3,
            publish: true,
            alias: None,
        }),
        token: (kind != "probe" && kind != "scan").then(|| "gb_ij_token".into()),
        purge: Vec::new(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_scan_and_index_checks_run_through_the_ssh_path() {
    let dir = tempfile::tempdir().unwrap();
    let (origin, main, plain) = origin(dir.path());
    let fake = Arc::new(Fake::default());
    let endpoint = broker(fake.clone()).await;
    let worker = worker(dir.path(), &endpoint);
    let cancel = Cancellation::default();

    assert_eq!(
        worker
            .run_job(job("probe", &origin, None, None), cancel.clone())
            .await,
        None
    );
    let (_, probe) = fake.completed.lock().unwrap().pop().unwrap();
    assert_eq!(probe.outcome, "succeeded", "{:?}", probe.log_tail);
    let result = probe.result.unwrap();
    assert_eq!(result["default_branch"], "main");
    assert_eq!(result["marker"]["id"], PROJECT);
    assert_eq!(result["marker"]["ephemeral"], false);

    // Git ran ssh strictly, in batch mode, with only the configured key.
    let argv = std::fs::read_to_string(dir.path().join("bin/argv")).unwrap();
    for expected in [
        "BatchMode=yes",
        "StrictHostKeyChecking=yes",
        &format!(
            "UserKnownHostsFile={}",
            dir.path().join("known_hosts").display()
        ),
        "IdentitiesOnly=yes",
        "git@localhost",
    ] {
        assert!(
            argv.lines().any(|line| line == expected),
            "{expected}: {argv}"
        );
    }

    assert_eq!(
        worker
            .run_job(job("scan", &origin, None, None), cancel.clone())
            .await,
        None
    );
    let (_, scan) = fake.completed.lock().unwrap().pop().unwrap();
    assert_eq!(scan.outcome, "succeeded", "{:?}", scan.log_tail);
    let result = scan.result.unwrap();
    let branches = result["branches"].as_array().unwrap();
    let by_name = |name: &str| branches.iter().find(|b| b["name"] == name).unwrap().clone();
    assert_eq!(by_name("main")["sha"], main.as_str());
    assert_eq!(by_name("main")["marker"]["id"], PROJECT);
    assert_eq!(by_name("plain")["sha"], plain.as_str());
    assert!(by_name("plain")["marker"].is_null());

    // A stale commit is superseded before anything is indexed.
    let stale = "0".repeat(40);
    assert_eq!(
        worker
            .run_job(
                job("index", &origin, Some("main"), Some(&stale)),
                cancel.clone()
            )
            .await,
        None
    );
    let (_, superseded) = fake.completed.lock().unwrap().pop().unwrap();
    assert_eq!(superseded.outcome, "superseded");

    // A branch without a marker reports its status instead of indexing.
    assert_eq!(
        worker
            .run_job(
                job("index", &origin, Some("plain"), Some(&plain)),
                cancel.clone()
            )
            .await,
        None
    );
    let (_, unmarked) = fake.completed.lock().unwrap().pop().unwrap();
    assert_eq!(unmarked.outcome, "succeeded");
    assert_eq!(unmarked.result.unwrap()["branch_status"], "no_marker");

    // An index job's checkout has the branch checked out at the job's commit, so the daemon
    // reads the branch as the project version; it is independent of the cache's refs.
    let checkout = dir.path().join("checkout");
    {
        let repo = worker
            .cache
            .lock("01J9ZQ6M3V8Y5G2K7T4R1N0REP")
            .await
            .unwrap();
        repo.checkout(&checkout, Some("feature/x"), &main, None, &cancel)
            .await
            .unwrap();
    }
    assert_eq!(
        git(&checkout, &["symbolic-ref", "HEAD"]),
        "refs/heads/feature/x"
    );
    assert_eq!(git(&checkout, &["rev-parse", "HEAD"]), main);
    assert!(checkout.join(".graphit/project.json").is_file());

    // Job directories are removed and the clone stays cached.
    let jobs = dir.path().join("work_dir/jobs");
    assert!(std::fs::read_dir(&jobs).map_or(true, |mut d| d.next().is_none()));
    assert!(
        dir.path()
            .join("work_dir/cache/01J9ZQ6M3V8Y5G2K7T4R1N0REP.git/HEAD")
            .is_file()
    );

    // A URL outside the allowed form fails permanently without running git.
    let mut bad = job("probe", &origin, None, None);
    bad.repository.url = format!("file://{}", origin.display());
    assert_eq!(
        worker.run_job(bad, cancel.clone()).await.as_deref(),
        Some("invalid_url")
    );
}

/// A stand-in `graphit` for job daemons: `daemon foreground` idles, `daemon status` answers
/// running, and catalog edits print a receipt (the AST catalog does not exist). Every call's
/// arguments are appended to `calls`.
fn fake_graphit(root: &Path) -> PathBuf {
    let path = root.join("fake-graphit");
    let calls = root.join("calls");
    std::fs::write(
        &path,
        format!(
            r#"#!/bin/sh
echo "$*" >> {calls}
case "$*" in
  *"daemon foreground"*) exec /bin/sleep 300 ;;
  *"daemon status"*) echo '{{"state":"running"}}' ;;
  *"hub purge"*"--version 222222222222"*) echo '{{"status":"purged","purge":{{"purged_versions":["111111111111"],"kept_versions":["222222222222"]}}}}' ;;
  *"hub purge"*) echo '{{"status":"purged","purge":{{"purged_versions":["111111111111"],"kept_versions":[]}}}}' ;;
  *"--kind ast"*) echo '{{"status":"error","code":"remote_catalog_not_found"}}' >&2; exit 1 ;;
  *"hub unpublish"*) echo '{{"status":"unpublished","retraction":{{"targeted_versions":["aaaaaaaaaaaa"]}}}}' ;;
  *) exit 2 ;;
esac
"#,
            calls = calls.display()
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    path
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retire_and_prune_edit_both_catalogs_through_a_job_daemon() {
    let dir = tempfile::tempdir().unwrap();
    let (origin, _, _) = origin(dir.path());
    let fake = Arc::new(Fake::default());
    let endpoint = broker(fake.clone()).await;
    let worker = worker_with(dir.path(), &endpoint, fake_graphit(dir.path()));
    let cancel = Cancellation::default();

    // The default branch's retirement takes the alias out too.
    let mut retire = at(job("retire", &origin, Some("main"), None), &endpoint);
    retire.publication.as_mut().unwrap().alias = Some("branch/default".into());
    assert_eq!(worker.run_job(retire, cancel.clone()).await, None);
    let (_, retired) = fake.completed.lock().unwrap().pop().unwrap();
    assert_eq!(retired.outcome, "succeeded", "{:?}", retired.log_tail);
    // Knowledge lost its version; the AST catalog did not exist, which is not an error.
    assert_eq!(
        retired.result.unwrap(),
        json!({"unpublished":[
            {"type":"knowledge","id":"branch/main","version":"aaaaaaaaaaaa"},
            {"type":"knowledge","id":"branch/default","version":"aaaaaaaaaaaa"}]})
    );
    let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap();
    for kind in ["knowledge", "ast"] {
        for id in ["branch/main", "branch/default"] {
            assert!(
                calls.lines().any(|line| line.contains("hub unpublish")
                    && line.contains(&format!("--producer {PROJECT} --kind {kind} --id {id}"))
                    && line.ends_with("--all-versions")),
                "{calls}"
            );
        }
    }

    assert_eq!(
        worker
            .run_job(
                at(job("prune", &origin, Some("main"), None), &endpoint),
                cancel.clone(),
            )
            .await,
        None
    );
    let (_, pruned) = fake.completed.lock().unwrap().pop().unwrap();
    assert_eq!(pruned.outcome, "succeeded", "{:?}", pruned.log_tail);
    let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap();
    assert!(
        calls
            .lines()
            .any(|line| line.contains("--kind knowledge") && line.ends_with("--retain 3")),
        "{calls}"
    );
    // The job installation was removed with its directory.
    let jobs = dir.path().join("work_dir/jobs");
    assert!(std::fs::read_dir(&jobs).map_or(true, |mut d| d.next().is_none()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gc_purges_only_its_branch_and_reports_kept_snapshots() {
    let dir = tempfile::tempdir().unwrap();
    let (origin, _, _) = origin(dir.path());
    let fake = Arc::new(Fake::default());
    let endpoint = broker(fake.clone()).await;
    let worker = worker_with(dir.path(), &endpoint, fake_graphit(dir.path()));
    let cancel = Cancellation::default();
    let snapshot = |kind: &str, id: &str, version: &str| super::wire::Snapshot {
        artifact_type: kind.into(),
        id: id.into(),
        version: version.into(),
    };
    let mut gc = at(job("gc", &origin, Some("main"), None), &endpoint);
    gc.publication.as_mut().unwrap().alias = Some("branch/default".into());
    gc.purge = vec![
        snapshot("knowledge", "branch/main", "111111111111"),
        snapshot("knowledge", "branch/main", "222222222222"),
        snapshot("ast", "branch/default", "111111111111"),
    ];
    assert_eq!(worker.run_job(gc, cancel.clone()).await, None);
    let (_, done) = fake.completed.lock().unwrap().pop().unwrap();
    assert_eq!(done.outcome, "succeeded", "{:?}", done.log_tail);
    assert_eq!(
        done.result.unwrap(),
        json!({"purged":[
            {"type":"ast","id":"branch/default","version":"111111111111"},
            {"type":"knowledge","id":"branch/main","version":"111111111111"}],
            "kept":[{"type":"knowledge","id":"branch/main","version":"222222222222"}]})
    );
    let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap();
    assert!(
        calls.lines().any(|line| line.contains(&format!(
            "hub purge --provider broker --producer {PROJECT} --kind knowledge --id branch/main \
             --version 111111111111 --version 222222222222"
        ))),
        "{calls}"
    );
    // Another branch's snapshot is refused before anything runs.
    let mut foreign = job("gc", &origin, Some("main"), None);
    foreign.purge = vec![snapshot("ast", "branch/other", "111111111111")];
    assert_eq!(
        worker.run_job(foreign, cancel.clone()).await.as_deref(),
        Some("invalid_lease")
    );
    let jobs = dir.path().join("work_dir/jobs");
    assert!(std::fs::read_dir(&jobs).map_or(true, |mut d| d.next().is_none()));
}

/// A job daemon gets `docker` (and the worker's Docker and AST settings) exactly when the
/// worker's Docker answers, so it indexes like the client: SCIP images first, else native.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_job_gets_docker_only_when_the_workers_docker_answers() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(Fake::default());
    let endpoint = broker(fake).await;
    let mut worker = Arc::into_inner(worker(dir.path(), &endpoint)).unwrap();
    let docker = dir.path().join("docker");
    let seen = dir.path().join("docker-env");
    std::fs::write(
        &docker,
        format!(
            "#!/bin/sh\nenv > {seen}\n[ \"$DOCKER_HOST\" = unix:///run/gt-docker.sock ] || exit 1\n\
             [ \"$*\" = 'version --format {{{{.Server.Version}}}}' ] && echo 27.1.1\n",
            seen = seen.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o755)).unwrap();
    worker.environment.extend([
        ("DOCKER_HOST".into(), "unix:///run/gt-docker.sock".into()),
        ("GRAPHIT_AST_SCIP_PULL_POLICY".into(), "never".into()),
        (
            "GRAPHIT_AST__SCIP__IMAGE_REPOSITORY".into(),
            "registry.example/graphit-scip".into(),
        ),
        ("GRAPHIT_INDEXING__RUN_JOBS".into(), "true".into()),
        ("SECRET_TOKEN".into(), "x".into()),
    ]);

    // No `docker` on the worker's PATH: native only.
    assert!(worker.docker().await.is_none());
    worker.docker = Some(docker.clone());
    assert_eq!(
        worker.docker().await,
        Some((docker.clone(), "27.1.1".into()))
    );
    let env = std::fs::read_to_string(&seen).unwrap();
    assert!(!env.contains("SECRET_TOKEN"), "{env}");

    let job_dir = dir.path().join("job");
    let bin = worker.job_path(&job_dir, Some(&docker)).unwrap();
    assert_eq!(std::fs::read_link(bin.join("docker")).unwrap(), docker);
    let env = worker.job_environment(&job_dir.join("state"), &bin, true);
    let get = |name: &str| {
        env.iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.to_str().unwrap().to_owned())
    };
    assert_eq!(
        get("DOCKER_HOST").as_deref(),
        Some("unix:///run/gt-docker.sock")
    );
    assert_eq!(
        get("GRAPHIT_AST_SCIP_PULL_POLICY").as_deref(),
        Some("never")
    );
    assert_eq!(
        get("GRAPHIT_AST__SCIP__IMAGE_REPOSITORY").as_deref(),
        Some("registry.example/graphit-scip")
    );
    assert_eq!(get("GRAPHIT_INDEXING__RUN_JOBS"), None);
    assert_eq!(get("SECRET_TOKEN"), None);

    // A Docker that does not answer (no daemon, no socket) leaves the job without `docker`.
    worker.environment.retain(|(k, _)| k != "DOCKER_HOST");
    assert!(worker.docker().await.is_none());
    let other = dir.path().join("other");
    let bin = worker.job_path(&other, None).unwrap();
    assert!(!bin.join("docker").exists());
    let env = worker.job_environment(&other.join("state"), &bin, false);
    assert!(
        !env.iter()
            .any(|(k, _)| k.to_str().unwrap().starts_with("DOCKER_"))
    );
}

/// Origins for submodule checkouts: `app` pins `vendor/lib` (relative URL, same host) and
/// `ext` (another host); `lib` pins `deep` (relative to lib). Both allow partial fetches.
fn submodule_origins(root: &Path) -> (PathBuf, String) {
    let make = |name: &str, files: &[(&str, &str)]| -> String {
        let work = root.join(format!("{name}-work"));
        std::fs::create_dir_all(&work).unwrap();
        git(&work, &["init", "-q", "-b", "main"]);
        for (path, content) in files {
            let path = work.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        git(&work, &["add", "."]);
        git(&work, &["commit", "-q", "-m", name]);
        git(&work, &["rev-parse", "HEAD"])
    };
    let publish = |name: &str| {
        let bare = root.join(format!("{name}.git"));
        git(
            root,
            &[
                "clone",
                "-q",
                "--bare",
                root.join(format!("{name}-work")).to_str().unwrap(),
                bare.to_str().unwrap(),
            ],
        );
        git(&bare, &["config", "uploadpack.allowFilter", "true"]);
        git(&bare, &["config", "uploadpack.allowAnySHA1InWant", "true"]);
    };
    let deep = make("deep", &[("deep.txt", "deep\n")]);
    publish("deep");
    let lib = make("lib", &[("lib.rs", "pub fn lib() {}\n")]);
    let lib_work = root.join("lib-work");
    git(
        &lib_work,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{deep},deep"),
        ],
    );
    std::fs::write(
        lib_work.join(".gitmodules"),
        "[submodule \"deep\"]\n\tpath = deep\n\turl = ../deep.git\n",
    )
    .unwrap();
    git(&lib_work, &["add", ".gitmodules"]);
    git(&lib_work, &["commit", "-q", "-m", "deep"]);
    let lib = {
        let _ = lib;
        git(&lib_work, &["rev-parse", "HEAD"])
    };
    publish("lib");
    make("app", &[("README.md", "# app\n")]);
    let app_work = root.join("app-work");
    git(
        &app_work,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{lib},vendor/lib"),
        ],
    );
    git(
        &app_work,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{lib},ext"),
        ],
    );
    std::fs::write(
        app_work.join(".gitmodules"),
        "[submodule \"lib\"]\n\tpath = vendor/lib\n\turl = ../lib.git\n\
         [submodule \"ext\"]\n\tpath = ext\n\turl = ssh://git@elsewhere/x.git\n\
         [submodule \"escape\"]\n\tpath = ../outside\n\turl = ../lib.git\n",
    )
    .unwrap();
    git(&app_work, &["add", ".gitmodules"]);
    git(&app_work, &["commit", "-q", "-m", "submodules"]);
    let app = git(&app_work, &["rev-parse", "HEAD"]);
    publish("app");
    (root.join("app.git"), app)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn partial_clones_check_out_same_host_submodules_recursively() {
    let dir = tempfile::tempdir().unwrap();
    let (app, commit) = submodule_origins(dir.path());
    let fake = Arc::new(Fake::default());
    let endpoint = broker(fake.clone()).await;
    let worker = worker(dir.path(), &endpoint);
    let cancel = Cancellation::default();
    let url = format!("ssh://git@localhost{}", app.display());
    let repo = "01J9ZQ6M3V8Y5G2K7T4R1N0SUB";
    let src = dir.path().join("src");
    {
        let clone = worker.cache.lock(repo).await.unwrap();
        clone.prepare(&url, true, &cancel).await.unwrap();
        clone.fetch(None, &cancel).await.unwrap();
        clone
            .checkout(&src, Some("main"), &commit, Some(&url), &cancel)
            .await
            .unwrap();
    }
    let cache = dir.path().join(format!("work_dir/cache/{repo}.git"));
    assert_eq!(
        git(
            &cache,
            &["config", "--get", "remote.origin.partialclonefilter"]
        ),
        "blob:none"
    );
    assert_eq!(
        std::fs::read_to_string(src.join("README.md")).unwrap(),
        "# app\n"
    );
    let report = worker
        .cache
        .checkout_submodules(repo, &url, &src, &commit, true, &cancel)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(src.join("vendor/lib/lib.rs")).unwrap(),
        "pub fn lib() {}\n"
    );
    assert_eq!(
        std::fs::read_to_string(src.join("vendor/lib/deep/deep.txt")).unwrap(),
        "deep\n"
    );
    assert_eq!(report.checked_out.len(), 2, "{report:?}");
    // lib.rs and .gitmodules; deep.txt is counted for deep.
    assert!(
        report
            .checked_out
            .iter()
            .any(|line| line.starts_with("vendor/lib at ") && line.ends_with("(2 files)")),
        "{report:?}"
    );
    assert!(
        report
            .skipped
            .iter()
            .any(|line| line.starts_with("ext: not on the repository's host")),
        "{report:?}"
    );
    assert!(
        report
            .skipped
            .iter()
            .any(|line| line.ends_with("unsafe path")),
        "{report:?}"
    );
    assert!(!dir.path().join("outside").exists());
    // A full clone replaces a partial one of the same repository.
    let clone = worker.cache.lock(repo).await.unwrap();
    clone.prepare(&url, false, &cancel).await.unwrap();
    assert!(
        Command::new("git")
            .args([
                "--git-dir",
                cache.to_str().unwrap(),
                "config",
                "--get",
                "extensions.partialClone"
            ])
            .output()
            .unwrap()
            .stdout
            .is_empty()
    );
}

#[test]
fn only_a_service_sign_in_to_a_broker_runs_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let installation = graphit_core::project_paths::InstallationPaths::resolve(
        graphit_core::brand::Brand::default(),
        dir.path(),
        None,
        Some(dir.path()),
    )
    .unwrap();
    // A fresh installation has the local provider: no Broker, no jobs.
    assert!(super::service_sign_in(&installation).unwrap().is_none());
    let config = |entries: &[(&str, Value)]| {
        let brand = graphit_core::brand::Brand::default();
        graphit_core::config::ConfigSnapshot::new(
            &brand,
            [graphit_core::config::ConfigDocument::new(
                &brand,
                graphit_core::config::ConfigSource::Global,
                entries
                    .iter()
                    .map(|(k, v)| (graphit_core::config::ConfigKey::new(k).unwrap(), v.clone())),
            )
            .unwrap()],
        )
        .unwrap()
    };
    let home = dir.path().join("home");
    for entries in [
        vec![("daemon.mode", json!("worker"))],
        vec![("indexing.run_jobs", json!(true))],
        vec![
            ("daemon.mode", json!("worker")),
            ("indexing.run_jobs", json!(false)),
        ],
        vec![],
    ] {
        assert!(
            WorkerSettings::read(&config(&entries), &installation, &home)
                .unwrap()
                .is_none()
        );
    }
}
