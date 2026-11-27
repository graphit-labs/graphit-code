//! Shared frame validation for the line-delimited JSON agent CLIs; native
//! payloads stay borrowed and never appear in diagnostics.
use crate::cli_codex_wire::{CodexWireError, CodexWireLimits, audit_json_frame};
use graphit_core::file_io::SnapshotContext;
use serde::Deserialize;
use serde_json::value::RawValue;
use std::{fmt, io};

/// One decoded frame: the byte-preserved native object and its typed view.
pub struct StreamEvent<'a, D> {
    pub native: &'a RawValue,
    pub data: D,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamWireReason {
    Policy,
    Audit,
    Schema,
    Context,
}
enum Cause {
    Audit(CodexWireError),
    Json(serde_json::Error),
    Io(io::Error),
}
pub struct StreamWireError {
    reason: StreamWireReason,
    cause: Option<Cause>,
}
impl StreamWireError {
    pub fn reason(&self) -> StreamWireReason {
        self.reason
    }
    pub(crate) fn policy() -> Self {
        Self {
            reason: StreamWireReason::Policy,
            cause: None,
        }
    }
    pub(crate) fn schema() -> Self {
        Self {
            reason: StreamWireReason::Schema,
            cause: None,
        }
    }
    pub(crate) fn json(e: serde_json::Error) -> Self {
        Self {
            reason: StreamWireReason::Schema,
            cause: Some(Cause::Json(e)),
        }
    }
    pub(crate) fn audit(e: CodexWireError) -> Self {
        Self {
            reason: StreamWireReason::Audit,
            cause: Some(Cause::Audit(e)),
        }
    }
    pub(crate) fn context(e: io::Error) -> Self {
        Self {
            reason: StreamWireReason::Context,
            cause: Some(Cause::Io(e)),
        }
    }
}
impl fmt::Debug for StreamWireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("StreamWireError");
        d.field("reason", &self.reason);
        match &self.cause {
            Some(Cause::Audit(e)) => {
                d.field("audit", e);
            }
            Some(Cause::Json(e)) => {
                d.field("category", &e.classify())
                    .field("line", &e.line())
                    .field("column", &e.column());
            }
            Some(Cause::Io(e)) => {
                d.field("io_kind", &e.kind());
            }
            None => {}
        }
        d.finish()
    }
}
impl fmt::Display for StreamWireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}
impl std::error::Error for StreamWireError {}

pub(crate) fn parse<'a, T: Deserialize<'a>>(text: &'a str) -> Result<T, StreamWireError> {
    serde_json::from_str(text).map_err(StreamWireError::json)
}
/// A nonempty native identifier within the configured byte bound.
pub(crate) fn identifier(text: &str, limits: &CodexWireLimits) -> Result<(), StreamWireError> {
    if text.is_empty() || text.len() > limits.id_bytes {
        Err(StreamWireError::policy())
    } else {
        Ok(())
    }
}
/// An opaque native value that must be a JSON object (`{`) or array (`[`).
pub(crate) fn shape(value: &RawValue, opening: char) -> Result<(), StreamWireError> {
    if value.get().starts_with(opening) {
        Ok(())
    } else {
        Err(StreamWireError::schema())
    }
}
pub(crate) fn object(value: &RawValue) -> Result<(), StreamWireError> {
    shape(value, '{')
}
pub(crate) fn check(original: &SnapshotContext) -> Result<(), StreamWireError> {
    original.check().map_err(StreamWireError::context)
}
/// Audit size and nesting under the caller's context, then borrow the native object.
pub(crate) fn native_frame<'a>(
    frame: &'a [u8],
    limits: &CodexWireLimits,
    original: &SnapshotContext,
) -> Result<&'a RawValue, StreamWireError> {
    check(original)?;
    limits.validate().map_err(StreamWireError::audit)?;
    audit_json_frame(frame, limits, original).map_err(StreamWireError::audit)?;
    serde_json::from_slice(frame).map_err(StreamWireError::json)
}
/// The native `type` (or another) discriminator of a frame.
#[derive(Deserialize)]
pub(crate) struct Discriminator<'a> {
    #[serde(rename = "type", borrow)]
    pub(crate) kind: std::borrow::Cow<'a, str>,
}
