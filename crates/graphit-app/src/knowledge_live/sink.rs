//! Agent events become Live events while the agent works, with private values redacted.
use super::{Access, EventData, service::LiveSessionService};
use graphit_ai::agent::{Event, Sink};
use serde_json::Value;
use std::{collections::BTreeSet, io};
use zeroize::Zeroizing;

#[derive(Clone, Copy, PartialEq, Eq)]
enum TextKind {
    Answer,
    Thinking,
}

pub(super) struct LiveSink<'a> {
    service: &'a LiveSessionService,
    access: &'a Access<'a>,
    session: &'a str,
    turn: &'a str,
    allowed: &'a (dyn Fn() -> bool + Sync),
    secrets: Vec<Zeroizing<String>>,
    pending: Option<(TextKind, String)>,
    tools: BTreeSet<String>,
    finished: BTreeSet<String>,
    native: Option<String>,
}
impl<'a> LiveSink<'a> {
    pub fn new(
        service: &'a LiveSessionService,
        access: &'a Access<'a>,
        session: &'a str,
        turn: &'a str,
        allowed: &'a (dyn Fn() -> bool + Sync),
        secrets: &[String],
    ) -> Self {
        Self {
            service,
            access,
            session,
            turn,
            allowed,
            secrets: secrets
                .iter()
                .filter(|s| !s.is_empty())
                .map(|s| Zeroizing::new(s.clone()))
                .collect(),
            pending: None,
            tools: BTreeSet::new(),
            finished: BTreeSet::new(),
            native: None,
        }
    }
    fn check(&self) -> io::Result<()> {
        self.access.write()?;
        if !(self.allowed)() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.access.original().snapshot().check()
    }
    fn emit(&self, data: EventData) -> io::Result<()> {
        self.service
            .emit(self.access, self.session, Some(self.turn), data)
            .map(|_| ())
            .map_err(|e| io::Error::new(e.kind(), e))
    }
    fn redact(&self, mut value: String) -> String {
        for secret in &self.secrets {
            value = value.replace(secret.as_str(), "[redacted]");
        }
        value
    }
    fn public_value(&self, value: Value) -> io::Result<Value> {
        match value {
            Value::String(s) => Ok(Value::String(self.redact(s))),
            Value::Array(values) => values
                .into_iter()
                .map(|v| self.public_value(v))
                .collect::<io::Result<Vec<_>>>()
                .map(Value::Array),
            Value::Object(values) => {
                let mut result = serde_json::Map::new();
                for (key, value) in values {
                    if key == "_meta" {
                        continue;
                    }
                    let key = self.redact(key);
                    if result.insert(key, self.public_value(value)?).is_some() {
                        return Err(io::ErrorKind::InvalidData.into());
                    }
                }
                Ok(Value::Object(result))
            }
            other => Ok(other),
        }
    }
    fn text_event(&self, kind: TextKind, text: String) -> io::Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        self.emit(match kind {
            TextKind::Answer => EventData::Text { text },
            TextKind::Thinking => EventData::Thinking { text },
        })
    }
    fn flush(&mut self) -> io::Result<()> {
        if let Some((kind, pending)) = self.pending.take()
            && !pending.is_empty()
        {
            // A proper secret prefix is intentionally withheld across chunk boundaries.
            self.text_event(kind, "[redacted]".into())?;
        }
        Ok(())
    }
    fn text(&mut self, kind: TextKind, chunk: &str) -> io::Result<()> {
        if self
            .pending
            .as_ref()
            .is_some_and(|(previous, _)| *previous != kind)
        {
            self.flush()?;
        }
        let mut text = self
            .pending
            .take()
            .map_or_else(String::new, |(_, text)| text);
        text.try_reserve(chunk.len())
            .map_err(|_| io::ErrorKind::OutOfMemory)?;
        text.push_str(chunk);
        let text = self.redact(text);
        let mut withheld = 0;
        for secret in &self.secrets {
            for (length, _) in secret.char_indices().skip(1) {
                if length > withheld && text.ends_with(&secret[..length]) {
                    withheld = length;
                }
            }
        }
        let split = text.len() - withheld;
        let pending = text[split..].to_owned();
        self.text_event(kind, text[..split].to_owned())?;
        self.pending = Some((kind, pending));
        Ok(())
    }
    /// The agent's native session, once it announced one.
    pub fn session(&self) -> Option<&str> {
        self.native.as_deref()
    }
    pub fn finish(&mut self) -> io::Result<()> {
        self.access.write()?;
        if !(self.allowed)() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.flush()
    }
}
impl Sink for LiveSink<'_> {
    async fn event(&mut self, event: Event) -> io::Result<()> {
        self.check()?;
        match event {
            Event::Session { id } => {
                if !self.secrets.iter().any(|s| s.as_str() == id) {
                    self.secrets.push(Zeroizing::new(id.clone()));
                }
                self.native = Some(id);
            }
            Event::Text { text } => self.text(TextKind::Answer, &text)?,
            Event::Thinking { text } => self.text(TextKind::Thinking, &text)?,
            Event::ToolCall { id, title, input } => {
                self.flush()?;
                // Each call is shown once.
                if !self.tools.insert(id.clone()) {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                self.emit(EventData::ToolUse {
                    tool_call_id: self.redact(id),
                    name: None,
                    title: self.redact(title),
                    input: self.public_value(input)?,
                })?;
            }
            Event::ToolResult {
                id,
                output,
                is_error,
            } => {
                self.flush()?;
                if self.finished.insert(id.clone()) {
                    self.emit(EventData::ToolResult {
                        tool_call_id: self.redact(id),
                        output: self.public_value(output)?,
                        is_error,
                    })?;
                }
            }
        }
        self.check()
    }
}
