//! The Kimi server child, owned by one task. No polling, discovery or detached supervisor.
use super::{KimiEndpoint, KimiReason};
use graphit_core::{file_io::SnapshotContext, file_lock::Cancellation};
use graphit_process::{
    Chunk, Failure, IncrementalSink, Outcome, Request, Retention, SinkFailure, Stream,
};
use secrecy::zeroize::{Zeroize, Zeroizing};
use std::{fmt, sync::Arc, time::Instant};
use tokio::{
    sync::{Mutex, watch},
    task::JoinHandle,
};

pub struct KimiServer {
    stop: Cancellation,
    ready: watch::Receiver<Option<Result<Arc<KimiEndpoint>, KimiReason>>>,
    state: Mutex<State>,
}
enum State {
    Running(JoinHandle<Result<Outcome, Failure>>),
    Finished(Result<Outcome, Failure>),
    JoinFailed(tokio::task::JoinError),
}
#[derive(Clone, Copy, Debug)]
pub struct KimiServerObservation {
    pub joined: bool,
    pub clean: bool,
    pub status_code: Option<i32>,
    pub driver_cancelled: Option<bool>,
    pub process_reason: Option<graphit_process::Reason>,
}
impl KimiServerObservation {
    fn pending() -> Self {
        Self {
            joined: false,
            clean: false,
            status_code: None,
            driver_cancelled: None,
            process_reason: None,
        }
    }
}

impl KimiServer {
    pub fn stop(&self) {
        self.stop.cancel();
    }
    pub async fn ready(&self, original: &SnapshotContext) -> Result<Arc<KimiEndpoint>, KimiReason> {
        let deadline = original
            .required_deadline()
            .map_err(|error| KimiReason::Context(error.kind()))?;
        let mut receiver = self.ready.clone();
        loop {
            original
                .check()
                .map_err(|error| KimiReason::Context(error.kind()))?;
            if let Some(value) = receiver.borrow_and_update().clone() {
                return value;
            }
            tokio::select! {
                biased;
                _ = original.cancellation().cancelled() => return Err(KimiReason::Context(std::io::ErrorKind::Interrupted)),
                _ = tokio::time::sleep_until(deadline.into()) => return Err(KimiReason::Context(std::io::ErrorKind::TimedOut)),
                result = receiver.changed() => if result.is_err() { return Err(KimiReason::Startup); },
            }
        }
    }
    /// Wait for the server task until `deadline`; the task stays owned here on timeout.
    pub async fn observe(&self, deadline: Instant) -> KimiServerObservation {
        let Ok(mut state) = tokio::time::timeout_at(deadline.into(), self.state.lock()).await
        else {
            return KimiServerObservation::pending();
        };
        if let State::Running(job) = &mut *state
            && let Ok(result) = tokio::time::timeout_at(deadline.into(), job).await
        {
            *state = match result {
                Ok(result) => State::Finished(result),
                Err(error) => State::JoinFailed(error),
            };
        }
        observation(&state)
    }
}
impl Drop for KimiServer {
    fn drop(&mut self) {
        self.stop.cancel();
        if let State::Running(job) = self.state.get_mut() {
            job.abort();
        }
    }
}
impl fmt::Debug for KimiServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("KimiServer")
    }
}
fn observation(state: &State) -> KimiServerObservation {
    let result = match state {
        State::Running(_) => {
            return KimiServerObservation::pending();
        }
        State::JoinFailed(error) => {
            return KimiServerObservation {
                joined: false,
                clean: false,
                status_code: None,
                driver_cancelled: Some(error.is_cancelled()),
                process_reason: None,
            };
        }
        State::Finished(result) => result,
    };
    let status = match result {
        Ok(outcome) => Some(outcome.status),
        Err(failure) => failure.status,
    };
    KimiServerObservation {
        // The runner reaps the tree before it returns.
        joined: true,
        clean: result.is_ok() && status.is_some_and(|status| status.success()),
        status_code: status.and_then(|status| status.code()),
        process_reason: result.as_ref().err().map(|failure| failure.reason),
        driver_cancelled: None,
    }
}
struct Startup {
    buffer: Zeroizing<Vec<u8>>,
    maximum: usize,
    published: bool,
    ready: watch::Sender<Option<Result<Arc<KimiEndpoint>, KimiReason>>>,
}
impl IncrementalSink for Startup {
    async fn push<'a>(
        &'a mut self,
        chunk: Chunk<'a>,
        _: &'a SnapshotContext,
    ) -> Result<(), SinkFailure> {
        if chunk.stream() != Stream::Stdout || self.published {
            return Ok(());
        }
        for byte in chunk.bytes() {
            if self.buffer.len() >= self.maximum {
                self.ready.send_replace(Some(Err(KimiReason::Limit)));
                return Err(SinkFailure::ConsumerFailed);
            }
            if self.buffer.try_reserve(1).is_err() {
                self.ready.send_replace(Some(Err(KimiReason::Allocation)));
                return Err(SinkFailure::ConsumerFailed);
            }
            self.buffer.push(*byte);
            if *byte == b'\n' {
                if self.buffer.starts_with(b"Kimi server: ") {
                    let endpoint =
                        KimiEndpoint::from_ready_line(&self.buffer, self.maximum).map(Arc::new);
                    let valid = endpoint.is_ok();
                    self.ready.send_replace(Some(endpoint));
                    self.buffer.zeroize();
                    self.published = true;
                    return if valid {
                        Ok(())
                    } else {
                        Err(SinkFailure::ConsumerFailed)
                    };
                }
                self.buffer.zeroize();
            }
        }
        Ok(())
    }
}
/// The caller registers this owner before awaiting readiness or any network effect.
/// The server runs until [`KimiServer::stop`], drop, or the original's cancellation or deadline.
pub fn spawn_kimi_server(
    original: &Arc<SnapshotContext>,
    request: Request,
    startup_line_bytes: usize,
) -> Arc<KimiServer> {
    let stop = Cancellation::default();
    let context = match original.deadline() {
        Some(deadline) => SnapshotContext::new(deadline, stop.clone()),
        None => SnapshotContext::service(stop.clone()),
    };
    let original = Arc::clone(original);
    let task_stop = stop.clone();
    let (ready, receiver) = watch::channel(None);
    let job = tokio::spawn(async move {
        let mut sink = Startup {
            buffer: Zeroizing::new(Vec::new()),
            maximum: startup_line_bytes,
            published: false,
            ready,
        };
        let result = {
            let execution = graphit_process::run(request, Retention::None, &mut sink, &context);
            tokio::pin!(execution);
            tokio::select! {
                result = &mut execution => result,
                () = original.cancellation().cancelled() => { task_stop.cancel(); execution.await },
            }
        };
        if sink.ready.borrow().is_none() {
            sink.ready.send_replace(Some(Err(KimiReason::Startup)));
        }
        result
    });
    Arc::new(KimiServer {
        stop,
        ready: receiver,
        state: Mutex::new(State::Running(job)),
    })
}
