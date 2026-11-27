//! Grok native streaming-json over the caller-owned Process supervisor.
use crate::cli_grok_wire::{GrokEvent, GrokEventData, decode_grok_frame};
use crate::cli_stream::{
    Observer, StreamProtocol, StreamReason, StreamReceipt, StreamStatus, StreamWireLimits,
};
use crate::cli_stream_wire::StreamWireError;
use graphit_core::file_io::SnapshotContext;

pub enum Grok {}
impl StreamProtocol for Grok {
    const NAME: &'static str = "Grok";
    const TERMINAL_RESULT: bool = true;
    type Data<'a> = GrokEventData<'a>;
    type Observed = ();
    fn decode<'a>(
        frame: &'a [u8],
        limits: &StreamWireLimits,
        original: &SnapshotContext,
    ) -> Result<Option<GrokEvent<'a>>, StreamWireError> {
        decode_grok_frame(frame, limits, original)
    }
    /// Text arrives as deltas appended to one answer.
    fn initial_candidate() -> Option<String> {
        Some(String::new())
    }
    fn observe(run: &mut Observer<'_, Self>, event: &GrokEvent<'_>) -> Result<(), StreamReason> {
        match &event.data {
            GrokEventData::Text(text) => {
                let limit = run.limits.response_bytes;
                let candidate = run.receipt.candidate.as_mut().expect("active candidate");
                candidate
                    .len()
                    .checked_add(text.data.len())
                    .filter(|&length| length <= limit)
                    .ok_or(StreamReason::ResponseLimit)?;
                if let Err(error) = candidate.try_reserve(text.data.len()) {
                    return Err(run.allocation(error));
                }
                run.receipt
                    .candidate
                    .as_mut()
                    .expect("active candidate")
                    .push_str(&text.data);
            }
            GrokEventData::End(end) => {
                let success = end.stop_reason == "end_turn";
                run.receipt.result = Some(if success {
                    StreamStatus::Success
                } else {
                    StreamStatus::Error
                });
                if success {
                    run.receipt.native_result = Some(run.copy(event.native.get())?);
                }
            }
            GrokEventData::Error(_) | GrokEventData::MaxTurnsReached => {
                run.receipt.result = Some(StreamStatus::Error);
            }
            GrokEventData::Progress => {}
        }
        Ok(())
    }
    fn failed(receipt: &StreamReceipt<Self>, _: &GrokEvent<'_>) -> bool {
        receipt.result() == Some(StreamStatus::Error)
    }
}
