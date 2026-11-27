//! One runner for agent CLIs that print one JSON event per line (Cursor, Claude
//! Code, Qwen, Grok and Antigravity) over the caller's real Process admission.
pub use crate::cli_codex_wire::CodexWireLimits as StreamWireLimits;
use crate::cli_stream_wire::{StreamEvent, StreamWireError};
use graphit_core::file_io::SnapshotContext;
use graphit_process::{
    Chunk, Counts, Failure, IncrementalSink, OperationAdmissionFailure, Outcome, PipeEnd,
    ProcessHost, Request, Retention, SinkFailure, Stream,
};
use serde::Deserialize;
use std::{collections::TryReserveError, fmt, future::Future, io, sync::Arc};

#[derive(Clone, Copy)]
pub struct StreamLimits {
    pub wire: StreamWireLimits,
    pub stdout_bytes: usize,
    pub stderr_bytes: usize,
    pub frames: u64,
    pub response_bytes: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamClassification {
    Unknown,
    Structured,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamStatus {
    Success,
    Error,
}
#[derive(Clone, Copy, Debug)]
pub enum StreamReason {
    Policy,
    Wire,
    State,
    StdoutLimit,
    StderrLimit,
    FrameLimit,
    ResponseLimit,
    Allocation,
    Sink(SinkFailure),
    Context(io::ErrorKind),
    Admission(OperationAdmissionFailure),
    Process,
    NonzeroExit,
    UnfinishedPipe(Stream),
    MissingResult,
    Provider,
}

/// The per-CLI part of a stream run: frame decoding and receipt observation.
pub trait StreamProtocol: Sized {
    /// Provider name used in diagnostics.
    const NAME: &'static str;
    /// Cursor-style CLIs end with one terminal result: a frame after it is a
    /// state error, unreleased process custody fails the run, and a failed run
    /// drops its candidate answer.
    const TERMINAL_RESULT: bool;
    /// Typed view of a decoded frame; the sink receives it with the native object.
    type Data<'a>: Send + Sync;
    /// Provider-specific observations kept on the receipt.
    type Observed: Default + Send;
    fn decode<'a>(
        frame: &'a [u8],
        limits: &StreamWireLimits,
        original: &SnapshotContext,
    ) -> Result<Option<StreamEvent<'a, Self::Data<'a>>>, StreamWireError>;
    /// Validate `event` against the run so far and record what it reports.
    fn observe(
        run: &mut Observer<'_, Self>,
        event: &StreamEvent<'_, Self::Data<'_>>,
    ) -> Result<(), StreamReason>;
    /// Whether the delivered event reports a provider failure.
    fn failed(receipt: &StreamReceipt<Self>, event: &StreamEvent<'_, Self::Data<'_>>) -> bool;
    /// Starting candidate; text-streaming CLIs begin with an empty answer.
    fn initial_candidate() -> Option<String> {
        None
    }
}

pub trait StreamSink<P: StreamProtocol>: Send {
    /// Cooperatively poll, remain cancellation-safe and leave no detached work.
    fn push<'a, 'e>(
        &'a mut self,
        event: &'a StreamEvent<'e, P::Data<'e>>,
        original: &'a SnapshotContext,
    ) -> impl Future<Output = Result<(), SinkFailure>> + Send + 'a;
}

pub struct StreamReceipt<P: StreamProtocol> {
    process: Option<Result<Outcome, Failure>>,
    accepted: Counts,
    frames: u64,
    known_events: u64,
    classification: StreamClassification,
    pub(crate) result: Option<StreamStatus>,
    pub(crate) candidate: Option<String>,
    pub(crate) native_result: Option<String>,
    pub(crate) observed: P::Observed,
    finalized: bool,
}
impl<P: StreamProtocol> StreamReceipt<P> {
    fn empty() -> Self {
        Self {
            process: None,
            accepted: Counts::default(),
            frames: 0,
            known_events: 0,
            classification: StreamClassification::Unknown,
            result: None,
            candidate: P::initial_candidate(),
            native_result: None,
            observed: P::Observed::default(),
            finalized: false,
        }
    }
    pub fn process(&self) -> Option<&Result<Outcome, Failure>> {
        self.process.as_ref()
    }
    pub fn process_mut(&mut self) -> Option<&mut Result<Outcome, Failure>> {
        self.process.as_mut()
    }
    pub fn accepted(&self) -> Counts {
        self.accepted
    }
    pub fn frames(&self) -> u64 {
        self.frames
    }
    pub fn known_events(&self) -> u64 {
        self.known_events
    }
    pub fn classification(&self) -> StreamClassification {
        self.classification
    }
    pub fn observed(&self) -> &P::Observed {
        &self.observed
    }
    /// Byte-preserved native result; exposed only to the authorized caller.
    pub fn native_result_json(&self) -> Option<&str> {
        self.native_result.as_deref()
    }
    pub fn result(&self) -> Option<StreamStatus> {
        self.result
    }
    /// Observed candidate, including on failure; never a finalized answer.
    pub fn candidate_text(&self) -> Option<&str> {
        self.candidate.as_deref()
    }
    pub fn answer(&self) -> Option<&str> {
        if self.finalized {
            self.candidate.as_deref()
        } else {
            None
        }
    }
}
impl<P: StreamProtocol> fmt::Debug for StreamReceipt<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamReceipt")
            .field("provider", &P::NAME)
            .field("process", &self.process)
            .field("accepted", &self.accepted)
            .field("frames", &self.frames)
            .field("known_events", &self.known_events)
            .field("classification", &self.classification)
            .field("result", &self.result)
            .field("finalized", &self.finalized)
            .finish()
    }
}

enum Cause {
    Io(io::Error),
    Allocation,
    Wire(StreamWireError),
    Json(serde_json::Error),
}
impl fmt::Debug for Cause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => f.debug_tuple("Context").field(&e.kind()).finish(),
            Self::Allocation => f.write_str("Allocation"),
            Self::Wire(e) => fmt::Debug::fmt(e, f),
            Self::Json(e) => f
                .debug_struct("UsageSchema")
                .field("category", &e.classify())
                .field("line", &e.line())
                .field("column", &e.column())
                .finish(),
        }
    }
}
impl fmt::Display for Cause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}
impl std::error::Error for Cause {}

pub struct StreamFailure<P: StreamProtocol> {
    reason: StreamReason,
    receipt: StreamReceipt<P>,
    cause: Option<Cause>,
}
impl<P: StreamProtocol> StreamFailure<P> {
    pub fn reason(&self) -> StreamReason {
        self.reason
    }
    pub fn receipt(&self) -> &StreamReceipt<P> {
        &self.receipt
    }
    pub fn receipt_mut(&mut self) -> &mut StreamReceipt<P> {
        &mut self.receipt
    }
}
impl<P: StreamProtocol> fmt::Debug for StreamFailure<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamFailure")
            .field("reason", &self.reason)
            .field("receipt", &self.receipt)
            .finish()
    }
}
impl<P: StreamProtocol> fmt::Display for StreamFailure<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} subprocess {:?}", P::NAME, self.reason)
    }
}
impl<P: StreamProtocol> std::error::Error for StreamFailure<P> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        if matches!(self.reason, StreamReason::Process) {
            self.receipt
                .process
                .as_ref()
                .and_then(|r| r.as_ref().err())
                .map(|e| e as &(dyn std::error::Error + 'static))
        } else {
            self.cause
                .as_ref()
                .map(|e| e as &(dyn std::error::Error + 'static))
        }
    }
}

/// The session and model announced by a stream's init frame.
pub struct ObservedInit {
    pub session_id: String,
    pub model: String,
}
/// Record the init session once.
pub(crate) fn init(
    slot: &mut Option<ObservedInit>,
    session_id: String,
    model: String,
) -> Result<(), StreamReason> {
    if slot.is_some() {
        return Err(StreamReason::State);
    }
    *slot = Some(ObservedInit { session_id, model });
    Ok(())
}
/// Whether `id` names the announced session.
pub(crate) fn same_session(slot: &Option<ObservedInit>, id: &str) -> bool {
    slot.as_ref().is_some_and(|init| init.session_id == id)
}

/// Receipt state a protocol may read and update while observing an event.
pub struct Observer<'r, P: StreamProtocol> {
    pub(crate) receipt: &'r mut StreamReceipt<P>,
    pub(crate) limits: StreamLimits,
    pub(crate) original: &'r SnapshotContext,
    cause: &'r mut Option<Cause>,
}
impl<P: StreamProtocol> Observer<'_, P> {
    pub(crate) fn copy(&mut self, text: &str) -> Result<String, StreamReason> {
        let mut value = String::new();
        value
            .try_reserve_exact(text.len())
            .map_err(|e| self.allocation(e))?;
        value.push_str(text);
        Ok(value)
    }
    pub(crate) fn allocation(&mut self, _: TryReserveError) -> StreamReason {
        *self.cause = Some(Cause::Allocation);
        StreamReason::Allocation
    }
    pub(crate) fn json<'de, T: Deserialize<'de>>(
        &mut self,
        text: &'de str,
    ) -> Result<T, StreamReason> {
        serde_json::from_str(text).map_err(|e| self.json_error(e))
    }
    pub(crate) fn json_error(&mut self, e: serde_json::Error) -> StreamReason {
        *self.cause = Some(Cause::Json(e));
        StreamReason::Wire
    }
    /// Validate a native `modelUsage` map: bounded model ids, each with counts `T`.
    pub(crate) fn model_usage<T: for<'de> Deserialize<'de>>(
        &mut self,
        raw: &serde_json::value::RawValue,
    ) -> Result<(), StreamReason> {
        use serde::{
            Deserializer,
            de::{self, MapAccess, Visitor},
        };
        struct Models<'a, T> {
            original: &'a SnapshotContext,
            id_bytes: usize,
            reason: &'a mut Option<StreamReason>,
            counts: std::marker::PhantomData<T>,
        }
        impl<'de, T: Deserialize<'de>> Visitor<'de> for Models<'_, T> {
            type Value = ();
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("native model usage")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<(), M::Error> {
                while let Some((model, _counts)) =
                    map.next_entry::<std::borrow::Cow<'de, str>, T>()?
                {
                    let error = self
                        .original
                        .check()
                        .err()
                        .map(|e| StreamReason::Context(e.kind()))
                        .or_else(|| {
                            (model.is_empty() || model.len() > self.id_bytes)
                                .then_some(StreamReason::State)
                        });
                    if let Some(error) = error {
                        *self.reason = Some(error);
                        return Err(de::Error::custom("model usage"));
                    }
                }
                Ok(())
            }
        }
        let mut reason = None;
        let mut d = serde_json::Deserializer::from_str(raw.get());
        let parsed = d.deserialize_map(Models::<T> {
            original: self.original,
            id_bytes: self.limits.wire.id_bytes,
            reason: &mut reason,
            counts: std::marker::PhantomData,
        });
        if let Some(reason) = reason {
            return Err(reason);
        }
        parsed.map_err(|e| self.json_error(e))?;
        d.end().map_err(|e| self.json_error(e))
    }
}

struct Bridge<'s, P: StreamProtocol, S> {
    sink: &'s mut S,
    limits: StreamLimits,
    pending: Vec<u8>,
    pending_cr: bool,
    receipt: StreamReceipt<P>,
    failure: Option<StreamReason>,
    cause: Option<Cause>,
}
impl<P: StreamProtocol, S: StreamSink<P>> Bridge<'_, P, S> {
    fn check(&mut self, original: &SnapshotContext) -> Result<(), StreamReason> {
        original.check().map_err(|e| {
            let kind = e.kind();
            self.cause = Some(Cause::Io(e));
            StreamReason::Context(kind)
        })
    }
    async fn frame(&mut self, original: &SnapshotContext) -> Result<(), StreamReason> {
        self.check(original)?;
        if self.receipt.frames >= self.limits.frames {
            return Err(StreamReason::FrameLimit);
        }
        // Consume before awaiting: cancellation drops this buffer, with no EOF replay.
        let mut bytes = std::mem::take(&mut self.pending);
        self.deliver_frame(&bytes, original).await?;
        bytes.clear();
        self.pending = bytes;
        self.check(original)
    }
    /// Decode, observe and deliver one frame; the event is dropped before `bytes` is reused.
    async fn deliver_frame(
        &mut self,
        bytes: &[u8],
        original: &SnapshotContext,
    ) -> Result<(), StreamReason> {
        let event = P::decode(bytes, &self.limits.wire, original).map_err(|e| {
            self.cause = Some(Cause::Wire(e));
            StreamReason::Wire
        })?;
        self.receipt.frames += 1;
        // The documented terminal ends the stream, including unknown audited frames.
        if P::TERMINAL_RESULT && self.receipt.result.is_some() {
            return Err(StreamReason::State);
        }
        if let Some(event) = event {
            self.receipt.classification = StreamClassification::Structured;
            self.check(original)?;
            P::observe(
                &mut Observer {
                    receipt: &mut self.receipt,
                    limits: self.limits,
                    original,
                    cause: &mut self.cause,
                },
                &event,
            )?;
            self.check(original)?;
            // The final unterminated frame is delivered after Process has returned;
            // retain original cancellation/deadline while that callback is pending.
            let deadline = original.required_deadline().map_err(|error| {
                let kind = error.kind();
                if self.cause.is_none() {
                    self.cause = Some(Cause::Io(error));
                }
                StreamReason::Context(kind)
            })?;
            tokio::select! {
                biased;
                _ = original.cancellation().cancelled() => self.check(original)?,
                _ = tokio::time::sleep_until(deadline.into()) => self.check(original)?,
                result = self.sink.push(&event, original) => result.map_err(StreamReason::Sink)?,
            }
            self.receipt.known_events += 1;
            if P::failed(&self.receipt, &event) {
                return Err(StreamReason::Provider);
            }
        }
        Ok(())
    }
    fn append(&mut self, bytes: &[u8]) -> Result<(), StreamReason> {
        let next = self
            .pending
            .len()
            .checked_add(bytes.len())
            .filter(|&n| n <= self.limits.wire.frame_bytes)
            .ok_or(StreamReason::FrameLimit)?;
        self.pending
            .try_reserve_exact(next - self.pending.len())
            .map_err(|_| {
                self.cause = Some(Cause::Allocation);
                StreamReason::Allocation
            })?;
        self.pending.extend_from_slice(bytes);
        Ok(())
    }
    fn segment(&mut self, bytes: &[u8], terminated: bool) -> Result<(), StreamReason> {
        if self.pending_cr && (!bytes.is_empty() || !terminated) {
            if bytes.is_empty() {
                return Ok(());
            }
            self.append(b"\r")?;
        }
        if bytes.is_empty() && terminated {
            self.pending_cr = false;
            return Ok(());
        }
        self.pending_cr = false;
        if let Some(content) = bytes.strip_suffix(b"\r") {
            self.append(content)?;
            self.pending_cr = !terminated;
        } else {
            self.append(bytes)?;
        }
        Ok(())
    }
    async fn deliver(
        &mut self,
        chunk: Chunk<'_>,
        original: &SnapshotContext,
    ) -> Result<(), StreamReason> {
        self.check(original)?;
        let (count, cap, reason) = match chunk.stream() {
            Stream::Stdout => (
                &mut self.receipt.accepted.stdout,
                self.limits.stdout_bytes,
                StreamReason::StdoutLimit,
            ),
            Stream::Stderr => (
                &mut self.receipt.accepted.stderr,
                self.limits.stderr_bytes,
                StreamReason::StderrLimit,
            ),
        };
        *count = count
            .checked_add(chunk.bytes().len() as u64)
            .filter(|&n| n <= cap as u64)
            .ok_or(reason)?;
        if chunk.stream() == Stream::Stderr {
            return self.check(original);
        }
        let mut rest = chunk.bytes();
        while let Some(lf) = rest.iter().position(|&b| b == b'\n') {
            self.segment(&rest[..lf], true)?;
            self.frame(original).await?;
            rest = &rest[lf + 1..];
        }
        self.segment(rest, false)?;
        self.check(original)
    }
}
impl<P: StreamProtocol, S: StreamSink<P>> IncrementalSink for Bridge<'_, P, S>
where
    P::Observed: Send,
{
    async fn push<'a>(
        &'a mut self,
        chunk: Chunk<'a>,
        original: &'a SnapshotContext,
    ) -> Result<(), SinkFailure> {
        if self.failure.is_some() {
            return Err(SinkFailure::ConsumerFailed);
        }
        self.deliver(chunk, original).await.map_err(|e| {
            self.failure = Some(e);
            match e {
                StreamReason::Sink(e) => e,
                _ => SinkFailure::ConsumerFailed,
            }
        })
    }
}

/// Await actual Process cleanup; success requires a native result and true pipe EOF.
#[expect(
    clippy::result_large_err,
    reason = "Retain real terminal and remaining owner inline."
)]
pub async fn run_stream<P: StreamProtocol, S: StreamSink<P>>(
    original: &Arc<SnapshotContext>,
    host: &ProcessHost,
    request: Request,
    limits: StreamLimits,
    sink: &mut S,
) -> Result<StreamReceipt<P>, StreamFailure<P>> {
    let mut bridge = Bridge {
        sink,
        limits,
        pending: Vec::new(),
        pending_cr: false,
        receipt: StreamReceipt::empty(),
        failure: None,
        cause: None,
    };
    let preflight = bridge.check(original).and_then(|()| {
        limits.wire.validate().map_err(|e| {
            bridge.cause = Some(Cause::Wire(StreamWireError::audit(e)));
            StreamReason::Policy
        })?;
        if limits.stdout_bytes == 0
            || limits.stderr_bytes == 0
            || limits.frames == 0
            || limits.response_bytes == 0
        {
            return Err(StreamReason::Policy);
        }
        Ok(())
    });
    if let Err(reason) = preflight {
        return Err(StreamFailure {
            reason,
            receipt: bridge.receipt,
            cause: bridge.cause,
        });
    }
    let (_stop, receiver) =
        graphit_process::operation(original, host).map_err(|e| StreamFailure {
            reason: StreamReason::Admission(e),
            receipt: StreamReceipt::empty(),
            cause: None,
        })?;
    let terminal = graphit_process::run(request, Retention::None, &mut bridge, receiver).await;
    let terminal_reason = match &terminal {
        Err(_) => Some(StreamReason::Process),
        Ok(o) if !o.status.success() => Some(StreamReason::NonzeroExit),
        Ok(_) => None,
    };
    let mut reason = bridge.failure.or(terminal_reason);
    let (pipes, remaining) = match &terminal {
        Ok(o) => (o.pipes, o.remaining.is_some()),
        Err(e) => (e.pipes, e.remaining.is_some()),
    };
    if P::TERMINAL_RESULT && reason.is_none() && remaining {
        reason = Some(StreamReason::Process);
    }
    // Custody first. Never await an EOF callback while a failed terminal has Remaining.
    bridge.receipt.process = Some(terminal);
    if reason.is_none() && !remaining && pipes.stdout == PipeEnd::Eof {
        let end = if bridge.pending_cr {
            bridge.pending_cr = false;
            bridge.append(b"\r")
        } else {
            Ok(())
        };
        let end = match end {
            Ok(()) if !bridge.pending.is_empty() => bridge.frame(original).await,
            other => other,
        };
        if reason.is_none() {
            reason = end.err();
        }
    }
    if reason.is_none() {
        reason = bridge.check(original).err();
    }
    if reason.is_none() {
        for (stream, end) in [
            (Stream::Stdout, pipes.stdout),
            (Stream::Stderr, pipes.stderr),
        ] {
            if end != PipeEnd::Eof {
                reason = Some(StreamReason::UnfinishedPipe(stream));
                break;
            }
        }
    }
    if reason.is_none() {
        reason = match bridge.receipt.result {
            None => Some(StreamReason::MissingResult),
            Some(StreamStatus::Error) => Some(StreamReason::Provider),
            Some(StreamStatus::Success) => None,
        };
        if reason.is_none() {
            bridge.receipt.finalized = true;
        }
    }
    if P::TERMINAL_RESULT && reason.is_some() {
        bridge.receipt.candidate = None;
        bridge.receipt.native_result = None;
    }
    match reason {
        None => Ok(bridge.receipt),
        Some(reason) => Err(StreamFailure {
            reason,
            receipt: bridge.receipt,
            cause: bridge.cause,
        }),
    }
}
