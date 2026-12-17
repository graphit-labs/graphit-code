use graphit_core::{file_io::SnapshotContext, file_lock::Cancellation};
use graphit_process::{
    Chunk, Counts, Failure, IgnoreChunks, IncrementalSink, InvalidRequest, Limits, Outcome, Reason,
    Request, Retention, SinkFailure, Stage, Stream, run, run_inherited,
};
use secrecy::zeroize::Zeroizing;
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tempfile::TempDir;
use tokio::time::{Instant, sleep, timeout};

fn request(dir: &Path, args: &[&str]) -> Request {
    Request {
        program: PathBuf::from(env!("CARGO_BIN_EXE_subprocess-fixture")),
        args: args.iter().map(OsString::from).collect(),
        cwd: dir.to_path_buf(),
        // Windows needs SystemRoot to load system DLLs; nothing else is inherited.
        environment: std::env::vars_os()
            .filter(|(key, _)| key.as_encoded_bytes().eq_ignore_ascii_case(b"SYSTEMROOT"))
            .chain([("GRAPHIT_PROCESS_EXPLICIT".into(), "set".into())])
            .collect(),
        stdin: None,
        limits: Limits {
            stdin_bytes: 1024 * 1024,
            stdout_bytes: 1024 * 1024,
            stderr_bytes: 1024 * 1024,
            termination_grace: Duration::from_millis(30),
            cleanup: Duration::from_secs(1),
        },
    }
}
fn original(cancellation: &Cancellation, budget: Duration) -> SnapshotContext {
    SnapshotContext::new(std::time::Instant::now() + budget, cancellation.clone())
}
async fn capture(spec: Request, context: &SnapshotContext) -> Result<Outcome, Failure> {
    run(spec, Retention::Full, &mut IgnoreChunks, context).await
}
async fn ready(path: &Path) {
    timeout(Duration::from_secs(5), async {
        while !path.exists() {
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("fixture never became ready");
}
/// The heartbeat file stops changing once its writer is dead.
async fn stopped(path: &Path) {
    let before = fs::read(path).unwrap();
    sleep(Duration::from_millis(100)).await;
    assert_eq!(before, fs::read(path).unwrap(), "descendant still alive");
}

#[tokio::test]
async fn exit_status_explicit_environment_and_binary_output() {
    let dir = TempDir::new().unwrap();
    let context = original(&Cancellation::default(), Duration::from_secs(10));
    let probe = capture(request(dir.path(), &["probe", "a b"]), &context)
        .await
        .unwrap();
    assert!(probe.status.success());
    let text = String::from_utf8(probe.transcript.unwrap().stdout().to_vec()).unwrap();
    assert!(text.contains("explicit=set"), "{text}");
    assert!(text.contains("ambient=absent"), "{text}");
    assert!(text.contains("arg=a b"), "{text}");

    let bytes = capture(request(dir.path(), &["bytes"]), &context)
        .await
        .unwrap();
    assert_eq!(bytes.status.code(), Some(7));
    let transcript = bytes.transcript.unwrap();
    assert_eq!(transcript.stdout(), [0, 255, 128, b'x']);
    assert_eq!(transcript.stderr(), [254, 0, b'e']);
    assert_eq!(
        bytes.observed,
        Counts {
            stdout: 4,
            stderr: 3
        }
    );
}

#[tokio::test]
async fn stdin_is_written_and_closed_while_output_is_read() {
    let dir = TempDir::new().unwrap();
    let context = original(&Cancellation::default(), Duration::from_secs(10));
    let mut echo = request(dir.path(), &["echo"]);
    echo.stdin = Some(Zeroizing::new(b"payload".to_vec()));
    let outcome = capture(echo, &context).await.unwrap();
    assert_eq!(outcome.transcript.unwrap().stdout(), b"payload");

    // Both directions exceed the pipe buffers, so a sequential runner would deadlock.
    let count = 256 * 1024;
    let mut duplex = request(dir.path(), &["duplex", &count.to_string()]);
    duplex.stdin = Some(Zeroizing::new(vec![b'i'; 2 * count]));
    let outcome = capture(duplex, &context).await.unwrap();
    assert!(outcome.status.success());
    assert_eq!(outcome.observed.stdout, count as u64);
    assert_eq!(outcome.observed.stderr, count as u64);
}

#[tokio::test]
async fn output_limit_is_exact_per_stream() {
    let dir = TempDir::new().unwrap();
    let context = original(&Cancellation::default(), Duration::from_secs(10));
    let mut exact = request(dir.path(), &["flood", "4096"]);
    exact.limits.stdout_bytes = 4096;
    exact.limits.stderr_bytes = 4096;
    assert!(capture(exact, &context).await.unwrap().status.success());

    for stream in [Stream::Stdout, Stream::Stderr] {
        let mut over = request(dir.path(), &["flood", "4097"]);
        over.limits.stdout_bytes = 4097;
        over.limits.stderr_bytes = 4097;
        match stream {
            Stream::Stdout => over.limits.stdout_bytes = 4096,
            Stream::Stderr => over.limits.stderr_bytes = 4096,
        }
        let failure = capture(over, &context).await.unwrap_err();
        assert_eq!(failure.reason, Reason::OutputLimit(stream));
    }
}

#[tokio::test]
async fn invalid_requests_and_spawn_failures_start_nothing() {
    let dir = TempDir::new().unwrap();
    let context = original(&Cancellation::default(), Duration::from_secs(10));
    let mut relative = request(dir.path(), &["probe", "x"]);
    relative.program = PathBuf::from("subprocess-fixture");
    let failure = capture(relative, &context).await.unwrap_err();
    assert_eq!(failure.reason, Reason::Invalid(InvalidRequest::Program));

    let mut budget = request(dir.path(), &["probe", "x"]);
    budget.limits.termination_grace = budget.limits.cleanup;
    let failure = capture(budget, &context).await.unwrap_err();
    assert_eq!(failure.reason, Reason::Invalid(InvalidRequest::Budget));

    let mut input = request(dir.path(), &["echo"]);
    input.limits.stdin_bytes = 1;
    input.stdin = Some(Zeroizing::new(b"xy".to_vec()));
    let failure = capture(input, &context).await.unwrap_err();
    assert_eq!(failure.reason, Reason::Invalid(InvalidRequest::StdinLimit));

    let mut absent = request(dir.path(), &[]);
    absent.program = dir.path().join("absent-native-program.exe");
    let failure = capture(absent, &context).await.unwrap_err();
    assert!(matches!(failure.reason, Reason::Io(Stage::Spawn, _)));
    assert!(failure.status.is_none());

    let cancelled = Cancellation::default();
    cancelled.cancel();
    let marker = dir.path().join("never");
    let failure = capture(
        request(dir.path(), &["ready", marker.to_str().unwrap()]),
        &original(&cancelled, Duration::from_secs(10)),
    )
    .await
    .unwrap_err();
    assert_eq!(failure.reason, Reason::Cancelled);
    sleep(Duration::from_millis(50)).await;
    assert!(!marker.exists());
}

#[tokio::test]
async fn cancellation_deadline_and_leader_exit_kill_the_tree() {
    let dir = TempDir::new().unwrap();
    for mode in ["cancel", "deadline", "exit"] {
        let heartbeat = dir.path().join(mode);
        let fixture = if mode == "exit" { "tree-exit" } else { "tree" };
        let spec = request(dir.path(), &[fixture, heartbeat.to_str().unwrap()]);
        let token = Cancellation::default();
        let context = original(&token, Duration::from_secs(3));
        let task = tokio::spawn(async move { capture(spec, &context).await });
        ready(&heartbeat).await;
        if mode == "cancel" {
            token.cancel();
        }
        let start = Instant::now();
        let result = timeout(Duration::from_secs(6), task)
            .await
            .unwrap()
            .unwrap();
        assert!(start.elapsed() < Duration::from_secs(6));
        match mode {
            "exit" => assert_eq!(result.unwrap().status.code(), Some(7)),
            "cancel" => assert_eq!(result.unwrap_err().reason, Reason::Cancelled),
            _ => assert_eq!(result.unwrap_err().reason, Reason::TimedOut),
        }
        stopped(&heartbeat).await;
    }
}

#[tokio::test]
async fn dropping_the_run_kills_the_tree() {
    let dir = TempDir::new().unwrap();
    let heartbeat = dir.path().join("aborted");
    let spec = request(dir.path(), &["tree", heartbeat.to_str().unwrap()]);
    let context = original(&Cancellation::default(), Duration::from_secs(10));
    let task = tokio::spawn(async move { capture(spec, &context).await });
    ready(&heartbeat).await;
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    stopped(&heartbeat).await;
}

#[cfg(unix)]
#[tokio::test]
async fn cancellation_sends_sigterm_before_the_kill() {
    let dir = TempDir::new().unwrap();
    let marker = dir.path().join("graceful");
    let mut spec = request(dir.path(), &["term", marker.to_str().unwrap()]);
    spec.limits.termination_grace = Duration::from_millis(500);
    let token = Cancellation::default();
    let context = original(&token, Duration::from_secs(10));
    let task = tokio::spawn(async move { capture(spec, &context).await });
    ready(&marker).await;
    token.cancel();
    let failure = task.await.unwrap().unwrap_err();
    assert_eq!(failure.reason, Reason::Cancelled);
    assert!(marker.with_extension("term").exists());
}

#[tokio::test]
async fn service_context_runs_until_cancelled() {
    let dir = TempDir::new().unwrap();
    let marker = dir.path().join("service");
    let stop = Cancellation::default();
    let context = SnapshotContext::service(stop.clone());
    let spec = request(dir.path(), &["ready", marker.to_str().unwrap()]);
    let task = tokio::spawn(async move { capture(spec, &context).await });
    ready(&marker).await;
    sleep(Duration::from_millis(50)).await;
    assert!(!task.is_finished());
    stop.cancel();
    let failure = timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert_eq!(failure.reason, Reason::Cancelled);
}

struct Recorder {
    chunks: Vec<(Stream, Vec<u8>)>,
    reject_after: Option<usize>,
}
impl IncrementalSink for Recorder {
    async fn push<'a>(
        &'a mut self,
        chunk: Chunk<'a>,
        _: &'a SnapshotContext,
    ) -> Result<(), SinkFailure> {
        if self
            .reject_after
            .is_some_and(|limit| self.chunks.len() >= limit)
        {
            return Err(SinkFailure::ConsumerFailed);
        }
        self.chunks.push((chunk.stream(), chunk.bytes().to_vec()));
        Ok(())
    }
}

#[tokio::test]
async fn sink_receives_each_stream_in_order_and_can_stop_the_run() {
    let dir = TempDir::new().unwrap();
    let context = original(&Cancellation::default(), Duration::from_secs(10));
    let count = 200_000;
    let mut sink = Recorder {
        chunks: Vec::new(),
        reject_after: None,
    };
    let outcome = run(
        request(dir.path(), &["sequence", &count.to_string()]),
        Retention::None,
        &mut sink,
        &context,
    )
    .await
    .unwrap();
    assert!(outcome.transcript.is_none());
    for stream in [Stream::Stdout, Stream::Stderr] {
        let bytes: Vec<u8> = sink
            .chunks
            .iter()
            .filter(|(s, _)| *s == stream)
            .flat_map(|(_, b)| b.iter().copied())
            .collect();
        assert_eq!(bytes.len(), count);
        assert!(bytes.iter().enumerate().all(|(i, b)| *b == (i % 251) as u8));
    }

    let mut rejecting = Recorder {
        chunks: Vec::new(),
        reject_after: Some(1),
    };
    let failure = run(
        request(dir.path(), &["flood", "1000000"]),
        Retention::None,
        &mut rejecting,
        &context,
    )
    .await
    .unwrap_err();
    assert_eq!(failure.reason, Reason::Sink(SinkFailure::ConsumerFailed));
}

#[tokio::test]
async fn inherited_stdio_reports_status_and_stops_on_cancel() {
    let dir = TempDir::new().unwrap();
    let output = dir.path().join("inherited");
    let file = fs::File::create(&output).unwrap();
    let context = SnapshotContext::service(Cancellation::default());
    let status = run_inherited(
        request(dir.path(), &["probe", "inherited"]),
        Stdio::null(),
        Stdio::from(file),
        &context,
    )
    .await
    .unwrap();
    assert!(status.success());
    assert!(
        fs::read_to_string(&output)
            .unwrap()
            .contains("arg=inherited")
    );

    let heartbeat = dir.path().join("inherited-tree");
    let stop = Cancellation::default();
    let context = SnapshotContext::service(stop.clone());
    let spec = request(dir.path(), &["tree", heartbeat.to_str().unwrap()]);
    let task =
        tokio::spawn(
            async move { run_inherited(spec, Stdio::null(), Stdio::null(), &context).await },
        );
    ready(&heartbeat).await;
    stop.cancel();
    let failure = task.await.unwrap().unwrap_err();
    assert_eq!(failure.reason, Reason::Cancelled);
    stopped(&heartbeat).await;
}

#[cfg(unix)]
#[tokio::test]
async fn detached_child_survives_commit_and_cancel_stops_it() {
    let dir = TempDir::new().unwrap();
    let marker = dir.path().join("detached");
    let started = graphit_process::spawn_detached(request(
        dir.path(),
        &["heartbeat", marker.to_str().unwrap()],
    ))
    .unwrap();
    assert!(started.pid() > 0);
    ready(&marker).await;
    started.cancel().await;
    stopped(&marker).await;

    let committed = dir.path().join("committed");
    let mut started = graphit_process::spawn_detached(request(
        dir.path(),
        &["heartbeat", committed.to_str().unwrap()],
    ))
    .unwrap();
    ready(&committed).await;
    assert!(started.try_wait().unwrap().is_none());
    let pid = started.pid();
    started.commit();
    let before = fs::read(&committed).unwrap();
    sleep(Duration::from_millis(100)).await;
    assert_ne!(
        before,
        fs::read(&committed).unwrap(),
        "committed daemon died"
    );
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(pid as i32),
        nix::sys::signal::Signal::SIGKILL,
    )
    .unwrap();
}

/// One isolated child cannot read another's environment, nor this process'; its own still opens.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn isolated_children_cannot_read_each_other() {
    use graphit_process::{Isolation, run_isolated, spawn_piped};

    let dir = TempDir::new().unwrap();
    let domain = Isolation::Domain { mounts: false };
    assert!(domain.enforced(), "this kernel has no Landlock");
    let marker = dir.path().join("ready");
    let secret = spawn_piped(
        &request(dir.path(), &["ready", marker.to_str().unwrap()]),
        domain,
    )
    .unwrap();
    ready(&marker).await;
    let other = secret.id().unwrap().to_string();
    let parent = std::process::id().to_string();
    let cancellation = Cancellation::default();
    let context = original(&cancellation, Duration::from_secs(10));
    let mut seen = Vec::new();
    for isolation in [Isolation::None, domain] {
        let outcome = run_isolated(
            request(dir.path(), &["peek", &other, &parent, "self"]),
            isolation,
            Retention::Full,
            &mut IgnoreChunks,
            &context,
        )
        .await
        .unwrap();
        let output = outcome.transcript.unwrap();
        seen.push(String::from_utf8(output.stdout().to_vec()).unwrap());
    }
    assert_eq!(seen, ["open\nopen\nopen\n", "denied\ndenied\nopen\n"]);
    // The isolated child still stops on request.
    assert!(secret.terminate().await.is_some());
}
