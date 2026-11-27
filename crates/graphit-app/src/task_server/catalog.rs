use rmcp::model::Tool;
use serde_json::{Value, json};
use std::sync::OnceLock;

#[cfg(test)]
mod instruction_examples;

/// Native Task operations, also served at `/api/tasks/native/{operation}`.
/// Minimal adaptation for the lean wire; the agent catalogue owns tool design.
pub(crate) const OPERATIONS: &[(&str, &str, bool, &str)] = &[
    (
        "graphit_task_find",
        "find",
        false,
        "List or search tasks (default) or sessions; text switches to ranked search.",
    ),
    (
        "graphit_task_get",
        "get",
        false,
        "Read one task or session; optionally its recent history and comments.",
    ),
    (
        "graphit_task_session_heads",
        "session_heads",
        false,
        "Read session heads with task counts.",
    ),
    (
        "graphit_task_save",
        "save",
        true,
        "Create (kind, no id) or update (id) a task or session; absent fields are kept.",
    ),
    (
        "graphit_task_note",
        "note",
        true,
        "Record progress (default; overwrites) or add a task comment.",
    ),
];
pub(crate) fn tools() -> &'static [Tool] {
    static TOOLS: OnceLock<Vec<Tool>> = OnceLock::new();
    TOOLS.get_or_init(|| {
        OPERATIONS
            .iter()
            .map(|(name, operation, _, description)| {
                let mut properties = serde_json::Map::new();
                properties.insert("selection".into(), selection());
                let input = input_schema(operation);
                let required = if let Some(input) = input {
                    properties.insert("input".into(), input);
                    vec!["input"]
                } else {
                    vec![]
                };
                Tool::new(*name, *description, json!({
            "type":"object","properties":properties,"required":required,"additionalProperties":false
        }).as_object().expect("object schema").clone())
            })
            .collect()
    })
}
fn object(properties: Value, required: &[&str]) -> Value {
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}
fn text() -> Value {
    json!({"type":"string"})
}
fn id() -> Value {
    json!({"type":"string","pattern":"^[0-7][0-9A-HJKMNP-TV-Z]{25}$"})
}
fn positive() -> Value {
    json!({"type":"integer","minimum":1})
}
fn nullable(value: Value) -> Value {
    json!({"anyOf":[value,{"type":"null"}]})
}
fn array(value: Value) -> Value {
    json!({"type":"array","items":value})
}
pub(crate) fn selection() -> Value {
    object(
        json!({
            "project_id":nullable(id()),"project_version":nullable(text()),
            "project_dir":nullable(text())
        }),
        &[],
    )
}
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub(crate) fn search_input() -> Value {
    let filter = object(
        json!({"status":nullable(json!({"enum":["open","in_progress","completed","cancelled"]})),"session_id":nullable(id()),"flagged":nullable(json!({"type":"boolean"})),"blocked":nullable(json!({"type":"boolean"}))}),
        &[],
    );
    object(
        json!({"mode":{"enum":["fts","semantic","hybrid"],"default":"fts"},"text":text(),"filter":filter,"page_size":positive(),"top_k":positive(),
            "cursor":nullable(text())}),
        &["text", "filter", "page_size", "top_k"],
    )
}
fn schedule() -> Value {
    let day = nullable(json!({"type":"string","pattern":"^[0-9]{4}-[0-9]{2}-[0-9]{2}$"}));
    let mut schema = object(json!({"start_date":day,"end_date":day,"due_date":day}), &[]);
    schema["anyOf"] = json!([
        {"required":["start_date"],"properties":{"start_date":{"type":"string"}}},
        {"required":["end_date"],"properties":{"end_date":{"type":"string"}}},
        {"required":["due_date"],"properties":{"due_date":{"type":"string"}}}
    ]);
    schema
}
fn references() -> Value {
    array(object(
        json!({
            "target":object(json!({
                "type":text(),"id":text(),"scope":text(),"scope_id":text(),"context":text()
            }), &["type", "id"]),
            "relation":text(),"field":text()
        }),
        &["target", "relation"],
    ))
}
fn input_schema(operation: &str) -> Option<Value> {
    let status = || json!({"enum":["open","in_progress","completed","cancelled"]});
    Some(match operation {
        "session_heads" => return None,
        "find" => object(
            json!({
                "kind":{"enum":["task","session"]},"text":text(),"mode":{"enum":["fts","semantic","hybrid"]},
                "status":status(),"session_id":id(),"blocked":{"type":"boolean"},"flagged":{"type":"boolean"},
                "limit":positive(),"cursor":text()
            }),
            &[],
        ),
        "get" => object(
            json!({"id":id(),"history":{"type":"boolean"},"comments":{"type":"boolean"}}),
            &["id"],
        ),
        "save" => object(
            json!({
                "id":id(),"kind":{"enum":["task","session"]},"title":text(),"description":text(),"strategy":text(),
                "session_id":id(),"parent_id":nullable(id()),"depends_on":array(id()),"task_type":text(),
                "priority":{"type":"integer","minimum":0,"maximum":4},"schedule":nullable(schedule()),
                "acceptance":array(text()),"flagged":{"type":"boolean"},"commit":nullable(commit()),
                "status":status(),"references":references()
            }),
            &[],
        ),
        "note" => object(
            json!({
                "id":id(),"body":text(),"kind":{"enum":["progress","note","decision","problem","lesson","knowledge"]},
                "next_step":text(),"references":references()
            }),
            &["id", "body"],
        ),
        _ => unreachable!("catalogue contains only native operations"),
    })
}

fn commit() -> Value {
    json!({"type":"string","pattern":"^(?:[0-9a-f]{40}|[0-9a-f]{64})$","description":"Full lowercase Git object ID, as returned by git rev-parse HEAD."})
}
