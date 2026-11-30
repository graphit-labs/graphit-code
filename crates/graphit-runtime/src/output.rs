use graphit_core::file_io::SnapshotContext;
use graphit_hub::native::NativeBinding;
use std::{
    fmt,
    io::{self, Write},
};

pub use graphit_hub::agents::HookEvent;
use graphit_hub::agents::Wire;

/// Already composed input, never evidence of authorization or successful delivery.
pub enum OutputMessage<'a> {
    Context(&'a str),
    Quiet,
}

/// Positive byte limits for each payload; no hidden defaults or batch accounting.
#[derive(Clone, Copy, Debug)]
pub struct OutputLimits {
    pub max_context_bytes: usize,
    pub max_output_bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputError {
    InvalidLimits,
    UnsupportedBoundary,
    ContextUnavailable,
    EmptyContext,
    LimitExceeded,
    Cancelled,
    DeadlineExceeded,
    Allocation,
    Encoding,
}
impl fmt::Display for OutputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidLimits => "invalid runtime output limits",
            Self::UnsupportedBoundary => "unsupported native runtime boundary",
            Self::ContextUnavailable => "native boundary cannot deliver context",
            Self::EmptyContext => "runtime context is empty",
            Self::LimitExceeded => "runtime output limit exceeded",
            Self::Cancelled => "runtime output request cancelled",
            Self::DeadlineExceeded => "runtime output request deadline exceeded",
            Self::Allocation => "runtime output allocation unavailable",
            Self::Encoding => "runtime output encoding failed",
        })
    }
}
impl std::error::Error for OutputError {}

/// Private limits and the original borrowed request; encoding never replaces it.
pub struct OutputContext<'a> {
    request: &'a SnapshotContext,
    limits: OutputLimits,
}
impl<'a> OutputContext<'a> {
    pub fn new(limits: OutputLimits, request: &'a SnapshotContext) -> Result<Self, OutputError> {
        if limits.max_context_bytes == 0 || limits.max_output_bytes == 0 {
            return Err(OutputError::InvalidLimits);
        }
        check(request)?;
        Ok(Self { request, limits })
    }
}

/// Complete private payload. The channel must be consumed by the real host adapter.
/// This type deliberately does not implement Debug, Clone or serialization.
pub struct EncodedOutput {
    bytes: Vec<u8>,
}
impl EncodedOutput {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    /// Transfer the completed payload to the real adapter without copying its body.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

struct Profile {
    name: &'static str,
    wire: Wire,
}
fn profile(binding: NativeBinding, event: HookEvent) -> Result<Profile, OutputError> {
    let hook = event
        .binding(binding)
        .map_err(|_| OutputError::UnsupportedBoundary)?;
    Ok(Profile {
        name: hook.native,
        wire: hook.wire,
    })
}

/// Serialize without lifecycle effects. No returned bytes exist on any error.
pub fn encode(
    binding: NativeBinding,
    event: HookEvent,
    message: OutputMessage<'_>,
    context: &OutputContext<'_>,
) -> Result<EncodedOutput, OutputError> {
    check(context.request)?;
    let profile = profile(binding, event)?;
    let text = match message {
        OutputMessage::Quiet => None,
        OutputMessage::Context(text) => {
            if !profile.wire.injects() {
                return Err(OutputError::ContextUnavailable);
            }
            if text.len() > context.limits.max_context_bytes {
                return Err(OutputError::LimitExceeded);
            }
            // Byte admission precedes even the whitespace scan.
            if !nonblank(text, context.request)? {
                return Err(OutputError::EmptyContext);
            }
            check(context.request)?;
            Some(text)
        }
    };
    let mut writer = BufferWriter {
        request: context.request,
        bytes: Vec::new(),
        maximum: context.limits.max_output_bytes,
        failure: None,
    };
    if serialize(&profile, text, &mut writer).is_err() {
        return Err(writer.failure.unwrap_or(OutputError::Encoding));
    }
    check(context.request)?;
    Ok(EncodedOutput {
        bytes: writer.bytes,
    })
}

fn check(request: &SnapshotContext) -> Result<(), OutputError> {
    request.check().map_err(|error| match error.kind() {
        io::ErrorKind::Interrupted => OutputError::Cancelled,
        io::ErrorKind::TimedOut => OutputError::DeadlineExceeded,
        _ => OutputError::Encoding,
    })
}
fn nonblank(text: &str, request: &SnapshotContext) -> Result<bool, OutputError> {
    for (index, character) in text.chars().enumerate() {
        if index % 1024 == 0 {
            check(request)?;
        }
        if !character.is_whitespace() {
            return Ok(true);
        }
    }
    Ok(false)
}
fn serialize<W: Write>(profile: &Profile, text: Option<&str>, writer: &mut W) -> io::Result<()> {
    use serde_json::json;
    let Some(body) = text else {
        return Ok(());
    };
    let value = match profile.wire {
        Wire::Text => {
            for chunk in body.as_bytes().chunks(4096) {
                writer.write_all(chunk)?;
            }
            return Ok(());
        }
        Wire::HookSpecific => json!({"hookSpecificOutput": {
            "hookEventName": profile.name, "additionalContext": body,
        }}),
        Wire::SnakeContext => json!({"additional_context": body}),
        Wire::CamelContext => json!({"additionalContext": body}),
        Wire::InjectSteps => json!({"injectSteps": [{"systemMessage": body}]}),
        Wire::ClineContext => json!({"context": body}),
        Wire::VibeContext => json!({"hook_specific_output": {"additional_context": body}}),
        Wire::Observe => return Err(io::ErrorKind::InvalidInput.into()),
    };
    serde_json::to_writer(writer, &value).map_err(|_| io::Error::from(io::ErrorKind::Other))
}

struct BufferWriter<'a> {
    request: &'a SnapshotContext,
    bytes: Vec<u8>,
    maximum: usize,
    failure: Option<OutputError>,
}
impl BufferWriter<'_> {
    fn check(&mut self) -> io::Result<()> {
        if self.failure.is_some() {
            return Err(io::ErrorKind::Other.into());
        }
        check(self.request).map_err(|cause| self.fail(cause))
    }
    fn fail(&mut self, cause: OutputError) -> io::Error {
        if self.failure.is_none() {
            self.failure = Some(cause);
        }
        io::ErrorKind::Other.into()
    }
}
impl Write for BufferWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.check()?;
        if self
            .bytes
            .len()
            .checked_add(bytes.len())
            .is_none_or(|len| len > self.maximum)
        {
            return Err(self.fail(OutputError::LimitExceeded));
        }
        self.bytes
            .try_reserve_exact(bytes.len())
            .map_err(|_| self.fail(OutputError::Allocation))?;
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        // Never retry a persistent cancellation, including an empty chunk.
        self.write(bytes).map(|_| ())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.check()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use graphit_core::file_lock::Cancellation;
    use std::time::{Duration, Instant};

    #[test]
    fn failed_output_append_preserves_first_limit_cause_and_buffer() {
        let cancellation = Cancellation::default();
        let original = SnapshotContext::new(
            Instant::now() + Duration::from_secs(10),
            cancellation.clone(),
        );
        let mut writer = BufferWriter {
            request: &original,
            bytes: Vec::new(),
            maximum: 2,
            failure: None,
        };
        writer.write_all(b"{}").unwrap();
        let capacity = writer.bytes.capacity();
        assert!(writer.write_all(b"extra").is_err());
        cancellation.cancel();
        assert!(writer.write_all(b"").is_err());
        assert!(writer.flush().is_err());
        assert_eq!(writer.failure, Some(OutputError::LimitExceeded));
        assert_eq!(writer.bytes, b"{}");
        assert_eq!(writer.bytes.capacity(), capacity);
    }
}
