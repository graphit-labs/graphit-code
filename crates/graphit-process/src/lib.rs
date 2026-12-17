#![deny(unsafe_code)]
#![forbid(unsafe_op_in_unsafe_fn)]
//! Child processes on `tokio::process` and `process-wrap`.
//!
//! [`run`] spawns one child in its own process group (a Job Object on Windows),
//! writes its finite stdin, streams stdout and stderr to a sink with byte limits,
//! and ends on exit, cancellation or deadline. The whole tree is terminated when
//! the leader exits, when the run stops early, and when the future is dropped.
//! A [`SnapshotContext`] without a deadline runs a long-lived service until its
//! cancellation. [`run_inherited`] does the same with caller-chosen stdio, and
//! [`spawn_piped`] hands the caller the pipes of a child it talks to.

use graphit_core::file_io::SnapshotContext;
use process_wrap::tokio::{ChildWrapper, CommandWrap, KillOnDrop};
use secrecy::zeroize::Zeroizing;
use std::{
    ffi::OsString,
    fmt,
    future::Future,
    io,
    path::PathBuf,
    process::{ExitStatus, Stdio},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::ChildStdin,
    time::{Instant, sleep_until, timeout_at},
};

mod isolation;
pub use isolation::Isolation;

#[cfg(unix)]
mod detached;
#[cfg(unix)]
pub use detached::{Detached, spawn_detached};

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub stdin_bytes: usize,
    pub stdout_bytes: usize,
    pub stderr_bytes: usize,
    /// Time between the polite stop (SIGTERM) and the forced kill of the tree.
    pub termination_grace: Duration,
    /// Bound on tree termination and on draining output after the leader exits.
    pub cleanup: Duration,
}

/// Complete explicit child environment; inputs never appear in Debug or errors.
pub struct Request {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub environment: Vec<(OsString, OsString)>,
    pub stdin: Option<Zeroizing<Vec<u8>>>,
    pub limits: Limits,
}
impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request")
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Retention {
    None,
    Full,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stream {
    Stdout,
    Stderr,
}

/// One borrowed read from a child pipe.
pub struct Chunk<'a> {
    stream: Stream,
    bytes: &'a [u8],
}
impl<'a> Chunk<'a> {
    pub fn stream(&self) -> Stream {
        self.stream
    }
    pub fn bytes(&self) -> &'a [u8] {
        self.bytes
    }
}
impl fmt::Debug for Chunk<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Chunk")
            .field("stream", &self.stream)
            .field("bytes", &self.bytes.len())
            .finish()
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SinkFailure {
    Closed,
    ConsumerFailed,
}

/// Receives output in order, one chunk at a time. A pending push is dropped
/// when the run is cancelled or times out, so it must be cancellation-safe.
pub trait IncrementalSink {
    fn push<'a>(
        &'a mut self,
        chunk: Chunk<'a>,
        original: &'a SnapshotContext,
    ) -> impl Future<Output = Result<(), SinkFailure>> + Send + 'a;
}
pub struct IgnoreChunks;
impl IncrementalSink for IgnoreChunks {
    async fn push<'a>(
        &'a mut self,
        _: Chunk<'a>,
        _: &'a SnapshotContext,
    ) -> Result<(), SinkFailure> {
        Ok(())
    }
}

#[derive(Default)]
pub struct Transcript {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}
impl Transcript {
    pub fn stdout(&self) -> &[u8] {
        &self.stdout
    }
    pub fn stderr(&self) -> &[u8] {
        &self.stderr
    }
}
impl fmt::Debug for Transcript {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Transcript")
            .field("stdout_bytes", &self.stdout.len())
            .field("stderr_bytes", &self.stderr.len())
            .finish()
    }
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Counts {
    pub stdout: u64,
    pub stderr: u64,
}
#[derive(Debug)]
pub struct Outcome {
    pub status: ExitStatus,
    pub observed: Counts,
    pub transcript: Option<Transcript>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stage {
    Spawn,
    Input,
    Stdout,
    Stderr,
    Wait,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InvalidRequest {
    Program,
    WindowsExecutable,
    Cwd,
    Budget,
    StdinLimit,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reason {
    Invalid(InvalidRequest),
    Cancelled,
    TimedOut,
    OutputLimit(Stream),
    Io(Stage, io::ErrorKind),
    Sink(SinkFailure),
}
#[derive(Debug)]
pub struct Failure {
    pub reason: Reason,
    pub status: Option<ExitStatus>,
    pub observed: Counts,
    pub transcript: Option<Transcript>,
}
impl Failure {
    fn new(reason: Reason) -> Self {
        Self {
            reason,
            status: None,
            observed: Counts::default(),
            transcript: None,
        }
    }
}
impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "subprocess {:?}", self.reason)?;
        if let Some(status) = self.status {
            write!(f, " ({status})")?;
        }
        Ok(())
    }
}
impl std::error::Error for Failure {}
impl From<Failure> for io::Error {
    fn from(failure: Failure) -> Self {
        let kind = match failure.reason {
            Reason::Cancelled => io::ErrorKind::Interrupted,
            Reason::TimedOut => io::ErrorKind::TimedOut,
            Reason::Invalid(_) => io::ErrorKind::InvalidInput,
            Reason::Io(_, kind) => kind,
            Reason::OutputLimit(_) | Reason::Sink(_) => io::ErrorKind::Other,
        };
        io::Error::new(kind, failure)
    }
}

/// Run one child to completion, streaming its output to `sink`.
///
/// `original` supplies cancellation and the optional deadline. Output past a
/// stream's limit fails the run; `Retention::Full` also keeps it in memory.
pub async fn run<S: IncrementalSink>(
    request: Request,
    retention: Retention,
    sink: &mut S,
    original: &SnapshotContext,
) -> Result<Outcome, Failure> {
    run_isolated(request, Isolation::None, retention, sink, original).await
}

/// [`run`] with the child separated from the other processes of its user.
pub async fn run_isolated<S: IncrementalSink>(
    request: Request,
    isolation: Isolation,
    retention: Retention,
    sink: &mut S,
    original: &SnapshotContext,
) -> Result<Outcome, Failure> {
    validate(&request)?;
    check(original)?;
    let limits = request.limits;
    let stdin = if request.stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    };
    let mut child = Tree::spawn(&request, isolation, stdin, Stdio::piped(), Stdio::piped())?;
    let pipes = Pipes {
        stdin: child.child.stdin().take().zip(request.stdin),
        stdout: child.child.stdout().take(),
        stderr: child.child.stderr().take(),
    };
    let mut output = Output {
        limits,
        observed: Counts::default(),
        transcript: (retention == Retention::Full).then(Transcript::default),
    };
    let result = until(
        original,
        pump(&mut child, pipes, &mut output, sink, original),
    )
    .await;
    let (reason, status) = match result {
        Ok(Ok(status)) => {
            return Ok(Outcome {
                status,
                observed: output.observed,
                transcript: output.transcript,
            });
        }
        Ok(Err(stopped)) => stopped,
        Err(reason) => (reason, None),
    };
    let status = child.terminate(limits).await.or(status);
    Err(Failure {
        reason,
        status,
        observed: output.observed,
        transcript: output.transcript,
    })
}

/// Run one child whose stdin and stdout are the caller's handles; stderr is inherited.
/// Byte limits do not apply; grace and cleanup do.
pub async fn run_inherited(
    request: Request,
    stdin: Stdio,
    stdout: Stdio,
    original: &SnapshotContext,
) -> Result<ExitStatus, Failure> {
    validate(&request)?;
    check(original)?;
    let limits = request.limits;
    let mut child = Tree::spawn(&request, Isolation::None, stdin, stdout, Stdio::inherit())?;
    let result = until(original, async {
        leader(child.child.as_mut())
            .wait()
            .await
            .map_err(|error| Reason::Io(Stage::Wait, error.kind()))
    })
    .await
    .and_then(|status| status);
    let status = child.terminate(limits).await;
    match result {
        Ok(status) => Ok(status),
        Err(reason) => Err(Failure {
            status,
            ..Failure::new(reason)
        }),
    }
}

/// A child whose stdin and stdout the caller speaks a protocol over (ACP). stderr is piped
/// for diagnostics. The tree runs in its own process group (Job Object on Windows) and is
/// killed when the handle drops; [`Piped::terminate`] stops it gracefully.
pub struct Piped {
    pub stdin: Option<ChildStdin>,
    pub stdout: Option<tokio::process::ChildStdout>,
    pub stderr: Option<tokio::process::ChildStderr>,
    tree: Tree,
    limits: Limits,
}
impl Piped {
    /// The leader's process id, until it was reaped.
    pub fn id(&self) -> Option<u32> {
        self.tree.child.id()
    }
    /// Stop the tree (SIGTERM, then kill after the grace) and reap the leader.
    pub async fn terminate(mut self) -> Option<ExitStatus> {
        self.tree.terminate(self.limits).await
    }
}

/// Spawn one child with piped stdio; `request.stdin` must be empty (the caller writes).
pub fn spawn_piped(request: &Request, isolation: Isolation) -> Result<Piped, Failure> {
    validate(request)?;
    let mut tree = Tree::spawn(
        request,
        isolation,
        Stdio::piped(),
        Stdio::piped(),
        Stdio::piped(),
    )?;
    Ok(Piped {
        stdin: tree.child.stdin().take(),
        stdout: tree.child.stdout().take(),
        stderr: tree.child.stderr().take(),
        tree,
        limits: request.limits,
    })
}

fn check(original: &SnapshotContext) -> Result<(), Failure> {
    context_reason(original).map_err(Failure::new)
}
fn context_reason(original: &SnapshotContext) -> Result<(), Reason> {
    original.check().map_err(|_| {
        if original.cancellation().is_cancelled() {
            Reason::Cancelled
        } else {
            Reason::TimedOut
        }
    })
}

/// Await `work` unless the context is cancelled or its deadline passes first.
async fn until<T>(original: &SnapshotContext, work: impl Future<Output = T>) -> Result<T, Reason> {
    let deadline = async {
        match original.deadline() {
            Some(deadline) => sleep_until(deadline.into()).await,
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        biased;
        () = original.cancellation().cancelled() => Err(Reason::Cancelled),
        () = deadline => Err(Reason::TimedOut),
        value = work => Ok(value),
    }
}

fn validate(request: &Request) -> Result<(), Failure> {
    let invalid = |reason| Err(Failure::new(Reason::Invalid(reason)));
    if !request.program.is_absolute() {
        return invalid(InvalidRequest::Program);
    }
    if cfg!(windows)
        && !request
            .program
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
    {
        return invalid(InvalidRequest::WindowsExecutable);
    }
    if !request.cwd.is_absolute() {
        return invalid(InvalidRequest::Cwd);
    }
    let limits = request.limits;
    if limits.cleanup.is_zero()
        || limits.termination_grace >= limits.cleanup
        || std::time::Instant::now()
            .checked_add(limits.cleanup)
            .is_none()
    {
        return invalid(InvalidRequest::Budget);
    }
    if request
        .stdin
        .as_ref()
        .is_some_and(|input| input.len() > limits.stdin_bytes)
    {
        return invalid(InvalidRequest::StdinLimit);
    }
    Ok(())
}

/// Build the explicit command without inherited environment or shell.
fn command(request: &Request, stdin: Stdio, stdout: Stdio, stderr: Stdio) -> CommandWrap {
    CommandWrap::with_new(&request.program, |command| {
        command
            .args(&request.args)
            .current_dir(&request.cwd)
            .env_clear()
            .envs(request.environment.iter().cloned())
            .stdin(stdin)
            .stdout(stdout)
            .stderr(stderr);
    })
}

/// A spawned process tree. Dropping it before [`Tree::terminate`] reaped it kills the tree.
struct Tree {
    child: Box<dyn ChildWrapper>,
    reaped: bool,
}
impl Tree {
    fn spawn(
        request: &Request,
        isolation: Isolation,
        stdin: Stdio,
        stdout: Stdio,
        stderr: Stdio,
    ) -> Result<Self, Failure> {
        let mut command = command(request, stdin, stdout, stderr);
        command.wrap(KillOnDrop);
        #[cfg(unix)]
        command.wrap(process_wrap::tokio::ProcessGroup::leader());
        #[cfg(windows)]
        command.wrap(process_wrap::tokio::JobObject);
        isolation
            .spawn(move || Self::from_command(command))
            .map_err(|error| Failure::new(Reason::Io(Stage::Spawn, error.kind())))
    }
    fn from_command(mut command: CommandWrap) -> io::Result<Self> {
        Ok(Self {
            child: command.spawn()?,
            reaped: false,
        })
    }

    /// Ask the tree to stop, kill it after `limits.termination_grace` and reap it
    /// within `limits.cleanup`. Returns the leader's status when it was observed.
    async fn terminate(&mut self, limits: Limits) -> Option<ExitStatus> {
        let end = Instant::now() + limits.cleanup;
        #[cfg(unix)]
        if self
            .child
            .signal(nix::sys::signal::Signal::SIGTERM as i32)
            .is_ok()
        {
            let _ = tokio::time::timeout(limits.termination_grace, self.child.wait()).await;
        }
        // ESRCH (an empty group) is the normal case after the leader exited.
        let _ = self.child.start_kill();
        let status = timeout_at(end, self.child.wait()).await.ok()?.ok();
        self.reaped = status.is_some();
        status
    }
}
impl Drop for Tree {
    fn drop(&mut self) {
        if !self.reaped {
            let _ = self.child.start_kill();
        }
    }
}

/// The innermost native child: waiting on it does not wait for the rest of the group.
fn leader(mut child: &mut dyn ChildWrapper) -> &mut dyn ChildWrapper {
    while std::any::Any::type_id(&*child) != std::any::TypeId::of::<tokio::process::Child>() {
        child = child.inner_mut();
    }
    child
}

struct Pipes {
    stdin: Option<(ChildStdin, Zeroizing<Vec<u8>>)>,
    stdout: Option<tokio::process::ChildStdout>,
    stderr: Option<tokio::process::ChildStderr>,
}
struct Output {
    limits: Limits,
    observed: Counts,
    transcript: Option<Transcript>,
}
impl Output {
    fn accept(&mut self, stream: Stream, bytes: &[u8]) -> Result<(), Reason> {
        let (count, cap, kept) = match stream {
            Stream::Stdout => (
                &mut self.observed.stdout,
                self.limits.stdout_bytes,
                self.transcript.as_mut().map(|t| &mut t.stdout),
            ),
            Stream::Stderr => (
                &mut self.observed.stderr,
                self.limits.stderr_bytes,
                self.transcript.as_mut().map(|t| &mut t.stderr),
            ),
        };
        *count += bytes.len() as u64;
        if *count > cap as u64 {
            return Err(Reason::OutputLimit(stream));
        }
        if let Some(kept) = kept {
            kept.try_reserve(bytes.len())
                .map_err(|_| Reason::Io(stage(stream), io::ErrorKind::OutOfMemory))?;
            kept.extend_from_slice(bytes);
        }
        Ok(())
    }
}
fn stage(stream: Stream) -> Stage {
    match stream {
        Stream::Stdout => Stage::Stdout,
        Stream::Stderr => Stage::Stderr,
    }
}

const SCRATCH: usize = 8192;

async fn read(pipe: &mut Option<impl AsyncRead + Unpin>, scratch: &mut [u8]) -> io::Result<usize> {
    match pipe {
        Some(pipe) => pipe.read(scratch).await,
        None => std::future::pending().await,
    }
}

/// Feed stdin, deliver output and wait for the leader. After the leader exits the
/// rest of the tree is terminated and remaining output is drained within `cleanup`.
async fn pump<S: IncrementalSink>(
    child: &mut Tree,
    pipes: Pipes,
    output: &mut Output,
    sink: &mut S,
    original: &SnapshotContext,
) -> Result<ExitStatus, (Reason, Option<ExitStatus>)> {
    let Pipes {
        stdin,
        mut stdout,
        mut stderr,
    } = pipes;
    let mut input = Box::pin(async move {
        let Some((mut pipe, bytes)) = stdin else {
            return Ok(());
        };
        match pipe.write_all(&bytes).await {
            Err(error) if error.kind() != io::ErrorKind::BrokenPipe => {
                Err(Reason::Io(Stage::Input, error.kind()))
            }
            _ => Ok(()),
        }
    });
    let mut input_done = false;
    let mut status = None;
    let mut drain_end = None;
    let mut out_scratch = vec![0; SCRATCH];
    let mut err_scratch = vec![0; SCRATCH];
    loop {
        if let Some(status) = status
            && stdout.is_none()
            && stderr.is_none()
        {
            return Ok(status);
        }
        let drain = async {
            match drain_end {
                Some(end) => sleep_until(end).await,
                None => std::future::pending().await,
            }
        };
        let (stream, read) = tokio::select! {
            result = &mut input, if !input_done => {
                input_done = true;
                result.map_err(|reason| (reason, status))?;
                continue;
            }
            result = leader(child.child.as_mut()).wait(), if status.is_none() => {
                let exited = result.map_err(|error| (Reason::Io(Stage::Wait, error.kind()), None))?;
                status = Some(exited);
                child.terminate(output.limits).await;
                drain_end = Some(Instant::now() + output.limits.cleanup);
                continue;
            }
            () = drain => return Err((Reason::TimedOut, status)),
            read = read(&mut stdout, &mut out_scratch) => (Stream::Stdout, read),
            read = read(&mut stderr, &mut err_scratch) => (Stream::Stderr, read),
        };
        let bytes = match read {
            Ok(0) => {
                match stream {
                    Stream::Stdout => stdout = None,
                    Stream::Stderr => stderr = None,
                }
                continue;
            }
            Ok(bytes) => bytes,
            Err(error) => return Err((Reason::Io(stage(stream), error.kind()), status)),
        };
        let bytes = match stream {
            Stream::Stdout => &out_scratch[..bytes],
            Stream::Stderr => &err_scratch[..bytes],
        };
        output
            .accept(stream, bytes)
            .map_err(|reason| (reason, status))?;
        context_reason(original).map_err(|reason| (reason, status))?;
        sink.push(Chunk { stream, bytes }, original)
            .await
            .map_err(|failure| (Reason::Sink(failure), status))?;
    }
}
