//! Cursor print NDJSON over the caller's real Process admission and Original.
use crate::cli_cursor_wire::{CursorEvent, CursorEventData, decode_cursor_frame};
use crate::cli_stream::{
    ObservedInit, Observer, StreamProtocol, StreamReason, StreamReceipt, StreamStatus,
    StreamWireLimits, init, same_session,
};
use crate::cli_stream_wire::StreamWireError;
use graphit_core::file_io::SnapshotContext;

pub enum Cursor {}
pub struct CursorObservedResult {
    pub duration_ms: u64,
    pub duration_api_ms: u64,
    pub request_id: Option<String>,
}
#[derive(Default)]
pub struct CursorObserved {
    init: Option<ObservedInit>,
    result: Option<CursorObservedResult>,
}
impl StreamReceipt<Cursor> {
    pub fn observed_init(&self) -> Option<&ObservedInit> {
        self.observed().init.as_ref()
    }
    /// Native durations and identifier only; these values do not imply token usage.
    pub fn observed_result(&self) -> Option<&CursorObservedResult> {
        self.observed().result.as_ref()
    }
}
fn session(run: &Observer<'_, Cursor>, id: &str) -> Result<(), StreamReason> {
    if same_session(&run.receipt.observed.init, id) {
        Ok(())
    } else {
        Err(StreamReason::State)
    }
}
impl StreamProtocol for Cursor {
    const NAME: &'static str = "Cursor";
    const TERMINAL_RESULT: bool = true;
    type Data<'a> = CursorEventData<'a>;
    type Observed = CursorObserved;
    fn decode<'a>(
        frame: &'a [u8],
        limits: &StreamWireLimits,
        original: &SnapshotContext,
    ) -> Result<Option<CursorEvent<'a>>, StreamWireError> {
        decode_cursor_frame(frame, limits, original)
    }
    fn observe(run: &mut Observer<'_, Self>, event: &CursorEvent<'_>) -> Result<(), StreamReason> {
        match &event.data {
            CursorEventData::Init(e) => {
                let session_id = run.copy(&e.session_id)?;
                let model = run.copy(&e.model)?;
                init(&mut run.receipt.observed.init, session_id, model)?;
            }
            CursorEventData::User(e) | CursorEventData::Assistant(e) => {
                session(run, &e.session_id)?
            }
            CursorEventData::ToolCall(e) => session(run, &e.session_id)?,
            CursorEventData::Result(e) => {
                session(run, &e.session_id)?;
                run.receipt.result = Some(if e.successful() {
                    StreamStatus::Success
                } else {
                    StreamStatus::Error
                });
                let request_id = match &e.request_id {
                    Some(id) => Some(run.copy(id)?),
                    None => None,
                };
                run.receipt.observed.result = Some(CursorObservedResult {
                    duration_ms: e.duration_ms,
                    duration_api_ms: e.duration_api_ms,
                    request_id,
                });
                if e.successful() {
                    if e.result.len() > run.limits.response_bytes {
                        return Err(StreamReason::ResponseLimit);
                    }
                    run.receipt.candidate = Some(run.copy(&e.result)?);
                    run.receipt.native_result = Some(run.copy(event.native.get())?);
                }
            }
        }
        Ok(())
    }
    fn failed(_: &StreamReceipt<Self>, event: &CursorEvent<'_>) -> bool {
        matches!(&event.data, CursorEventData::Result(e) if !e.successful())
    }
}
