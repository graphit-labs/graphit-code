//! One-shot native Antigravity stdin/NDJSON over the caller-owned Process supervisor.
use crate::cli_antigravity_wire::{
    AntigravityEvent, AntigravityEventData, decode_antigravity_frame,
};
use crate::cli_stream::{
    Observer, StreamProtocol, StreamReason, StreamReceipt, StreamStatus, StreamWireLimits,
};
use crate::cli_stream_wire::StreamWireError;
use graphit_core::file_io::SnapshotContext;

pub enum Antigravity {}
pub struct AntigravityObservedInit {
    pub session_id: String,
    pub model: Option<String>,
}
impl StreamReceipt<Antigravity> {
    pub fn observed_init(&self) -> Option<&AntigravityObservedInit> {
        self.observed().as_ref()
    }
}
fn session(run: &Observer<'_, Antigravity>, id: &str) -> Result<(), StreamReason> {
    if run
        .receipt
        .observed
        .as_ref()
        .is_none_or(|init| init.session_id != id)
    {
        Err(StreamReason::State)
    } else {
        Ok(())
    }
}
impl StreamProtocol for Antigravity {
    const NAME: &'static str = "Antigravity";
    const TERMINAL_RESULT: bool = true;
    type Data<'a> = AntigravityEventData<'a>;
    type Observed = Option<AntigravityObservedInit>;
    fn decode<'a>(
        frame: &'a [u8],
        limits: &StreamWireLimits,
        original: &SnapshotContext,
    ) -> Result<Option<AntigravityEvent<'a>>, StreamWireError> {
        decode_antigravity_frame(frame, limits, original)
    }
    fn observe(
        run: &mut Observer<'_, Self>,
        event: &AntigravityEvent<'_>,
    ) -> Result<(), StreamReason> {
        match &event.data {
            AntigravityEventData::Init(init) => {
                if run.receipt.observed.is_some() {
                    return Err(StreamReason::State);
                }
                let session_id = run.copy(&init.conversation_id)?;
                let model = match &init.init.model {
                    Some(model) => Some(run.copy(model)?),
                    None => None,
                };
                run.receipt.observed = Some(AntigravityObservedInit { session_id, model });
            }
            AntigravityEventData::Step(step) => session(run, &step.conversation_id)?,
            AntigravityEventData::Result(result) => {
                if result.successful() || run.receipt.observed.is_some() {
                    session(run, &result.conversation_id)?;
                }
                run.receipt.result = Some(if result.successful() {
                    StreamStatus::Success
                } else {
                    StreamStatus::Error
                });
                if result.successful() {
                    let response = result
                        .response
                        .as_deref()
                        .expect("validated native success");
                    if response.len() > run.limits.response_bytes {
                        return Err(StreamReason::ResponseLimit);
                    }
                    run.receipt.candidate = Some(run.copy(response)?);
                    run.receipt.native_result = Some(run.copy(event.native.get())?);
                }
            }
        }
        Ok(())
    }
    fn failed(_: &StreamReceipt<Self>, event: &AntigravityEvent<'_>) -> bool {
        matches!(&event.data, AntigravityEventData::Result(e) if !e.successful())
    }
}
