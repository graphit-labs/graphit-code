//! Finite CLI captures through graphit-process, for explicitly cleared environments.
use graphit_core::{file_io::SnapshotContext, file_lock::Cancellation};
use graphit_process::{IgnoreChunks, Limits, Request, Retention, run};
use std::{
    io,
    process::Command,
    process::Output,
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(8);

pub(super) fn request(command: &Command) -> io::Result<Request> {
    Ok(Request {
        program: command.get_program().into(),
        args: command.get_args().map(Into::into).collect(),
        cwd: command
            .get_current_dir()
            .ok_or(io::ErrorKind::InvalidInput)?
            .into(),
        environment: command
            .get_envs()
            .filter_map(|(key, value)| value.map(|value| (key.into(), value.into())))
            .collect(),
        stdin: None,
        limits: Limits {
            stdin_bytes: 0,
            stdout_bytes: 1024 * 1024,
            stderr_bytes: 1024 * 1024,
            termination_grace: Duration::from_millis(20),
            cleanup: Duration::from_secs(2),
        },
    })
}

pub(super) fn runtime() -> io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}

pub(super) async fn capture(request: Request) -> io::Result<Output> {
    let original = SnapshotContext::new(Instant::now() + WAIT, Cancellation::default());
    let result = run(request, Retention::Full, &mut IgnoreChunks, &original).await;
    let result = result.map_err(|error| io::Error::other(format!("CLI supervision {error:?}")))?;
    let transcript = result.transcript.expect("full CLI capture");
    Ok(Output {
        status: result.status,
        stdout: transcript.stdout().to_vec(),
        stderr: transcript.stderr().to_vec(),
    })
}

pub trait FiniteOutput {
    /// The command factory must clear its environment and use finite, null stdin.
    fn finite_output(&self) -> io::Result<Output>;
}

impl FiniteOutput for Command {
    fn finite_output(&self) -> io::Result<Output> {
        let request = request(self)?;
        runtime()?.block_on(capture(request))
    }
}
