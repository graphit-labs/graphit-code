//! Antigravity's native headless NDJSON; opaque values remain borrowed.
use crate::cli_stream::StreamWireLimits;
use crate::cli_stream_wire::{
    StreamEvent, StreamWireError, check, identifier, native_frame, object, parse,
};
use graphit_core::file_io::SnapshotContext;
use serde::Deserialize;
use serde_json::value::RawValue;
use std::borrow::Cow;

#[derive(Deserialize)]
struct Discriminator<'a> {
    #[serde(borrow)]
    event: Cow<'a, str>,
}
#[derive(Deserialize)]
pub struct AntigravityInit<'a> {
    #[serde(borrow)]
    pub conversation_id: Cow<'a, str>,
    #[serde(borrow)]
    pub init: AntigravityInitSettings<'a>,
}
#[derive(Deserialize)]
pub struct AntigravityInitSettings<'a> {
    #[serde(borrow, default)]
    pub model: Option<Cow<'a, str>>,
}
#[derive(Deserialize)]
pub struct AntigravityStep<'a> {
    #[serde(borrow)]
    pub conversation_id: Cow<'a, str>,
    pub step_index: u64,
    #[serde(borrow)]
    pub state: Cow<'a, str>,
    #[serde(borrow)]
    pub step_type: Cow<'a, str>,
    #[serde(borrow, default)]
    pub text_delta: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    pub tool_name: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    pub tool_info: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub subagent_info: Option<&'a RawValue>,
    #[serde(borrow, default)]
    pub usage: Option<&'a RawValue>,
    pub duration_seconds: Option<f64>,
}
#[derive(Deserialize)]
pub struct AntigravityResult<'a> {
    #[serde(borrow)]
    pub conversation_id: Cow<'a, str>,
    #[serde(borrow)]
    pub status: Cow<'a, str>,
    #[serde(borrow, default)]
    pub response: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    pub error: Option<Cow<'a, str>>,
    #[serde(borrow, default)]
    pub usage: Option<&'a RawValue>,
    pub duration_seconds: Option<f64>,
    pub num_turns: Option<u64>,
}
impl AntigravityResult<'_> {
    pub fn successful(&self) -> bool {
        self.status == "SUCCESS" && self.error.is_none() && self.response.is_some()
    }
}
pub enum AntigravityEventData<'a> {
    Init(AntigravityInit<'a>),
    Step(AntigravityStep<'a>),
    Result(AntigravityResult<'a>),
}
pub type AntigravityEvent<'a> = StreamEvent<'a, AntigravityEventData<'a>>;

fn duration(value: Option<f64>) -> Result<(), StreamWireError> {
    if value.is_some_and(|value| !value.is_finite() || value < 0.0) {
        Err(StreamWireError::schema())
    } else {
        Ok(())
    }
}
pub fn decode_antigravity_frame<'a>(
    frame: &'a [u8],
    limits: &StreamWireLimits,
    original: &SnapshotContext,
) -> Result<Option<AntigravityEvent<'a>>, StreamWireError> {
    let native = native_frame(frame, limits, original)?;
    let discriminator: Discriminator<'_> = parse(native.get())?;
    let data = match discriminator.event.as_ref() {
        "init" => {
            let init: AntigravityInit<'_> = parse(native.get())?;
            identifier(&init.conversation_id, limits)?;
            if let Some(model) = &init.init.model {
                identifier(model, limits)?;
            }
            AntigravityEventData::Init(init)
        }
        "step_update" => {
            #[derive(Deserialize)]
            struct Envelope<'a> {
                #[serde(borrow)]
                step_update: AntigravityStep<'a>,
            }
            let step = parse::<Envelope<'_>>(native.get())?.step_update;
            identifier(&step.conversation_id, limits)?;
            identifier(&step.state, limits)?;
            identifier(&step.step_type, limits)?;
            if let Some(name) = &step.tool_name {
                identifier(name, limits)?;
            }
            for value in [step.tool_info, step.subagent_info, step.usage]
                .into_iter()
                .flatten()
            {
                object(value)?;
            }
            duration(step.duration_seconds)?;
            AntigravityEventData::Step(step)
        }
        "result" => {
            #[derive(Deserialize)]
            struct Envelope<'a> {
                #[serde(borrow)]
                result: AntigravityResult<'a>,
            }
            let result = parse::<Envelope<'_>>(native.get())?.result;
            // Native startup errors may precede init and have an empty conversation id.
            if result.conversation_id.len() > limits.id_bytes {
                return Err(StreamWireError::schema());
            }
            identifier(&result.status, limits)?;
            if result.status == "SUCCESS" {
                identifier(&result.conversation_id, limits)?;
                if result.response.is_none() || result.error.is_some() {
                    return Err(StreamWireError::schema());
                }
            }
            if let Some(usage) = result.usage {
                object(usage)?;
            }
            duration(result.duration_seconds)?;
            AntigravityEventData::Result(result)
        }
        _ => return Ok(None),
    };
    check(original)?;
    Ok(Some(StreamEvent { native, data }))
}

/// Encode a single native user turn; close the Process stdin after these bytes.
pub fn encode_antigravity_prompt(prompt: &str) -> Result<Vec<u8>, serde_json::Error> {
    #[derive(serde::Serialize)]
    struct Message<'a> {
        content: &'a str,
    }
    #[derive(serde::Serialize)]
    struct Input<'a> {
        event: &'static str,
        message: Message<'a>,
    }
    let mut bytes = serde_json::to_vec(&Input {
        event: "user",
        message: Message { content: prompt },
    })?;
    bytes.push(b'\n');
    Ok(bytes)
}
