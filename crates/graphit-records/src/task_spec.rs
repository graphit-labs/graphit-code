//! Persisted Task specification and its field-level validation.

use crate::task_schedule::TaskSchedule;
use graphit_core::file_io::SnapshotContext;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{error::Error, fmt, io, num::NonZeroU128};

/// An observed Task identifier; construction does not generate an identifier.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TaskId(NonZeroU128);
impl TaskId {
    pub const fn new(value: NonZeroU128) -> Self {
        Self(value)
    }
    pub const fn get(self) -> NonZeroU128 {
        self.0
    }
}

/// Identifier of one persisted acceptance item.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct CheckId(NonZeroU128);
impl CheckId {
    pub const fn new(value: NonZeroU128) -> Self {
        Self(value)
    }
    pub const fn get(self) -> NonZeroU128 {
        self.0
    }
}

/// New rows write `Acceptance`; `Test` is decoded from rows written before the simplification.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckKind {
    Acceptance,
    Test,
}
/// New rows write `Pending`; the other states are decoded from older rows.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Pending,
    Passed,
    Failed,
    Superseded,
}

impl Serialize for TaskId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&ulid::Ulid::from(self.0.get()))
    }
}
impl<'de> Deserialize<'de> for TaskId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_identifier(deserializer).map(Self)
    }
}
impl Serialize for CheckId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&ulid::Ulid::from(self.0.get()))
    }
}
impl<'de> Deserialize<'de> for CheckId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_identifier(deserializer).map(Self)
    }
}

pub(crate) fn deserialize_identifier<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<NonZeroU128, D::Error> {
    let value = String::deserialize(deserializer)?;
    let parsed = value
        .parse::<ulid::Ulid>()
        .map_err(serde::de::Error::custom)?;
    if parsed.to_string() != value {
        return Err(serde::de::Error::custom(
            "identifier must be a canonical ULID",
        ));
    }
    NonZeroU128::new(parsed.into())
        .ok_or_else(|| serde::de::Error::custom("identifier must be nonzero"))
}

/// A missing serde field uses Keep through #[serde(default)].
/// A present value, including null for Option<T>, becomes Set(value).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum FieldUpdate<T> {
    #[default]
    Keep,
    Set(T),
}
impl<'de, T: Deserialize<'de>> Deserialize<'de> for FieldUpdate<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::deserialize(deserializer).map(Self::Set)
    }
}

/// One acceptance item. Verification and supersession data in older rows is ignored.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CheckRecord {
    pub id: CheckId,
    pub kind: CheckKind,
    pub text: String,
    pub status: CheckStatus,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TaskSpecification {
    pub id: TaskId,
    pub revision: u64,
    pub title: String,
    pub description: String,
    pub task_type: String,
    pub priority: u8,
    pub schedule: Option<TaskSchedule>,
    #[serde(default)]
    pub checks: Vec<CheckRecord>,
}
impl TaskSpecification {
    /// Validate field shapes without doing I/O.
    pub fn validate(&self, original: &SnapshotContext) -> Result<(), TaskSpecError> {
        original.check().map_err(TaskSpecError::Request)?;
        if self.revision == 0 {
            return Err(TaskSpecError::InvalidInput("revision"));
        }
        if self.priority > 4 {
            return Err(TaskSpecError::InvalidInput("priority must be 0..=4"));
        }
        text(&self.title, "title")?;
        text(&self.task_type, "task_type")?;
        if self.description.trim() != self.description {
            return Err(TaskSpecError::InvalidInput(
                "description has surrounding blanks",
            ));
        }
        for check in &self.checks {
            text(&check.text, "acceptance item")?;
        }
        Ok(())
    }
    /// Current acceptance items, in order.
    pub fn acceptance(&self) -> impl Iterator<Item = &str> {
        self.checks
            .iter()
            .filter(|check| check.status != CheckStatus::Superseded)
            .map(|check| check.text.as_str())
    }
}
fn text(value: &str, field: &'static str) -> Result<(), TaskSpecError> {
    if value.is_empty() || value.trim() != value {
        Err(TaskSpecError::InvalidInput(field))
    } else {
        Ok(())
    }
}

#[derive(Debug)]
pub enum TaskSpecError {
    InvalidInput(&'static str),
    Request(io::Error),
}
impl fmt::Display for TaskSpecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(reason) => write!(f, "invalid Task input: {reason}"),
            Self::Request(error) => write!(f, "original request failed: {error}"),
        }
    }
}
impl Error for TaskSpecError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Request(error) => Some(error),
            Self::InvalidInput(_) => None,
        }
    }
}
