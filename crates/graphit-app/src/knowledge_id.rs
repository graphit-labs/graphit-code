//! Pure Knowledge identity data shared by the authenticated MCP boundaries.
use graphit_data::knowledge_document_lifecycle::{
    KnowledgeSourceIdentity, KnowledgeSourceIdentityError,
};
use graphit_hub::native::ContentLimits;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{num::NonZeroUsize, path::Path};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    path: String,
}

pub(crate) fn calculate(input: Option<Value>, content: ContentLimits) -> Result<Value, Value> {
    let input = input.ok_or_else(|| json!({"code":"invalid_arguments"}))?;
    if serde_json::to_vec(&input).map_or(true, |bytes| bytes.len() > content.max_input_bytes) {
        return Err(json!({"code":"input_limit"}));
    }
    let input: Input =
        serde_json::from_value(input).map_err(|_| json!({"code":"invalid_arguments"}))?;
    let limit = NonZeroUsize::new(content.max_scalar_bytes)
        .ok_or_else(|| json!({"code":"invalid_identity_policy"}))?;
    let identity = KnowledgeSourceIdentity::from_relative_path(Path::new(&input.path), None, limit)
        .map_err(|cause| {
            let code = match cause {
                KnowledgeSourceIdentityError::InvalidRelativePath
                | KnowledgeSourceIdentityError::NonUnicodePath => "invalid_relative_path",
                KnowledgeSourceIdentityError::LimitExceeded(_) => "input_limit",
                _ => "identity_calculation_failed",
            };
            json!({"code":code})
        })?;
    Ok(json!({"id":identity.slug()}))
}
