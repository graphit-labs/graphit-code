//! Web Memory writes: lean inputs, `{id, revision}` results. Last write wins.
use super::{Class, Query, limits};
use crate::task_server::{TaskPolicy, browser::codec, request::Arguments};
use graphit_auth::Principal;
use graphit_core::file_io::SnapshotContext;
use graphit_hub::native::ContentLimits;
use graphit_records::{
    memory_attributes::{MemoryAttributes, MemoryClass},
    memory_store::{
        AuthoredReference, CreateMemory, Memory, MemoryId, MemoryReference, MemoryStoreError,
        MemoryStoreWriteLimits, NativeMemoryStore, UpdateMemory, resolve_authored_references,
    },
    user_memory_store::NativeUserMemoryStore,
};
use serde::{Deserialize, Serialize};
use std::{num::NonZeroUsize, sync::Arc};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Create {
    title: String,
    body: String,
    #[serde(default)]
    classification: Option<Class>,
    #[serde(default)]
    mandatory: bool,
    #[serde(default)]
    important: bool,
    #[serde(default)]
    tags: Vec<String>,
    references: Option<Vec<AuthoredReference>>,
}
impl Create {
    fn into_native(self, writer: Writer<'_>) -> Result<CreateMemory, MemoryStoreError> {
        let input = self;
        Ok(CreateMemory {
            title: input.title,
            body: input.body,
            attributes: MemoryAttributes {
                classification: input
                    .classification
                    .map_or(MemoryClass::Fact, Class::native),
                mandatory: input.mandatory,
                important: input.important,
            },
            tags: input.tags,
            references: writer.resolve(input.references)?,
        })
    }
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Update {
    id: MemoryId,
    title: Option<String>,
    body: Option<String>,
    classification: Option<Class>,
    mandatory: Option<bool>,
    important: Option<bool>,
    tags: Option<Vec<String>>,
    references: Option<Vec<AuthoredReference>>,
}
impl Update {
    fn into_native(self, writer: Writer<'_>) -> Result<(MemoryId, UpdateMemory), MemoryStoreError> {
        Ok((
            self.id,
            UpdateMemory {
                annotation: None,
                extension: None,
                title: self.title,
                body: self.body,
                classification: self.classification.map(Class::native),
                mandatory: self.mandatory,
                important: self.important,
                tags: self.tags,
                references: writer.resolve(self.references)?,
            },
        ))
    }
}
/// The writer whose own scope resolves authored references without `target.scope`.
#[derive(Clone, Copy)]
struct Writer<'a> {
    original: &'a SnapshotContext,
    admission: &'a Principal,
    user: bool,
}
impl Writer<'_> {
    fn resolve(
        self,
        references: Option<Vec<AuthoredReference>>,
    ) -> Result<Option<Vec<MemoryReference>>, MemoryStoreError> {
        references
            .map(|refs| {
                resolve_authored_references(self.original, self.admission, self.user, &refs)
            })
            .transpose()
    }
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Delete {
    id: MemoryId,
}
#[derive(Deserialize, Serialize)]
pub(crate) enum Input {
    Create(Create),
    Update(Update),
    Delete(Delete),
}
pub(crate) fn parse_project(
    bytes: &[u8],
    limits: ContentLimits,
    operation: &str,
) -> Result<Arguments, &'static str> {
    let (selection, input) = match operation {
        "memory_create" => {
            let body: codec::Body<Create> = codec::parse_body(bytes, limits)?;
            (body.selection, Input::Create(body.input))
        }
        "memory_update" => {
            let body: codec::Body<Update> = codec::parse_body(bytes, limits)?;
            (body.selection, Input::Update(body.input))
        }
        "memory_delete" => {
            let body: codec::Body<Delete> = codec::parse_body(bytes, limits)?;
            (body.selection, Input::Delete(body.input))
        }
        _ => return Err("invalid_arguments"),
    };
    codec::arguments(selection, Query::Mutation(Box::new(input)))
}
pub(crate) fn parse_user(
    bytes: &[u8],
    limits: ContentLimits,
    operation: &str,
) -> Result<Arguments, &'static str> {
    use crate::foreground_user_memory::Input as Body;
    let input = match operation {
        "user_memory_create" => Input::Create(codec::decode::<Body<Create>>(bytes, limits)?.input),
        "user_memory_update" => Input::Update(codec::decode::<Body<Update>>(bytes, limits)?.input),
        "user_memory_delete" => Input::Delete(codec::decode::<Body<Delete>>(bytes, limits)?.input),
        _ => return Err("invalid_arguments"),
    };
    Ok(Arguments {
        selection: Default::default(),
        input: Some(
            serde_json::to_value(Query::Mutation(Box::new(input)))
                .map_err(|_| "invalid_arguments")?,
        ),
    })
}
pub(crate) fn write_limits(
    policy: &TaskPolicy,
) -> Result<MemoryStoreWriteLimits, MemoryStoreError> {
    let positive = |n| NonZeroUsize::new(n).ok_or(MemoryStoreError::Invalid("Memory write policy"));
    Ok(MemoryStoreWriteLimits {
        read: limits(policy)?,
        max_input_bytes: positive(policy.content.max_input_bytes)?,
        max_row_bytes: positive(policy.content.max_output_bytes)?,
    })
}
/// The written record's identity. A write that committed is reported as done.
#[derive(Debug, Serialize)]
pub(crate) struct Output {
    id: MemoryId,
    revision: u64,
}
impl From<Memory> for Output {
    fn from(memory: Memory) -> Self {
        Self {
            id: memory.id,
            revision: memory.revision,
        }
    }
}
pub(crate) async fn project(
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    policy: &TaskPolicy,
    input: Input,
) -> Result<Output, MemoryStoreError> {
    let limits = write_limits(policy)?;
    let writer = Writer {
        original,
        admission,
        user: false,
    };
    match input {
        Input::Create(input) => {
            NativeMemoryStore::create(original, admission, input.into_native(writer)?, limits).await
        }
        Input::Update(input) => {
            let (id, input) = input.into_native(writer)?;
            NativeMemoryStore::update(original, admission, id, input, limits).await
        }
        Input::Delete(input) => {
            NativeMemoryStore::delete(original, admission, input.id, limits).await
        }
    }
    .map(Output::from)
}
pub(crate) async fn user(
    original: &Arc<SnapshotContext>,
    admission: &Principal,
    policy: &TaskPolicy,
    input: Input,
) -> Result<Output, MemoryStoreError> {
    let limits = write_limits(policy)?;
    let writer = Writer {
        original,
        admission,
        user: true,
    };
    match input {
        Input::Create(input) => {
            let input = input.into_native(writer)?;
            NativeUserMemoryStore::create(original, admission, input, limits).await
        }
        Input::Update(input) => {
            let (id, input) = input.into_native(writer)?;
            NativeUserMemoryStore::update(original, admission, id, input, limits).await
        }
        Input::Delete(input) => {
            NativeUserMemoryStore::delete(original, admission, input.id, limits).await
        }
    }
    .map(Output::from)
}

/// Stable machine code and human message for one Memory store failure.
pub(crate) fn error_code(error: &MemoryStoreError) -> &'static str {
    match error {
        MemoryStoreError::Auth(_) => "authentication_or_permission_denied",
        MemoryStoreError::Request(_) => "request_cancelled_or_expired",
        MemoryStoreError::NotFound => "memory_not_found",
        MemoryStoreError::Invalid(_) | MemoryStoreError::Limit(_) => "invalid_arguments",
        MemoryStoreError::Json(e)
            if e.io_error_kind() == Some(std::io::ErrorKind::FileTooLarge) =>
        {
            "response_limit"
        }
        MemoryStoreError::Confirmed { cause, .. }
        | MemoryStoreError::UserConfirmed { cause, .. }
        | MemoryStoreError::IndexConfirmed { cause, .. }
        | MemoryStoreError::UserIndexConfirmed { cause, .. } => error_code(cause),
        MemoryStoreError::Commit(_) => "publication_uncertain",
        _ => "memory_store_failure",
    }
}
pub(crate) fn error_message(error: &MemoryStoreError) -> String {
    match error {
        MemoryStoreError::Invalid(reason) | MemoryStoreError::Limit(reason) => (*reason).into(),
        MemoryStoreError::NotFound => "Memory not found".into(),
        MemoryStoreError::Confirmed { cause, .. }
        | MemoryStoreError::UserConfirmed { cause, .. }
        | MemoryStoreError::IndexConfirmed { cause, .. }
        | MemoryStoreError::UserIndexConfirmed { cause, .. } => error_message(cause),
        other => error_code(other).replace('_', " "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn content() -> ContentLimits {
        ContentLimits {
            max_input_bytes: 8192,
            max_output_bytes: 8192,
            max_depth: 1,
            max_nodes: 1,
            max_scalar_bytes: 8192,
            max_collection_entries: 64,
        }
    }
    #[test]
    fn mutation_decoder_takes_lean_inputs_and_rejects_control_fields() {
        let body = br#"{"input":{"id":"01ARZ3NDEKTSV4RRFFQ69G5FAV"}}"#;
        let parsed = parse_user(body, content(), "user_memory_delete").unwrap();
        let query: Query = serde_json::from_value(parsed.input.unwrap()).unwrap();
        let Query::Mutation(input) = query else {
            panic!("mutation expected")
        };
        assert!(matches!(*input, Input::Delete(_)));
        for invalid in [
            br#"{"input":{"id":"01ARZ3NDEKTSV4RRFFQ69G5FAV","expected_revision":1}}"#.as_slice(),
            br#"{"input":{"id":"01ARZ3NDEKTSV4RRFFQ69G5FAV","idempotency_key":"x"}}"#,
            br#"{"input":{"id":"01ARZ3NDEKTSV4RRFFQ69G5FAV","reason":"r"}}"#,
            br#"{"selection":{},"input":{"id":"01ARZ3NDEKTSV4RRFFQ69G5FAV"}}"#,
        ] {
            assert!(parse_user(invalid, content(), "user_memory_delete").is_err());
        }
        let create = br#"{"input":{"title":"T","body":"B","references":null}}"#;
        assert!(parse_user(create, content(), "user_memory_create").is_ok());
    }
    #[test]
    fn output_is_id_and_revision_only() {
        let output = Output {
            id: "01ARZ3NDEKTSV4RRFFQ69G5FAV".parse().unwrap(),
            revision: 3,
        };
        let value = serde_json::to_value(&output).unwrap();
        assert_eq!(
            value,
            serde_json::json!({"id":"01ARZ3NDEKTSV4RRFFQ69G5FAV","revision":3})
        );
        assert_eq!(
            error_message(&MemoryStoreError::Invalid("blank title")),
            "blank title"
        );
    }
}
