//! Claude Code print-mode JSONL. Native payloads are borrowed and never diagnostics.
use crate::cli_stream::StreamWireLimits;
use crate::cli_stream_wire::{
    Discriminator, StreamEvent, StreamWireError, check, identifier, native_frame, object, parse,
};
use graphit_core::file_io::SnapshotContext;
use serde::{
    Deserialize, Deserializer,
    de::{self, SeqAccess, Visitor},
};
use serde_json::value::RawValue;
use std::{borrow::Cow, fmt};

#[derive(Deserialize)]
pub struct ClaudeInit<'a> {
    #[serde(borrow)]
    pub session_id: Cow<'a, str>,
    #[serde(borrow)]
    pub model: Cow<'a, str>,
}
#[derive(Deserialize)]
pub struct ClaudeMessage<'a> {
    #[serde(borrow)]
    pub message: &'a RawValue,
    #[serde(borrow, default)]
    pub parent_tool_use_id: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    pub session_id: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    pub error: Option<Cow<'a, str>>,
}
#[derive(Deserialize)]
pub struct ClaudeStream<'a> {
    #[serde(borrow)]
    pub uuid: Cow<'a, str>,
    #[serde(borrow)]
    pub session_id: Cow<'a, str>,
    #[serde(borrow)]
    pub event: &'a RawValue,
    #[serde(borrow, default)]
    pub parent_tool_use_id: Option<Cow<'a, str>>,
}
#[derive(Deserialize)]
pub struct ClaudeOrigin<'a> {
    #[serde(borrow)]
    pub kind: Cow<'a, str>,
}
#[derive(Deserialize)]
pub struct ClaudeResult<'a> {
    #[serde(borrow)]
    pub subtype: Cow<'a, str>,
    pub duration_ms: u64,
    pub duration_api_ms: u64,
    pub is_error: bool,
    pub num_turns: u64,
    #[serde(borrow)]
    pub session_id: Cow<'a, str>,
    #[serde(borrow, default)]
    pub result: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    pub usage: Option<&'a RawValue>,
    #[serde(borrow, rename = "modelUsage", default)]
    pub model_usage: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub total_cost_usd: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub terminal_reason: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    pub origin: Option<ClaudeOrigin<'a>>,
    #[serde(borrow, default)]
    pub deferred_tool_use: Option<&'a RawValue>,
}
impl ClaudeResult<'_> {
    pub fn primary(&self) -> bool {
        self.origin
            .as_ref()
            .is_none_or(|origin| origin.kind == "human")
    }
    pub fn successful(&self) -> bool {
        !self.is_error
            && self.subtype == "success"
            && self.deferred_tool_use.is_none()
            && !matches!(
                self.terminal_reason.as_deref(),
                Some("aborted_streaming" | "aborted_tools")
            )
    }
}
pub enum ClaudeEventData<'a> {
    Init(ClaudeInit<'a>),
    System,
    Assistant(ClaudeMessage<'a>),
    User(ClaudeMessage<'a>),
    Stream(ClaudeStream<'a>),
    Result(ClaudeResult<'a>),
    RateLimit,
}
pub type ClaudeEvent<'a> = StreamEvent<'a, ClaudeEventData<'a>>;
#[expect(
    clippy::large_enum_variant,
    reason = "Keep the audited native frame borrowed inline without allocating each event."
)]
#[derive(Deserialize)]
struct Content<'a> {
    #[serde(borrow)]
    content: &'a RawValue,
    #[serde(borrow, default)]
    model: Option<Cow<'a, str>>,
}
#[derive(Deserialize)]
struct Block<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    #[serde(borrow, default)]
    text: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    thinking: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    signature: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    id: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    name: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    input: Option<&'a RawValue>,
    #[serde(borrow, default)]
    tool_use_id: Option<Cow<'a, str>>,
}
struct Blocks<'a> {
    original: &'a SnapshotContext,
    limits: &'a StreamWireLimits,
    cause: &'a mut Option<StreamWireError>,
}
impl<'de> Visitor<'de> for Blocks<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("native content blocks")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while let Some(raw) = seq.next_element::<&RawValue>()? {
            let result = (|| {
                check(self.original)?;
                let block: Block<'_> = parse(raw.get())?;
                match block.kind.as_ref() {
                    "text" if block.text.is_none() => return Err(StreamWireError::schema()),
                    "thinking" if block.thinking.is_none() || block.signature.is_none() => {
                        return Err(StreamWireError::schema());
                    }
                    "tool_use" | "server_tool_use" => {
                        identifier(
                            block.id.as_deref().ok_or_else(StreamWireError::schema)?,
                            self.limits,
                        )?;
                        identifier(
                            block.name.as_deref().ok_or_else(StreamWireError::schema)?,
                            self.limits,
                        )?;
                        object(block.input.ok_or_else(StreamWireError::schema)?)?;
                    }
                    "tool_result" | "advisor_tool_result" => identifier(
                        block
                            .tool_use_id
                            .as_deref()
                            .ok_or_else(StreamWireError::schema)?,
                        self.limits,
                    )?,
                    _ => {}
                }
                Ok(())
            })();
            if let Err(error) = result {
                *self.cause = Some(error);
                return Err(de::Error::custom("native block"));
            }
        }
        Ok(())
    }
}
fn message(
    e: &ClaudeMessage<'_>,
    assistant: bool,
    limits: &StreamWireLimits,
    original: &SnapshotContext,
) -> Result<(), StreamWireError> {
    if let Some(id) = &e.parent_tool_use_id {
        identifier(id, limits)?;
    }
    if let Some(id) = &e.session_id {
        identifier(id, limits)?;
    }
    let content: Content<'_> = parse(e.message.get())?;
    if assistant {
        identifier(
            content
                .model
                .as_deref()
                .ok_or_else(StreamWireError::schema)?,
            limits,
        )?;
    }
    if !assistant && content.content.get().starts_with('"') {
        let _: Cow<'_, str> = parse(content.content.get())?;
        return Ok(());
    }
    let mut cause = None;
    let mut d = serde_json::Deserializer::from_str(content.content.get());
    let result = d.deserialize_seq(Blocks {
        original,
        limits,
        cause: &mut cause,
    });
    if let Some(error) = cause {
        return Err(error);
    }
    result.map_err(StreamWireError::json)?;
    d.end().map_err(StreamWireError::json)
}
#[derive(Deserialize)]
struct Partial<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    #[serde(borrow, default)]
    delta: Option<&'a RawValue>,
    #[serde(borrow, default)]
    content_block: Option<&'a RawValue>,
    #[serde(borrow, default)]
    message: Option<&'a RawValue>,
}
#[derive(Deserialize)]
struct Delta<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    #[serde(borrow, default)]
    text: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    thinking: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    partial_json: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    signature: Option<Cow<'a, str>>,
}
pub fn decode_claude_frame<'a>(
    frame: &'a [u8],
    limits: &StreamWireLimits,
    original: &SnapshotContext,
) -> Result<Option<ClaudeEvent<'a>>, StreamWireError> {
    let native = native_frame(frame, limits, original)?;
    let d: Discriminator<'_> = parse(native.get())?;
    let data = match d.kind.as_ref() {
        "system" => {
            #[derive(Deserialize)]
            struct System<'a> {
                #[serde(borrow)]
                subtype: Cow<'a, str>,
            }
            let system: System<'_> = parse(native.get())?;
            if system.subtype == "init" {
                let e: ClaudeInit<'_> = parse(native.get())?;
                identifier(&e.session_id, limits)?;
                identifier(&e.model, limits)?;
                ClaudeEventData::Init(e)
            } else {
                ClaudeEventData::System
            }
        }
        "assistant" | "user" => {
            let e: ClaudeMessage<'_> = parse(native.get())?;
            message(&e, d.kind == "assistant", limits, original)?;
            if d.kind == "assistant" {
                ClaudeEventData::Assistant(e)
            } else {
                ClaudeEventData::User(e)
            }
        }
        "stream_event" => {
            let e: ClaudeStream<'_> = parse(native.get())?;
            identifier(&e.uuid, limits)?;
            identifier(&e.session_id, limits)?;
            if let Some(id) = &e.parent_tool_use_id {
                identifier(id, limits)?;
            }
            let partial: Partial<'_> = parse(e.event.get())?;
            match partial.kind.as_ref() {
                "message_start" => object(partial.message.ok_or_else(StreamWireError::schema)?)?,
                "content_block_start" => {
                    object(partial.content_block.ok_or_else(StreamWireError::schema)?)?
                }
                "content_block_delta" => {
                    let delta: Delta<'_> =
                        parse(partial.delta.ok_or_else(StreamWireError::schema)?.get())?;
                    let missing = match delta.kind.as_ref() {
                        "text_delta" => delta.text.is_none(),
                        "thinking_delta" => delta.thinking.is_none(),
                        "input_json_delta" => delta.partial_json.is_none(),
                        "signature_delta" => delta.signature.is_none(),
                        _ => false,
                    };
                    if missing {
                        return Err(StreamWireError::schema());
                    }
                }
                _ => {}
            }
            ClaudeEventData::Stream(e)
        }
        "result" => {
            let e: ClaudeResult<'_> = parse(native.get())?;
            identifier(&e.session_id, limits)?;
            if let Some(usage) = e.usage {
                object(usage)?;
            }
            if let Some(usage) = e.model_usage {
                object(usage)?;
            }
            if let Some(cost) = e.total_cost_usd {
                let cost: f64 = parse(cost.get())?;
                if !cost.is_finite() || cost < 0.0 {
                    return Err(StreamWireError::schema());
                }
            }
            ClaudeEventData::Result(e)
        }
        "rate_limit_event" => {
            #[derive(Deserialize)]
            struct Rate<'a> {
                #[serde(borrow)]
                rate_limit_info: &'a RawValue,
            }
            let rate: Rate<'_> = parse(native.get())?;
            object(rate.rate_limit_info)?;
            ClaudeEventData::RateLimit
        }
        _ => {
            check(original)?;
            return Ok(None);
        }
    };
    check(original)?;
    Ok(Some(StreamEvent { native, data }))
}
