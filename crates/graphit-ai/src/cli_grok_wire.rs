//! Grok's native streaming-json frames; opaque payloads remain borrowed.
use crate::cli_stream::StreamWireLimits;
use crate::cli_stream_wire::{
    Discriminator, StreamEvent, StreamWireError, check, identifier, native_frame, parse, shape,
};
use graphit_core::file_io::SnapshotContext;
use serde::Deserialize;
use serde_json::value::RawValue;
use std::borrow::Cow;

#[derive(Deserialize)]
pub struct GrokText<'a> {
    #[serde(borrow)]
    pub data: Cow<'a, str>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrokEnd<'a> {
    #[serde(borrow)]
    pub stop_reason: Cow<'a, str>,
    #[serde(borrow)]
    pub session_id: Cow<'a, str>,
    #[serde(borrow)]
    pub request_id: Cow<'a, str>,
    #[serde(borrow, default)]
    pub usage: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub model_usage: Option<&'a RawValue>,
}
#[derive(Deserialize)]
pub struct GrokError<'a> {
    #[serde(borrow)]
    pub message: Cow<'a, str>,
}
pub enum GrokEventData<'a> {
    Text(GrokText<'a>),
    End(GrokEnd<'a>),
    Error(GrokError<'a>),
    MaxTurnsReached,
    Progress,
}
pub type GrokEvent<'a> = StreamEvent<'a, GrokEventData<'a>>;
pub fn decode_grok_frame<'a>(
    frame: &'a [u8],
    limits: &StreamWireLimits,
    original: &SnapshotContext,
) -> Result<Option<GrokEvent<'a>>, StreamWireError> {
    let native = native_frame(frame, limits, original)?;
    let discriminator: Discriminator<'_> = parse(native.get())?;
    let data = match discriminator.kind.as_ref() {
        "text" => GrokEventData::Text(parse(native.get())?),
        "thought" => {
            let _: GrokText<'_> = parse(native.get())?;
            GrokEventData::Progress
        }
        "end" => {
            let end: GrokEnd<'_> = parse(native.get())?;
            identifier(&end.stop_reason, limits)?;
            identifier(&end.session_id, limits)?;
            // Upstream emits an empty requestId when its prompt response lacks one.
            if end.request_id.len() > limits.id_bytes {
                return Err(StreamWireError::schema());
            }
            for value in [end.usage, end.model_usage].into_iter().flatten() {
                shape(value, '{')?;
            }
            GrokEventData::End(end)
        }
        "error" => GrokEventData::Error(parse(native.get())?),
        "max_turns_reached" => GrokEventData::MaxTurnsReached,
        "tool_call" | "tool_call_update" => {
            #[derive(Deserialize)]
            struct Tool<'a> {
                #[serde(borrow, rename = "toolCallId")]
                id: Cow<'a, str>,
                #[serde(borrow)]
                content: &'a RawValue,
                #[serde(borrow)]
                locations: &'a RawValue,
            }
            let tool: Tool<'_> = parse(native.get())?;
            identifier(&tool.id, limits)?;
            shape(tool.content, '[')?;
            shape(tool.locations, '[')?;
            GrokEventData::Progress
        }
        "usage" => {
            #[derive(Deserialize)]
            struct Usage<'a> {
                #[serde(borrow, default)]
                usage: Option<&'a RawValue>,
            }
            if let Some(usage) = parse::<Usage<'_>>(native.get())?.usage {
                shape(usage, '{')?;
            }
            GrokEventData::Progress
        }
        "plan"
        | "available_commands"
        | "auto_compact_started"
        | "auto_compact_completed"
        | "auto_compact_failed"
        | "auto_compact_cancelled"
        | "auto_continue_completed"
        | "image_compressed"
        | "memory_flush_started"
        | "memory_flush_completed"
        | "memory_capture_activity" => GrokEventData::Progress,
        _ => return Ok(None),
    };
    check(original)?;
    Ok(Some(StreamEvent { native, data }))
}
