//! Cursor print-mode NDJSON; native payloads remain borrowed and never diagnostics.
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
pub struct CursorInit<'a> {
    #[serde(borrow)]
    pub session_id: Cow<'a, str>,
    #[serde(borrow)]
    pub model: Cow<'a, str>,
}
#[derive(Deserialize)]
pub struct CursorMessage<'a> {
    #[serde(borrow)]
    pub session_id: Cow<'a, str>,
    #[serde(borrow)]
    pub message: &'a RawValue,
}
#[derive(Deserialize)]
pub struct CursorToolCall<'a> {
    #[serde(borrow)]
    pub subtype: Cow<'a, str>,
    #[serde(borrow)]
    pub session_id: Cow<'a, str>,
    #[serde(borrow)]
    pub call_id: Cow<'a, str>,
    #[serde(borrow)]
    pub tool_call: &'a RawValue,
}
#[derive(Deserialize)]
pub struct CursorResult<'a> {
    #[serde(borrow)]
    pub subtype: Cow<'a, str>,
    pub is_error: bool,
    pub duration_ms: u64,
    pub duration_api_ms: u64,
    #[serde(borrow)]
    pub result: Cow<'a, str>,
    #[serde(borrow)]
    pub session_id: Cow<'a, str>,
    #[serde(borrow, default)]
    pub request_id: Option<Cow<'a, str>>,
}
impl CursorResult<'_> {
    pub fn successful(&self) -> bool {
        self.subtype == "success" && !self.is_error
    }
}
pub enum CursorEventData<'a> {
    Init(CursorInit<'a>),
    User(CursorMessage<'a>),
    Assistant(CursorMessage<'a>),
    ToolCall(CursorToolCall<'a>),
    Result(CursorResult<'a>),
}
pub type CursorEvent<'a> = StreamEvent<'a, CursorEventData<'a>>;

#[derive(Deserialize)]
struct Content<'a> {
    #[serde(borrow)]
    role: Cow<'a, str>,
    #[serde(borrow)]
    content: &'a RawValue,
}
#[derive(Deserialize)]
struct Block<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    #[serde(borrow, default)]
    text: Option<Cow<'a, str>>,
}
struct Blocks<'a> {
    original: &'a SnapshotContext,
    cause: &'a mut Option<StreamWireError>,
}
impl<'de> Visitor<'de> for Blocks<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("native content array")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while let Some(raw) = seq.next_element::<&RawValue>()? {
            let check = (|| {
                check(self.original)?;
                let block: Block<'_> = parse(raw.get())?;
                if block.kind == "text" && block.text.is_none() {
                    return Err(StreamWireError::schema());
                }
                Ok(())
            })();
            if let Err(cause) = check {
                *self.cause = Some(cause);
                return Err(de::Error::custom("native content"));
            }
        }
        Ok(())
    }
}
fn message(
    e: &CursorMessage<'_>,
    role: &str,
    limits: &StreamWireLimits,
    original: &SnapshotContext,
) -> Result<(), StreamWireError> {
    identifier(&e.session_id, limits)?;
    object(e.message)?;
    let content: Content<'_> = parse(e.message.get())?;
    if content.role != role {
        return Err(StreamWireError::schema());
    }
    let mut cause = None;
    let mut d = serde_json::Deserializer::from_str(content.content.get());
    let parsed = d.deserialize_seq(Blocks {
        original,
        cause: &mut cause,
    });
    if let Some(cause) = cause {
        return Err(cause);
    }
    parsed.map_err(StreamWireError::json)?;
    d.end().map_err(StreamWireError::json)
}
pub fn decode_cursor_frame<'a>(
    frame: &'a [u8],
    limits: &StreamWireLimits,
    original: &SnapshotContext,
) -> Result<Option<CursorEvent<'a>>, StreamWireError> {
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
            if system.subtype != "init" {
                return Ok(None);
            }
            let e: CursorInit<'_> = parse(native.get())?;
            identifier(&e.session_id, limits)?;
            identifier(&e.model, limits)?;
            CursorEventData::Init(e)
        }
        "user" | "assistant" => {
            let e: CursorMessage<'_> = parse(native.get())?;
            message(&e, &d.kind, limits, original)?;
            if d.kind == "user" {
                CursorEventData::User(e)
            } else {
                CursorEventData::Assistant(e)
            }
        }
        "tool_call" => {
            let e: CursorToolCall<'_> = parse(native.get())?;
            identifier(&e.session_id, limits)?;
            identifier(&e.call_id, limits)?;
            object(e.tool_call)?;
            if !matches!(e.subtype.as_ref(), "started" | "completed") {
                return Ok(None);
            }
            CursorEventData::ToolCall(e)
        }
        "result" => {
            let e: CursorResult<'_> = parse(native.get())?;
            identifier(&e.session_id, limits)?;
            if let Some(id) = &e.request_id {
                identifier(id, limits)?;
            }
            CursorEventData::Result(e)
        }
        _ => return Ok(None),
    };
    check(original)?;
    Ok(Some(StreamEvent { native, data }))
}
