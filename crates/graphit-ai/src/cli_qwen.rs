//! Qwen Code JSONL over the caller's real Process admission and Original.
use crate::cli_qwen_wire::{QwenEvent, QwenEventData, decode_qwen_frame};
use crate::cli_stream::{
    ObservedInit, Observer, StreamProtocol, StreamReason, StreamReceipt, StreamStatus,
    StreamWireLimits, init, same_session,
};
use crate::cli_stream_wire::StreamWireError;
use graphit_core::file_io::SnapshotContext;
use serde::Deserialize;

pub use crate::cli_qwen_wire::QwenUsage;
pub enum Qwen {}
#[derive(Default)]
pub struct QwenObserved {
    init: Option<ObservedInit>,
    usage: Option<QwenUsage>,
}
impl StreamReceipt<Qwen> {
    pub fn observed_init(&self) -> Option<&ObservedInit> {
        self.observed().init.as_ref()
    }
    pub fn usage(&self) -> Option<&QwenUsage> {
        self.observed().usage.as_ref()
    }
}
#[derive(Deserialize)]
struct ModelTokens {
    #[serde(rename = "inputTokens")]
    _input_tokens: u64,
    #[serde(rename = "outputTokens")]
    _output_tokens: u64,
    #[serde(rename = "cacheReadInputTokens")]
    _cache_read_input_tokens: u64,
    #[serde(rename = "cacheCreationInputTokens")]
    _cache_creation_input_tokens: u64,
    #[serde(rename = "webSearchRequests")]
    _web_search_requests: u64,
    #[serde(rename = "contextWindow")]
    _context_window: u64,
}
impl StreamProtocol for Qwen {
    const NAME: &'static str = "Qwen";
    const TERMINAL_RESULT: bool = false;
    type Data<'a> = QwenEventData<'a>;
    type Observed = QwenObserved;
    fn decode<'a>(
        frame: &'a [u8],
        limits: &StreamWireLimits,
        original: &SnapshotContext,
    ) -> Result<Option<QwenEvent<'a>>, StreamWireError> {
        decode_qwen_frame(frame, limits, original)
    }
    fn observe(run: &mut Observer<'_, Self>, event: &QwenEvent<'_>) -> Result<(), StreamReason> {
        let state = |ok: bool| if ok { Ok(()) } else { Err(StreamReason::State) };
        let session = &run.receipt.observed.init;
        match &event.data {
            QwenEventData::Init(e) => {
                let session_id = run.copy(&e.session_id)?;
                let model = run.copy(&e.model)?;
                init(&mut run.receipt.observed.init, session_id, model)?;
            }
            QwenEventData::Stream(e) => state(same_session(session, &e.session_id))?,
            QwenEventData::System(e) => {
                state(session.is_none() || same_session(session, &e.session_id))?
            }
            QwenEventData::Assistant(e) | QwenEventData::User(e) => {
                state(same_session(session, &e.session_id))?
            }
            QwenEventData::Result(e) => {
                // A later native error must invalidate an earlier success, without guessing origin.
                if run.receipt.result.is_some() && e.successful() {
                    return Err(StreamReason::State);
                }
                if e.successful() {
                    state(same_session(session, &e.session_id))?
                }
                run.receipt.result = Some(if e.successful() {
                    StreamStatus::Success
                } else {
                    StreamStatus::Error
                });
                run.receipt.native_result = Some(run.copy(event.native.get())?);
                run.receipt.candidate = None;
                if e.successful()
                    && let Some(text) = &e.result
                {
                    if text.len() > run.limits.response_bytes {
                        return Err(StreamReason::ResponseLimit);
                    }
                    run.receipt.candidate = Some(run.copy(text)?);
                }
                run.receipt.observed.usage = Some(run.json(e.usage.get())?);
                if let Some(raw) = e.model_usage {
                    run.model_usage::<ModelTokens>(raw)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn failed(_: &StreamReceipt<Self>, event: &QwenEvent<'_>) -> bool {
        // Native subagent errors have no origin marker. Fail conservatively; never infer one.
        matches!(&event.data, QwenEventData::Result(e) if !e.successful())
    }
}
