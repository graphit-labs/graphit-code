//! MCP presentation. Agent surfaces deliver TOON text; the hidden admin mount delivers JSON.
//! Internal calls retain their typed result until delivery.
use graphit_core::structured_output::{self, Limits, OutputFormat};
use rmcp::{
    ErrorData,
    model::{CallToolResponse, CallToolResult, ContentBlock},
};
use serde_json::{Value, json};

/// Request header that selects JSON delivery of catalogue results (the CLI).
pub(crate) const JSON_HEADER: &str = "x-graphit-output";

pub(crate) fn typed(value: Value) -> CallToolResult {
    let mut result = CallToolResult::success(Vec::new());
    result.structured_content = Some(value);
    result
}

pub(crate) fn typed_error(value: Value) -> CallToolResult {
    let mut result = typed(value);
    result.is_error = Some(true);
    result
}

/// The one tool error shape: `isError: true` with `{error:{code,message}}`.
pub(crate) fn error(code: &str, message: impl Into<String>) -> CallToolResult {
    typed_error(json!({"error":{"code":code,"message":message.into()}}))
}

/// Normalize any handler failure body to `{error:{code,message}}`. A coded failure keeps its
/// other fields there too (a sync's `outcome` names the step that failed and what it did).
fn normalize_error(result: &mut CallToolResult) {
    if result.is_error != Some(true) {
        return;
    }
    let mut details = serde_json::Map::new();
    let (code, message) = match &result.structured_content {
        Some(value) => {
            let inner = value
                .get("error")
                .filter(|e| e.is_object())
                .unwrap_or(value);
            if let Some(fields) = inner.as_object().filter(|f| f.contains_key("code")) {
                details.extend(
                    fields
                        .iter()
                        .filter(|(key, _)| !matches!(key.as_str(), "status" | "code" | "message"))
                        .map(|(key, value)| (key.clone(), value.clone())),
                );
            }
            let code = inner
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("failed")
                .to_owned();
            // Keep a failure's own details when it has no message.
            let message = inner
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    if inner.get("code").is_some() {
                        code.replace('_', " ")
                    } else {
                        value.to_string()
                    }
                });
            (code, message)
        }
        None => {
            let message = result
                .content
                .iter()
                .filter_map(|block| block.as_text().map(|text| text.text.as_str()))
                .collect::<Vec<_>>()
                .join("\n");
            ("failed".to_owned(), message)
        }
    };
    details.insert("code".into(), code.into());
    details.insert("message".into(), message.into());
    result.content.clear();
    result.structured_content = Some(json!({ "error": details }));
}

/// Agent delivery: errors normalized, structured values encoded as TOON text only.
pub(crate) fn toon(
    mut result: CallToolResult,
    max_bytes: usize,
) -> Result<CallToolResult, ErrorData> {
    normalize_error(&mut result);
    encode(result, OutputFormat::Toon, max_bytes)
}

/// Agent delivery for a whole response.
pub(crate) fn toon_response(
    response: CallToolResponse,
    max_bytes: usize,
) -> Result<CallToolResponse, ErrorData> {
    match response {
        CallToolResponse::Complete(result) => toon(result, max_bytes).map(Into::into),
        other => Ok(other),
    }
}

/// CLI delivery: errors normalized, JSON text plus the structured value.
pub(crate) fn json_response(
    response: CallToolResponse,
    max_bytes: usize,
) -> Result<CallToolResponse, ErrorData> {
    match response {
        CallToolResponse::Complete(mut result) => {
            normalize_error(&mut result);
            encode(result, OutputFormat::Json, max_bytes).map(Into::into)
        }
        other => Ok(other),
    }
}

fn encode(
    mut result: CallToolResult,
    format: OutputFormat,
    max_bytes: usize,
) -> Result<CallToolResult, ErrorData> {
    let Some(value) = result.structured_content.as_ref() else {
        return Ok(result);
    };
    let document = match structured_output::encode(
        value,
        format,
        Limits {
            max_depth: 64,
            max_nodes: max_bytes,
            max_input_bytes: max_bytes,
            max_output_bytes: max_bytes,
        },
    ) {
        Ok(document) => document,
        Err(structured_output::OutputError::InvalidLimits) => {
            return Err(ErrorData::internal_error("Invalid MCP output policy", None));
        }
        Err(error) => {
            // Formatting happens after execution, including confirmed writes. A delivery
            // failure is a tool error, not proof that the operation was rolled back.
            let outcome = if result.is_error == Some(true) {
                "tool_error"
            } else {
                "completed"
            };
            let reason = match error {
                structured_output::OutputError::InputBytes
                | structured_output::OutputError::OutputBytes => "response_limit",
                _ => "response_encoding_failed",
            };
            let diagnostic = format!("{outcome}; {reason}");
            if diagnostic.len() > max_bytes {
                return Err(ErrorData::internal_error(
                    "MCP output policy cannot fit the delivery diagnostic after tool execution",
                    None,
                ));
            }
            result.content = vec![ContentBlock::text(diagnostic)];
            result.structured_content = None;
            result.is_error = Some(true);
            return Ok(result);
        }
    };
    result.content = vec![ContentBlock::text(document.into_string())];
    if format == OutputFormat::Toon {
        result.structured_content = None;
    }
    Ok(result)
}

/// The JSON value of a delivered result: structured content, else its decoded TOON text.
#[cfg(all(test, target_os = "linux"))]
pub(crate) fn value(result: &CallToolResult) -> Value {
    if let Some(value) = &result.structured_content {
        return value.clone();
    }
    let text = &result.content[0].as_text().expect("text result").text;
    structured_output::decode_toon(text).unwrap_or_else(|_| Value::String(text.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toon_only_and_one_error_shape() {
        let value =
            json!({"rows":[{"id":"á\\\"\n", "v":null},{"id":"二", "v":-0.0}], "cursor":"next"});
        let result = toon(typed(value), 65536).unwrap();
        assert_eq!(result.content.len(), 1);
        assert!(result.structured_content.is_none());
        let raw = CallToolResult::success(vec![ContentBlock::text("fn á() {}\n")]);
        assert_eq!(toon(raw.clone(), 65536).unwrap(), raw);
        for failure in [
            typed_error(json!({"code":"denied"})),
            typed_error(json!({"status":"error","code":"denied"})),
            error("denied", "denied"),
        ] {
            let result = toon(failure, 65536).unwrap();
            assert_eq!(result.is_error, Some(true));
            let text = &result.content[0].as_text().unwrap().text;
            assert!(text.contains("code: denied"), "{text}");
        }
        let failed = typed_error(json!({"status":"error","code":"artifact_not_found",
            "outcome":{"failed_step":"native"}}));
        let failed = json_response(failed.into(), 65536).unwrap();
        let CallToolResponse::Complete(failed) = failed else {
            unreachable!()
        };
        assert_eq!(
            failed.structured_content.unwrap(),
            json!({"error":{"code":"artifact_not_found","message":"artifact not found",
                "outcome":{"failed_step":"native"}}})
        );
    }

    #[test]
    fn formatting_limit_is_a_delivery_error_after_execution() {
        let value = json!({"rows":[[1,2],[3,4],[5,6]]});
        let bound = serde_json::to_vec(&value).unwrap().len();
        let result = toon(typed(value), bound).unwrap();
        assert_eq!(result.is_error, Some(true));
        assert_eq!(
            result.content[0].as_text().unwrap().text,
            "completed; response_limit"
        );
    }
}
