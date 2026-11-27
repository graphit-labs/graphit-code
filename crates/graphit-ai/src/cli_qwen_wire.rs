//! Qwen Code headless text-input JSONL. Native payloads are borrowed and never diagnostics.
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
pub struct QwenInit<'a> {
    #[serde(borrow)]
    pub uuid: Cow<'a, str>,
    #[serde(borrow)]
    pub session_id: Cow<'a, str>,
    #[serde(borrow)]
    pub model: Cow<'a, str>,
}
#[derive(Deserialize)]
pub struct QwenSystem<'a> {
    #[serde(borrow)]
    pub subtype: Cow<'a, str>,
    #[serde(borrow)]
    pub uuid: Cow<'a, str>,
    #[serde(borrow)]
    pub session_id: Cow<'a, str>,
}
#[derive(Deserialize)]
pub struct QwenMessage<'a> {
    #[serde(borrow, default)]
    pub uuid: Option<Cow<'a, str>>,
    #[serde(borrow)]
    pub session_id: Cow<'a, str>,
    #[serde(borrow)]
    pub message: &'a RawValue,
    #[serde(borrow)]
    pub parent_tool_use_id: &'a RawValue,
}
#[derive(Deserialize)]
pub struct QwenStream<'a> {
    #[serde(borrow)]
    pub uuid: Cow<'a, str>,
    #[serde(borrow)]
    pub session_id: Cow<'a, str>,
    #[serde(borrow)]
    pub event: &'a RawValue,
    #[serde(borrow)]
    pub parent_tool_use_id: &'a RawValue,
}
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct QwenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_input_tokens: Option<u64>,
    pub cache_creation_input_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub server_tool_use: Option<QwenServerToolUse>,
    pub cache_creation: Option<QwenCacheCreation>,
}
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct QwenServerToolUse {
    pub web_search_requests: u64,
}
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct QwenCacheCreation {
    pub ephemeral_1h_input_tokens: u64,
    pub ephemeral_5m_input_tokens: u64,
}
#[derive(Deserialize)]
pub struct QwenResult<'a> {
    #[serde(borrow)]
    pub subtype: Cow<'a, str>,
    #[serde(borrow)]
    pub uuid: Cow<'a, str>,
    pub duration_ms: u64,
    pub duration_api_ms: u64,
    pub is_error: bool,
    pub num_turns: u64,
    #[serde(borrow)]
    pub session_id: Cow<'a, str>,
    #[serde(borrow, default)]
    pub result: Option<Cow<'a, str>>,
    #[serde(borrow)]
    pub usage: &'a RawValue,
    #[serde(borrow, rename = "modelUsage", default)]
    pub model_usage: Option<&'a RawValue>,
    #[serde(borrow)]
    pub permission_denials: &'a RawValue,
    #[serde(borrow, default)]
    pub error: Option<&'a RawValue>,
}
impl QwenResult<'_> {
    pub fn successful(&self) -> bool {
        !self.is_error && self.subtype == "success"
    }
}
pub enum QwenEventData<'a> {
    Init(QwenInit<'a>),
    System(QwenSystem<'a>),
    Assistant(QwenMessage<'a>),
    User(QwenMessage<'a>),
    Stream(QwenStream<'a>),
    Result(QwenResult<'a>),
    Control,
}
pub type QwenEvent<'a> = StreamEvent<'a, QwenEventData<'a>>;
#[expect(
    clippy::large_enum_variant,
    reason = "Keep audited native frames borrowed inline without allocating each event."
)]
#[derive(Deserialize)]
struct Content<'a> {
    #[serde(borrow)]
    content: &'a RawValue,
    #[serde(borrow)]
    role: Cow<'a, str>,
    #[serde(borrow, default)]
    id: Option<Cow<'a, str>>,
    #[serde(rename = "type", borrow, default)]
    kind: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    model: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    usage: Option<&'a RawValue>,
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
    tool_use_id: Option<Cow<'a, str>>,
}
fn parent(raw: &RawValue, limits: &StreamWireLimits) -> Result<(), StreamWireError> {
    if raw.get() == "null" {
        return Ok(());
    }
    let id: Cow<'_, str> = parse(raw.get())?;
    identifier(&id, limits)
}
fn block(raw: &RawValue, limits: &StreamWireLimits) -> Result<(), StreamWireError> {
    let value: Block<'_> = parse(raw.get())?;
    match value.kind.as_ref() {
        "text" if value.text.is_none() => return Err(StreamWireError::schema()),
        "thinking" if value.thinking.is_none() => return Err(StreamWireError::schema()),
        "tool_use" => {
            #[derive(Deserialize)]
            struct Tool<'a> {
                #[serde(borrow)]
                id: Cow<'a, str>,
                #[serde(borrow)]
                name: Cow<'a, str>,
                #[serde(borrow)]
                input: &'a RawValue,
            }
            let tool: Tool<'_> = parse(raw.get())?;
            identifier(&tool.id, limits)?;
            identifier(&tool.name, limits)?;
            // Native input is unknown JSON, including null; never an authority grant.
            let _ = tool.input;
        }
        "tool_result" => identifier(
            value
                .tool_use_id
                .as_deref()
                .ok_or_else(StreamWireError::schema)?,
            limits,
        )?,
        _ => {}
    }
    let _ = value.signature;
    Ok(())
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
            let result = self
                .original
                .check()
                .map_err(StreamWireError::context)
                .and_then(|()| block(raw, self.limits));
            if let Err(error) = result {
                *self.cause = Some(error);
                return Err(de::Error::custom("native block"));
            }
        }
        Ok(())
    }
}
fn message(
    e: &QwenMessage<'_>,
    assistant: bool,
    limits: &StreamWireLimits,
    original: &SnapshotContext,
) -> Result<(), StreamWireError> {
    parent(e.parent_tool_use_id, limits)?;
    identifier(&e.session_id, limits)?;
    if let Some(uuid) = &e.uuid {
        identifier(uuid, limits)?;
    }
    let content: Content<'_> = parse(e.message.get())?;
    if assistant {
        identifier(
            e.uuid.as_deref().ok_or_else(StreamWireError::schema)?,
            limits,
        )?;
        identifier(
            content.id.as_deref().ok_or_else(StreamWireError::schema)?,
            limits,
        )?;
        identifier(
            content
                .model
                .as_deref()
                .ok_or_else(StreamWireError::schema)?,
            limits,
        )?;
        if content.kind.as_deref() != Some("message") || content.role != "assistant" {
            return Err(StreamWireError::schema());
        }
        let _: QwenUsage = parse(content.usage.ok_or_else(StreamWireError::schema)?.get())?;
    } else if content.role != "user" {
        return Err(StreamWireError::schema());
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
struct Denials<'a> {
    original: &'a SnapshotContext,
    limits: &'a StreamWireLimits,
    cause: &'a mut Option<StreamWireError>,
}
impl<'de> Visitor<'de> for Denials<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("native permission denials")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        #[derive(Deserialize)]
        struct Denial<'a> {
            #[serde(borrow)]
            tool_name: Cow<'a, str>,
            #[serde(borrow)]
            tool_use_id: Cow<'a, str>,
            #[serde(borrow)]
            tool_input: &'a RawValue,
        }
        while let Some(raw) = seq.next_element::<&RawValue>()? {
            let result = (|| {
                check(self.original)?;
                let denial: Denial<'_> = parse(raw.get())?;
                identifier(&denial.tool_name, self.limits)?;
                identifier(&denial.tool_use_id, self.limits)?;
                let _ = denial.tool_input;
                Ok(())
            })();
            if let Err(error) = result {
                *self.cause = Some(error);
                return Err(de::Error::custom("native denial"));
            }
        }
        Ok(())
    }
}
fn denials(
    raw: &RawValue,
    limits: &StreamWireLimits,
    original: &SnapshotContext,
) -> Result<(), StreamWireError> {
    let mut cause = None;
    let mut d = serde_json::Deserializer::from_str(raw.get());
    let parsed = d.deserialize_seq(Denials {
        original,
        limits,
        cause: &mut cause,
    });
    if let Some(error) = cause {
        return Err(error);
    }
    parsed.map_err(StreamWireError::json)?;
    d.end().map_err(StreamWireError::json)
}
#[derive(Deserialize)]
struct Partial<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    index: Option<u64>,
    #[serde(borrow, default)]
    tool_use_id: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    content: Option<&'a RawValue>,
    #[serde(borrow, default)]
    goal_state: Option<&'a RawValue>,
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
}
pub fn decode_qwen_frame<'a>(
    frame: &'a [u8],
    limits: &StreamWireLimits,
    original: &SnapshotContext,
) -> Result<Option<QwenEvent<'a>>, StreamWireError> {
    let native = native_frame(frame, limits, original)?;
    let d: Discriminator<'_> = parse(native.get())?;
    let data = match d.kind.as_ref() {
        "system" => {
            let system: QwenSystem<'_> = parse(native.get())?;
            identifier(&system.uuid, limits)?;
            identifier(&system.session_id, limits)?;
            identifier(&system.subtype, limits)?;
            if system.subtype == "init" {
                let e: QwenInit<'_> = parse(native.get())?;
                identifier(&e.model, limits)?;
                QwenEventData::Init(e)
            } else {
                QwenEventData::System(system)
            }
        }
        "assistant" | "user" => {
            let e: QwenMessage<'_> = parse(native.get())?;
            message(&e, d.kind == "assistant", limits, original)?;
            if d.kind == "assistant" {
                QwenEventData::Assistant(e)
            } else {
                QwenEventData::User(e)
            }
        }
        "stream_event" => {
            let e: QwenStream<'_> = parse(native.get())?;
            identifier(&e.uuid, limits)?;
            identifier(&e.session_id, limits)?;
            parent(e.parent_tool_use_id, limits)?;
            let partial: Partial<'_> = parse(e.event.get())?;
            match partial.kind.as_ref() {
                "message_start" => {
                    #[derive(Deserialize)]
                    struct Start<'a> {
                        #[serde(borrow)]
                        id: Cow<'a, str>,
                        #[serde(borrow)]
                        role: Cow<'a, str>,
                        #[serde(borrow)]
                        model: Cow<'a, str>,
                        content: [(); 0],
                    }
                    let start: Start<'_> =
                        parse(partial.message.ok_or_else(StreamWireError::schema)?.get())?;
                    identifier(&start.id, limits)?;
                    identifier(&start.model, limits)?;
                    if start.role != "assistant" {
                        return Err(StreamWireError::schema());
                    }
                    let _ = start.content;
                }
                "content_block_start" => {
                    partial.index.ok_or_else(StreamWireError::schema)?;
                    block(
                        partial.content_block.ok_or_else(StreamWireError::schema)?,
                        limits,
                    )?;
                }
                "content_block_stop" => {
                    partial.index.ok_or_else(StreamWireError::schema)?;
                }
                "tool_progress" => {
                    identifier(
                        partial
                            .tool_use_id
                            .as_deref()
                            .ok_or_else(StreamWireError::schema)?,
                        limits,
                    )?;
                    object(partial.content.ok_or_else(StreamWireError::schema)?)?;
                }
                "goal_state" => {
                    object(partial.goal_state.ok_or_else(StreamWireError::schema)?)?;
                }
                "content_block_delta" => {
                    partial.index.ok_or_else(StreamWireError::schema)?;
                    let delta: Delta<'_> =
                        parse(partial.delta.ok_or_else(StreamWireError::schema)?.get())?;
                    let missing = match delta.kind.as_ref() {
                        "text_delta" => delta.text.is_none(),
                        "thinking_delta" => delta.thinking.is_none(),
                        "input_json_delta" => delta.partial_json.is_none(),
                        _ => false,
                    };
                    if missing {
                        return Err(StreamWireError::schema());
                    }
                }
                _ => {}
            }
            QwenEventData::Stream(e)
        }
        "result" => {
            let e: QwenResult<'_> = parse(native.get())?;
            identifier(&e.uuid, limits)?;
            identifier(&e.session_id, limits)?;
            identifier(&e.subtype, limits)?;
            if !e.is_error && (!e.successful() || e.result.is_none()) {
                return Err(StreamWireError::schema());
            }
            let _: QwenUsage = parse(e.usage.get())?;
            if let Some(usage) = e.model_usage {
                object(usage)?;
            }
            denials(e.permission_denials, limits, original)?;
            if let Some(error) = e.error {
                #[derive(Deserialize)]
                struct ErrorMessage<'a> {
                    #[serde(borrow)]
                    message: Cow<'a, str>,
                }
                let native_error: ErrorMessage<'_> = parse(error.get())?;
                let _ = native_error.message;
            }
            QwenEventData::Result(e)
        }
        "control_request" => {
            #[derive(Deserialize)]
            struct Request<'a> {
                #[serde(borrow)]
                request_id: Cow<'a, str>,
                #[serde(borrow)]
                request: &'a RawValue,
            }
            let request: Request<'_> = parse(native.get())?;
            identifier(&request.request_id, limits)?;
            #[derive(Deserialize)]
            struct RequestPayload<'a> {
                #[serde(borrow)]
                subtype: Cow<'a, str>,
            }
            let payload: RequestPayload<'_> = parse(request.request.get())?;
            identifier(&payload.subtype, limits)?;
            QwenEventData::Control
        }
        "control_response" => {
            #[derive(Deserialize)]
            struct Response<'a> {
                #[serde(borrow)]
                response: &'a RawValue,
            }
            #[derive(Deserialize)]
            struct Payload<'a> {
                #[serde(borrow)]
                request_id: Cow<'a, str>,
                #[serde(borrow)]
                subtype: Cow<'a, str>,
            }
            let response: Response<'_> = parse(native.get())?;
            let payload: Payload<'_> = parse(response.response.get())?;
            identifier(&payload.request_id, limits)?;
            identifier(&payload.subtype, limits)?;
            match payload.subtype.as_ref() {
                "success" => {
                    #[derive(Deserialize)]
                    struct Success<'a> {
                        #[serde(borrow)]
                        response: &'a RawValue,
                    }
                    let value: Success<'_> = parse(response.response.get())?;
                    let _ = value.response;
                }
                "error" => {
                    #[derive(Deserialize)]
                    struct Error<'a> {
                        #[serde(borrow)]
                        error: &'a RawValue,
                    }
                    let value: Error<'_> = parse(response.response.get())?;
                    if !value.error.get().starts_with('"') {
                        object(value.error)?;
                    }
                }
                _ => {}
            }
            QwenEventData::Control
        }
        _ => {
            check(original)?;
            return Ok(None);
        }
    };
    check(original)?;
    Ok(Some(StreamEvent { native, data }))
}
