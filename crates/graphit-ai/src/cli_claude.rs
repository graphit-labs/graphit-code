//! Claude Code JSONL over the caller's real Process admission and Original.
use crate::cli_claude_wire::{ClaudeEvent, ClaudeEventData, decode_claude_frame};
use crate::cli_stream::{
    ObservedInit, Observer, StreamProtocol, StreamReason, StreamReceipt, StreamStatus,
    StreamWireLimits, init, same_session,
};
use crate::cli_stream_wire::StreamWireError;
use graphit_core::file_io::SnapshotContext;
use serde::Deserialize;

pub enum Claude {}
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct ClaudeTokenCounts {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_input_tokens: Option<u64>,
    pub cache_creation_input_tokens: Option<u64>,
}
#[derive(Default)]
pub struct ClaudeObserved {
    init: Option<ObservedInit>,
    usage: Option<ClaudeTokenCounts>,
}
impl StreamReceipt<Claude> {
    pub fn observed_init(&self) -> Option<&ObservedInit> {
        self.observed().init.as_ref()
    }
    /// Native stats only; None is unavailable. Tool calls do not count native RPCs.
    pub fn usage(&self) -> Option<&ClaudeTokenCounts> {
        self.observed().usage.as_ref()
    }
}
#[derive(Deserialize)]
struct ModelTokens {
    #[serde(rename = "inputTokens")]
    _input_tokens: Option<u64>,
    #[serde(rename = "outputTokens")]
    _output_tokens: Option<u64>,
    #[serde(rename = "cacheReadInputTokens")]
    _cache_read_input_tokens: Option<u64>,
    #[serde(rename = "cacheCreationInputTokens")]
    _cache_creation_input_tokens: Option<u64>,
}
impl StreamProtocol for Claude {
    const NAME: &'static str = "Claude";
    const TERMINAL_RESULT: bool = false;
    type Data<'a> = ClaudeEventData<'a>;
    type Observed = ClaudeObserved;
    fn decode<'a>(
        frame: &'a [u8],
        limits: &StreamWireLimits,
        original: &SnapshotContext,
    ) -> Result<Option<ClaudeEvent<'a>>, StreamWireError> {
        decode_claude_frame(frame, limits, original)
    }
    fn observe(run: &mut Observer<'_, Self>, event: &ClaudeEvent<'_>) -> Result<(), StreamReason> {
        let state = |ok: bool| if ok { Ok(()) } else { Err(StreamReason::State) };
        match &event.data {
            ClaudeEventData::Init(e) => {
                let session_id = run.copy(&e.session_id)?;
                let model = run.copy(&e.model)?;
                init(&mut run.receipt.observed.init, session_id, model)?;
            }
            ClaudeEventData::Stream(e) => {
                state(same_session(&run.receipt.observed.init, &e.session_id))?
            }
            ClaudeEventData::Assistant(e) | ClaudeEventData::User(e) => {
                if let Some(id) = &e.session_id {
                    state(same_session(&run.receipt.observed.init, id))?
                }
            }
            ClaudeEventData::Result(e) if e.primary() => {
                if run.receipt.result.is_some() {
                    return Err(StreamReason::State);
                }
                if e.successful() {
                    state(same_session(&run.receipt.observed.init, &e.session_id))?
                }
                run.receipt.result = Some(if e.successful() {
                    StreamStatus::Success
                } else {
                    StreamStatus::Error
                });
                run.receipt.native_result = Some(run.copy(event.native.get())?);
                if let Some(text) = &e.result {
                    if text.len() > run.limits.response_bytes {
                        return Err(StreamReason::ResponseLimit);
                    }
                    run.receipt.candidate = Some(run.copy(text)?);
                }
                if let Some(raw) = e.usage {
                    run.receipt.observed.usage = Some(run.json(raw.get())?);
                }
                if let Some(raw) = e.model_usage {
                    run.model_usage::<ModelTokens>(raw)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn failed(_: &StreamReceipt<Self>, event: &ClaudeEvent<'_>) -> bool {
        matches!(&event.data, ClaudeEventData::Result(e) if e.primary() && !e.successful())
            || matches!(&event.data, ClaudeEventData::Assistant(e) if e.parent_tool_use_id.is_none() && e.error.is_some())
    }
}
