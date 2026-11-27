//! The caller's original cancellation signal and absolute deadline.
use graphit_core::file_lock::Cancellation;
use secrecy::zeroize::Zeroizing;
use std::{fmt, io, time::Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextError {
    Cancelled,
    Deadline,
}
impl fmt::Display for ContextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Cancelled => "inference cancelled",
            Self::Deadline => "inference deadline exceeded",
        })
    }
}
impl std::error::Error for ContextError {}

/// Borrowing preserves the identity of the original signal; copying this context
/// never extends the deadline or creates a new cancellation state.
#[derive(Clone, Copy)]
pub struct InferenceContext<'a> {
    cancellation: &'a Cancellation,
    deadline: Instant,
}
impl<'a> InferenceContext<'a> {
    pub fn new(cancellation: &'a Cancellation, deadline: Instant) -> Self {
        Self {
            cancellation,
            deadline,
        }
    }
    pub fn cancellation(self) -> &'a Cancellation {
        self.cancellation
    }
    pub fn deadline(self) -> Instant {
        self.deadline
    }
    pub fn check(self) -> Result<(), ContextError> {
        if self.cancellation.is_cancelled() {
            Err(ContextError::Cancelled)
        } else if Instant::now() >= self.deadline {
            Err(ContextError::Deadline)
        } else {
            Ok(())
        }
    }
}

/// Why [`encode_json`] stopped before producing a complete body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EncodeStop {
    Context(ContextError),
    Limit,
    Allocation,
    Codec,
}
impl From<ContextError> for EncodeStop {
    fn from(error: ContextError) -> Self {
        Self::Context(error)
    }
}

/// Serialize `value` into at most `cap` zeroized bytes, checking `context` per fragment.
pub(crate) fn encode_json<T: serde::Serialize>(
    value: &T,
    cap: usize,
    context: InferenceContext<'_>,
) -> Result<Zeroizing<Vec<u8>>, EncodeStop> {
    let mut writer = BoundedWriter {
        bytes: Zeroizing::new(Vec::new()),
        cap,
        context,
        failure: None,
    };
    if serde_json::to_writer(&mut writer, value).is_err() {
        return Err(writer.failure.unwrap_or(EncodeStop::Codec));
    }
    context.check()?;
    Ok(writer.bytes)
}
struct BoundedWriter<'a> {
    bytes: Zeroizing<Vec<u8>>,
    cap: usize,
    context: InferenceContext<'a>,
    failure: Option<EncodeStop>,
}
impl BoundedWriter<'_> {
    fn append(&mut self, data: &[u8]) -> Result<(), EncodeStop> {
        self.context.check()?;
        let required = self
            .bytes
            .len()
            .checked_add(data.len())
            .filter(|n| *n <= self.cap)
            .ok_or(EncodeStop::Limit)?;
        if required > self.bytes.capacity() {
            // Geometric growth avoids reallocating for each Serde fragment,
            // while the requested capacity remains within the byte budget.
            let target = self
                .bytes
                .capacity()
                .max(data.len())
                .checked_mul(2)
                .unwrap_or(self.cap)
                .min(self.cap)
                .max(required);
            let additional = target - self.bytes.len();
            self.bytes
                .try_reserve_exact(additional)
                .map_err(|_| EncodeStop::Allocation)?;
        }
        self.bytes.extend_from_slice(data);
        Ok(())
    }
}
impl io::Write for BoundedWriter<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.append(data).map_err(|stop| {
            self.failure = Some(stop);
            io::Error::other("bounded encoding stopped")
        })?;
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
