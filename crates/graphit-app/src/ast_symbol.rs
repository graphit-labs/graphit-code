//! Direct symbol reads for the web UI: one symbol by key, and what reaches it (or what it
//! reaches) within N hops of calls and references. Both are graph queries; the caller supplies
//! how to run one (local runtime key or Broker web session), so both modes share the shapes.
use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::future::Future;

/// The graph operations these reads use. A runner's error is the response to return as is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum GraphRead {
    Query,
    Schema,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SymbolInput {
    selection: Value,
    entity_key: String,
}
#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Direction {
    /// What reaches the symbol: callers and references, transitively.
    #[default]
    Incoming,
    /// What the symbol reaches.
    Outgoing,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImpactInput {
    selection: Value,
    entity_key: String,
    #[serde(default)]
    direction: Direction,
    /// Hops to follow, 1 to 3 (default 2).
    depth: Option<u8>,
    /// Rows to return, at most 200 (default 100).
    limit: Option<u16>,
}

/// The relationships that make up "reaches": calls and references.
const REACH: [&str; 2] = ["CALLS", "REFERENCES"];
const ENTITY_COLUMNS: &str =
    "label(n), n.entity_key, n.name, n.path, n.start_line, n.end_line, n.lang";

pub(crate) fn failure(status: StatusCode, code: &'static str) -> Response {
    (status, Json(json!({"error":{"code":code}}))).into_response()
}

/// `POST /api/ast/symbol` `{selection, entity_key}` → `{entity}`, or 404 `symbol_not_found`.
pub(crate) async fn symbol<F, Fut>(bytes: &[u8], run: F) -> Response
where
    F: Fn(GraphRead, Value) -> Fut,
    Fut: Future<Output = Result<Value, Box<Response>>>,
{
    let Ok(input) = serde_json::from_slice::<SymbolInput>(bytes) else {
        return failure(StatusCode::BAD_REQUEST, "invalid_arguments");
    };
    if !valid_key(&input.entity_key) {
        return failure(StatusCode::BAD_REQUEST, "invalid_arguments");
    }
    let query = json!({
        "selection": input.selection,
        "query": {
            "query": format!("MATCH (n) WHERE n.entity_key = $key RETURN {ENTITY_COLUMNS} LIMIT 1"),
            "parameters": {"key": input.entity_key},
        },
    });
    match run(GraphRead::Query, query).await {
        Ok(result) => match entities(&result).next() {
            Some(entity) => Json(json!({ "entity": entity })).into_response(),
            None => failure(StatusCode::NOT_FOUND, "symbol_not_found"),
        },
        Err(response) => *response,
    }
}

/// `POST /api/ast/impact` `{selection, entity_key, direction?, depth?, limit?}` →
/// `{status, items}`, nearest first. `no_relations` when the project has no call graph.
pub(crate) async fn impact<F, Fut>(bytes: &[u8], run: F) -> Response
where
    F: Fn(GraphRead, Value) -> Fut,
    Fut: Future<Output = Result<Value, Box<Response>>>,
{
    let Ok(input) = serde_json::from_slice::<ImpactInput>(bytes) else {
        return failure(StatusCode::BAD_REQUEST, "invalid_arguments");
    };
    let depth = input.depth.unwrap_or(2);
    let limit = input.limit.unwrap_or(100);
    if !valid_key(&input.entity_key) || !(1..=3).contains(&depth) || !(1..=200).contains(&limit) {
        return failure(StatusCode::BAD_REQUEST, "invalid_arguments");
    }
    // Projects whose languages produce no call graph have no such tables at all.
    let schema = match run(GraphRead::Schema, json!({"selection": input.selection})).await {
        Ok(schema) => schema,
        Err(response) => return *response,
    };
    let present: Vec<&str> = REACH
        .into_iter()
        .filter(|kind| {
            schema["relationships"]
                .as_array()
                .is_some_and(|rels| rels.iter().any(|rel| rel["kind"] == *kind))
        })
        .collect();
    if present.is_empty() {
        return Json(json!({"status": "no_relations", "items": []})).into_response();
    }
    let path = format!("[r:{}*1..{depth}]", present.join("|"));
    let pattern = match input.direction {
        Direction::Incoming => format!("(n)-{path}->(a)"),
        Direction::Outgoing => format!("(a)-{path}->(n)"),
    };
    let query = json!({
        "selection": input.selection,
        "query": {
            "query": format!(
                "MATCH {pattern} WHERE a.entity_key = $key AND n.entity_key <> $key \
                 RETURN {ENTITY_COLUMNS}, min(length(r)) AS distance \
                 ORDER BY distance, n.path, n.start_line LIMIT {limit}"
            ),
            "parameters": {"key": input.entity_key},
        },
    });
    match run(GraphRead::Query, query).await {
        Ok(result) => {
            let items: Vec<Value> = entities(&result).collect();
            Json(json!({"status": "available", "items": items})).into_response()
        }
        Err(response) => *response,
    }
}

fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= 512 && !key.contains('\0')
}

/// Graph query rows (`label, key, name, path, start, end, lang[, distance]`) as entities.
fn entities(result: &Value) -> impl Iterator<Item = Value> + '_ {
    let text = |cell: &Value| cell.get("value").and_then(Value::as_str).map(str::to_owned);
    let number = |cell: &Value| {
        cell.get("value")
            .and_then(|value| match value {
                Value::String(text) => text.parse::<i64>().ok(),
                Value::Number(number) => number.as_i64(),
                _ => None,
            })
            .map(Value::from)
            .unwrap_or(Value::Null)
    };
    result["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(move |row| {
            let row = row.as_array()?;
            let mut entity = json!({
                "kind": text(row.first()?)?,
                "entity_key": text(row.get(1)?)?,
                "name": text(row.get(2)?).unwrap_or_default(),
                "path": text(row.get(3)?).unwrap_or_default(),
                "start_line": number(row.get(4)?),
                "end_line": number(row.get(5)?),
                "language": text(row.get(6)?),
            });
            if let Some(distance) = row.get(7) {
                entity["distance"] = number(distance);
            }
            Some(entity)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn cell(kind: &str, value: &str) -> Value {
        json!({"type": kind, "value": value})
    }
    async fn body(response: Response) -> (StatusCode, Value) {
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }
    fn row(name: &str, distance: Option<&str>) -> Value {
        let mut row = vec![
            cell("STRING", "Function"),
            cell("STRING", &format!("k:{name}")),
            cell("STRING", name),
            cell("STRING", "tools/report.py"),
            cell("INT64", "13"),
            cell("INT64", "15"),
            cell("STRING", "python"),
        ];
        if let Some(distance) = distance {
            row.push(cell("INT64", distance));
        }
        Value::Array(row)
    }

    #[tokio::test]
    async fn symbol_reads_one_entity_by_key_or_says_it_is_gone() {
        let seen = Mutex::new(Vec::new());
        let input = json!({"selection":{"project_dir":"/p","project_version":"main"},"entity_key":"k:summary"}).to_string();
        let (status, value) = body(
            symbol(input.as_bytes(), |read, query| {
                seen.lock().unwrap().push((read, query));
                async { Ok(json!({"columns":[],"rows":[row("summary", None)]})) }
            })
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            value["entity"],
            json!({"kind":"Function","entity_key":"k:summary","name":"summary","path":"tools/report.py","start_line":13,"end_line":15,"language":"python"})
        );
        let (read, query) = seen.lock().unwrap().pop().unwrap();
        assert_eq!(read, GraphRead::Query);
        assert_eq!(query["query"]["parameters"]["key"], "k:summary");
        assert_eq!(query["selection"]["project_version"], "main");

        let (status, value) = body(
            symbol(input.as_bytes(), |_, _| async {
                Ok(json!({"columns":[],"rows":[]}))
            })
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(value["error"]["code"], "symbol_not_found");
        for bad in [
            json!({"selection":{},"entity_key":""}),
            json!({"entity_key":"k"}),
        ] {
            let response =
                symbol(bad.to_string().as_bytes(), |_, _| async { Ok(Value::Null) }).await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        }
    }

    #[tokio::test]
    async fn impact_follows_present_relationships_and_reports_a_missing_call_graph() {
        let queries = Mutex::new(Vec::new());
        let input =
            json!({"selection":{},"entity_key":"k:summary","direction":"outgoing","depth":3})
                .to_string();
        let (status, value) = body(
            impact(input.as_bytes(), |read, query| {
                queries
                    .lock()
                    .unwrap()
                    .push(query["query"]["query"].clone());
                async move {
                    Ok(match read {
                        GraphRead::Schema => {
                            json!({"relationships":[{"kind":"CALLS"},{"kind":"CONTAINS"}]})
                        }
                        GraphRead::Query => {
                            json!({"rows":[row("load", Some("1")), row("main", Some("2"))]})
                        }
                    })
                }
            })
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(value["status"], "available");
        assert_eq!(value["items"][1]["name"], "main");
        assert_eq!(value["items"][1]["distance"], 2);
        let query = queries.lock().unwrap()[1].as_str().unwrap().to_owned();
        assert!(query.contains("(a)-[r:CALLS*1..3]->(n)"), "{query}");

        let (_, value) = body(
            impact(input.as_bytes(), |_, _| async {
                Ok(json!({"relationships":[{"kind":"CONTAINS"}]}))
            })
            .await,
        )
        .await;
        assert_eq!(value, json!({"status":"no_relations","items":[]}));
        for bad in [
            json!({"selection":{},"entity_key":"k","depth":0}),
            json!({"selection":{},"entity_key":"k","depth":4}),
            json!({"selection":{},"entity_key":"k","limit":500}),
            json!({"selection":{},"entity_key":"k","direction":"sideways"}),
        ] {
            let response =
                impact(bad.to_string().as_bytes(), |_, _| async { Ok(Value::Null) }).await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{bad}");
        }
    }
}
