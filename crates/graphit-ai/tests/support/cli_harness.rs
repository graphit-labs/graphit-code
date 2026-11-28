//! Native process harness shared by the stream-JSON CLI contract tests.
use crate::cli_control as control;
use graphit_ai::{
    cli_codex::{CodexFailure, CodexReceipt},
    cli_stream::{StreamFailure, StreamProtocol, StreamReceipt},
};
use graphit_core::{file_io::SnapshotContext, file_lock::Cancellation};
use graphit_process::{
    Cleanup, Failure, HostLimits, HostReadiness, HostShutdown, HostShutdownObservation, Limits,
    Outcome, ProcessHost, RepairObservation, Request,
};
use std::{
    ffi::OsString,
    io,
    net::TcpListener,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::net::TcpStream;

/// A run result whose native process the harness repairs before host shutdown.
pub(crate) trait ProcessReceipt {
    fn process(&mut self) -> Option<&mut Result<Outcome, Failure>>;
}
impl<P: StreamProtocol> ProcessReceipt for Result<StreamReceipt<P>, StreamFailure<P>> {
    fn process(&mut self) -> Option<&mut Result<Outcome, Failure>> {
        match self {
            Ok(receipt) => receipt.process_mut(),
            Err(failure) => failure.receipt_mut().process_mut(),
        }
    }
}
impl ProcessReceipt for Result<CodexReceipt<'_>, CodexFailure<'_>> {
    fn process(&mut self) -> Option<&mut Result<Outcome, Failure>> {
        match self {
            Ok(receipt) => receipt.process_mut(),
            Err(failure) => failure.receipt_mut().process_mut(),
        }
    }
}

pub(crate) fn original() -> Arc<SnapshotContext> {
    Arc::new(SnapshotContext::new(
        Instant::now() + Duration::from_secs(10),
        Cancellation::default(),
    ))
}

pub(crate) struct Host {
    pub(crate) host: ProcessHost,
    pub(crate) _service: Cancellation,
}

impl Host {
    pub(crate) async fn new() -> Self {
        let service = Cancellation::default();
        let host = ProcessHost::install(&service, HostLimits::new(1, 1).unwrap()).unwrap();
        assert!(matches!(
            host.ready(Instant::now() + Duration::from_secs(5)).await,
            HostReadiness::Ready
        ));
        Self {
            host,
            _service: service,
        }
    }
    /// Repair the run's remaining native process, then join the host cleanly.
    pub(crate) async fn finish(self, result: &mut impl ProcessReceipt) {
        self.finish_process(result.process()).await;
    }
    pub(crate) async fn finish_process(self, process: Option<&mut Result<Outcome, Failure>>) {
        let remaining = match process {
            Some(Ok(o)) => o.remaining.as_mut(),
            Some(Err(e)) => e.remaining.as_mut(),
            None => None,
        };
        if let Some(r) = remaining {
            assert!(matches!(
                r.repair(Instant::now() + Duration::from_secs(5)).await,
                RepairObservation::Observed {
                    cleanup: Cleanup::Complete,
                    ..
                }
            ));
        }
        let report = match self
            .host
            .shutdown(Instant::now() + Duration::from_secs(5))
            .await
        {
            HostShutdown::Joined(r) => r,
            HostShutdown::Pending(mut r) => {
                match r.repair(Instant::now() + Duration::from_secs(5)).await {
                    HostShutdownObservation::Joined(r) => r,
                    _ => panic!("host still pending"),
                }
            }
        };
        assert!(report.failure().is_none());
    }
}

pub(crate) fn socket() -> TcpListener {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    l
}

pub(crate) fn native(dir: &Path, args: Vec<OsString>) -> Request {
    Request {
        program: PathBuf::from(env!("CARGO_BIN_EXE_ai-cli-plain-fixture")),
        args,
        cwd: dir.to_path_buf(),
        environment: std::env::vars_os()
            .filter(|(key, _)| key.as_encoded_bytes().eq_ignore_ascii_case(b"SYSTEMROOT"))
            .collect(),
        stdin: None,
        limits: Limits {
            stdin_bytes: 1024,
            stdout_bytes: 32768,
            stderr_bytes: 32768,
            termination_grace: Duration::from_millis(15),
            cleanup: Duration::from_secs(1),
        },
    }
}

pub(crate) fn raw(dir: &Path, l: &TcpListener, out: bool, b: &[u8]) -> Request {
    native(
        dir,
        vec![
            "raw".into(),
            l.local_addr().unwrap().to_string().into(),
            if out { "out".into() } else { "err".into() },
            hex::encode(b).into(),
        ],
    )
}

pub(crate) fn sequence(
    dir: &Path,
    l: &TcpListener,
    exit: i32,
    writes: &[(bool, &[u8])],
) -> Request {
    let mut a = vec![
        "sequence".into(),
        l.local_addr().unwrap().to_string().into(),
        exit.to_string().into(),
    ];
    for (out, b) in writes {
        a.push(if *out { "out".into() } else { "err".into() });
        a.push(hex::encode(b).into());
    }
    native(dir, a)
}

pub(crate) async fn peer(l: &TcpListener, c: &SnapshotContext) -> TcpStream {
    control::peer(l, c).await.unwrap()
}

pub(crate) async fn read_byte(p: &mut TcpStream, c: &SnapshotContext) -> Option<u8> {
    control::byte(p, c).await.unwrap()
}

pub(crate) async fn ack(p: &mut TcpStream, c: &SnapshotContext) {
    control::acknowledge(p, c).await.unwrap();
}

pub(crate) async fn drive(l: &TcpListener, c: &SnapshotContext, n: usize) {
    let mut p = peer(l, c).await;
    for _ in 0..n {
        assert_eq!(read_byte(&mut p, c).await, Some(b'L'));
        // The child completes this pipe write before consuming the ACK.
        ack(&mut p, c).await;
    }
}

pub(crate) fn line(bytes: &[u8]) -> Vec<u8> {
    let mut b = bytes.to_vec();
    b.push(b'\n');
    b
}

pub(crate) fn transcript(parts: &[&[u8]]) -> Vec<u8> {
    parts.iter().flat_map(|b| line(b)).collect()
}

pub(crate) async fn release(l: &TcpListener, writes: usize) {
    let original = SnapshotContext::new(
        Instant::now() + Duration::from_secs(3),
        Cancellation::default(),
    );
    let mut p = control::peer(l, &original).await.unwrap();
    for _ in 0..writes {
        match control::byte(&mut p, &original).await {
            Ok(None) => return,
            Ok(Some(byte)) => {
                assert_eq!(byte, b'L');
                if let Err(error) = control::acknowledge(&mut p, &original).await {
                    assert!(matches!(
                        error.kind(),
                        io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe
                    ));
                    return;
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe
                ) =>
            {
                return;
            }
            Err(error) => panic!("test control {:?}", error.kind()),
        }
    }
}
