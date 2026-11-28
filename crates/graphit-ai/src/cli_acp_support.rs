//! Local privacy scope and failure plumbing shared by the ACP drivers.
use agent_client_protocol::{Agent, ConnectionTo, Error as SdkError};
use graphit_core::file_io::SnapshotContext;
use std::{
    future::Future,
    io,
    pin::Pin,
    task::{Context, Poll},
};
use tokio::sync::{Mutex, Notify};

/// A driver's state holding its first failure cause.
pub(crate) trait AcpState {
    type Cause: AcpCause;
    fn failure(&mut self) -> &mut Option<Self::Cause>;
}
/// The causes the shared wait records.
pub(crate) trait AcpCause {
    fn context(error: io::Error) -> Self;
    fn sdk(error: SdkError) -> Self;
    fn incoming_closed() -> Self;
}
pub(crate) struct Shared<S> {
    pub(crate) state: Mutex<S>,
    pub(crate) failed: Notify,
}
impl<S: AcpState> Shared<S> {
    pub(crate) fn new(state: S) -> Self {
        Self {
            state: Mutex::new(state),
            failed: Notify::new(),
        }
    }
    /// The first cause wins and wakes the pending wait.
    pub(crate) async fn fail(&self, cause: S::Cause) {
        let mut state = self.state.lock().await;
        if state.failure().is_none() {
            *state.failure() = Some(cause);
            self.failed.notify_one();
        }
    }
    pub(crate) async fn check(&self, original: &SnapshotContext) -> Result<(), SdkError> {
        if let Err(error) = original.check() {
            self.fail(S::Cause::context(error)).await;
        }
        if self.state.lock().await.failure().is_some() {
            Err(SdkError::internal_error())
        } else {
            Ok(())
        }
    }
}

/// Original context is polled inside the driver, never by abandoning connect_with.
pub(crate) async fn wait<S: AcpState, T>(
    original: &SnapshotContext,
    shared: &Shared<S>,
    connection: &ConnectionTo<Agent>,
    future: impl Future<Output = Result<T, SdkError>>,
) -> Result<T, SdkError> {
    shared.check(original).await?;
    let deadline = match original.required_deadline() {
        Ok(deadline) => deadline,
        Err(error) => {
            shared.fail(S::Cause::context(error)).await;
            return Err(SdkError::internal_error());
        }
    };
    let result = tokio::select! {
        biased;
        _ = original.cancellation().cancelled() => Err(S::Cause::context(original.check().expect_err("cancelled original"))),
        _ = tokio::time::sleep_until(deadline.into()) => Err(S::Cause::context(original.check().expect_err("expired original"))),
        _ = shared.failed.notified() => return Err(SdkError::internal_error()),
        value = future => value.map_err(S::Cause::sdk),
        _ = connection.incoming_closed() => Err(S::Cause::incoming_closed()),
    };
    match result {
        Ok(value) => Ok(value),
        Err(cause) => {
            shared.fail(cause).await;
            Err(SdkError::internal_error())
        }
    }
}

// The SDK emits raw protocol tracing before callbacks, including during drop.
// Keep this scope local to the operation; never replace the global subscriber.
pub(crate) struct QuietSdk<F> {
    future: Option<Pin<Box<F>>>,
    dispatcher: tracing::Dispatch,
}
impl<F> QuietSdk<F> {
    pub(crate) fn new(future: F) -> Self {
        Self {
            future: Some(Box::pin(future)),
            dispatcher: tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default()),
        }
    }
}
impl<F: Future> Future for QuietSdk<F> {
    type Output = F::Output;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let future = this
            .future
            .as_mut()
            .expect("SDK future retained until drop");
        tracing::dispatcher::with_default(&this.dispatcher, || future.as_mut().poll(cx))
    }
}
impl<F> Drop for QuietSdk<F> {
    fn drop(&mut self) {
        let future = self.future.take();
        tracing::dispatcher::with_default(&self.dispatcher, || drop(future));
    }
}
