//! Direct symbol reads for the web UI: one symbol by key, and what reaches it (or what it
//! reaches) within N hops of calls and references. Both are one reach on the selected graph,
//! answered from memory; the caller supplies how to run it (local runtime key or Broker web
//! session), so both modes share the shapes.
use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::future::Future;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SymbolInput {
    selection: Value,
    entity_key: String,
    /// The symbol's label from search results; narrows the lookup to its table.
    kind: Option<String>,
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
    kind: Option<String>,
    #[serde(default)]
    direction: Direction,
    /// Hops to follow, 1 to 3 (default 2).
    depth: Option<u8>,
    /// Rows to return, at most 200 (default 100).
    limit: Option<u16>,
}

pub(crate) fn failure(status: StatusCode, code: &'static str) -> Response {
    (status, Json(json!({"error":{"code":code}}))).into_response()
}

/// The reach body for the graph routes: `{selection, reach}`.
fn reach(
    selection: Value,
    key: &str,
    kind: Option<&str>,
    direction: Direction,
    depth: u8,
    limit: u16,
) -> Value {
    json!({
        "selection": selection,
        "reach": {
            "anchor_label": kind,
            "anchor_key": key,
            "relationships": crate::agent_catalog::REACH_RELATIONSHIPS,
            "direction": match direction {
                Direction::Incoming => "incoming",
                Direction::Outgoing => "outgoing",
            },
            "depth": depth,
            "limit": limit,
            "properties": crate::agent_catalog::REACH_PROPERTIES,
        },
    })
}

/// A missing key is a symbol that is gone, not a failed read.
fn not_found(response: Response) -> Response {
    if response.status() == StatusCode::NOT_FOUND {
        failure(StatusCode::NOT_FOUND, "symbol_not_found")
    } else {
        response
    }
}

/// `POST /api/ast/symbol` `{selection, entity_key, kind?}` → `{entity}`, or 404
/// `symbol_not_found`.
pub(crate) async fn symbol<F, Fut>(bytes: &[u8], run: F) -> Response
where
    F: Fn(Value) -> Fut,
    Fut: Future<Output = Result<Value, Box<Response>>>,
{
    let Ok(input) = serde_json::from_slice::<SymbolInput>(bytes) else {
        return failure(StatusCode::BAD_REQUEST, "invalid_arguments");
    };
    if !valid_key(&input.entity_key) || input.kind.as_deref().is_some_and(|kind| !valid_key(kind)) {
        return failure(StatusCode::BAD_REQUEST, "invalid_arguments");
    }
    let body = reach(
        input.selection,
        &input.entity_key,
        input.kind.as_deref(),
        Direction::Incoming,
        1,
        1,
    );
    match run(body).await {
        Ok(result) => match entity(&result["anchor"]) {
            Some(entity) => Json(json!({ "entity": entity })).into_response(),
            None => failure(StatusCode::NOT_FOUND, "symbol_not_found"),
        },
        Err(response) => not_found(*response),
    }
}

/// `POST /api/ast/impact` `{selection, entity_key, kind?, direction?, depth?, limit?}` →
/// `{status, items}`, nearest first. `no_relations` when the project has no call graph.
pub(crate) async fn impact<F, Fut>(bytes: &[u8], run: F) -> Response
where
    F: Fn(Value) -> Fut,
    Fut: Future<Output = Result<Value, Box<Response>>>,
{
    let Ok(input) = serde_json::from_slice::<ImpactInput>(bytes) else {
        return failure(StatusCode::BAD_REQUEST, "invalid_arguments");
    };
    let depth = input.depth.unwrap_or(2);
    let limit = input.limit.unwrap_or(100);
    if !valid_key(&input.entity_key)
        || input.kind.as_deref().is_some_and(|kind| !valid_key(kind))
        || !(1..=3).contains(&depth)
        || !(1..=200).contains(&limit)
    {
        return failure(StatusCode::BAD_REQUEST, "invalid_arguments");
    }
    let body = reach(
        input.selection,
        &input.entity_key,
        input.kind.as_deref(),
        input.direction,
        depth,
        limit,
    );
    match run(body).await {
        // Projects whose languages produce no call graph have no such relationships at all.
        Ok(result) if result["related"] == false => {
            Json(json!({"status": "no_relations", "items": []})).into_response()
        }
        Ok(result) => {
            let items: Vec<Value> = result["nodes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(entity)
                .collect();
            Json(json!({"status": "available", "items": items})).into_response()
        }
        Err(response) => not_found(*response),
    }
}

fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= 512 && !key.contains('\0')
}

/// A reached node (`{label, distance, properties}`) as the UI's entity.
fn entity(node: &Value) -> Option<Value> {
    let properties = &node["properties"];
    let text = |name: &str| properties[name].as_str().map(str::to_owned);
    let mut entity = json!({
        "kind": node["label"].as_str()?,
        "entity_key": text("entity_key")?,
        "name": text("name").unwrap_or_default(),
        "path": text("path").unwrap_or_default(),
        "start_line": properties["start_line"].as_i64(),
        "end_line": properties["end_line"].as_i64(),
        "language": text("lang"),
    });
    if let Some(distance) = node["distance"].as_u64().filter(|distance| *distance != 0) {
        entity["distance"] = distance.into();
    }
    Some(entity)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    async fn body(response: Response) -> (StatusCode, Value) {
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }
    fn node(name: &str, distance: u8) -> Value {
        json!({"label":"Function","distance":distance,"properties":{
            "entity_key":format!("k:{name}"),"name":name,"path":"tools/report.py",
            "start_line":13,"end_line":15,"lang":"python"}})
    }

    #[tokio::test]
    async fn symbol_reads_one_entity_by_key_or_says_it_is_gone() {
        let seen = Mutex::new(Vec::new());
        let input = json!({"selection":{"project_dir":"/p","project_version":"main"},"entity_key":"k:summary","kind":"Function"}).to_string();
        let (status, value) = body(
            symbol(input.as_bytes(), |query| {
                seen.lock().unwrap().push(query);
                async { Ok(json!({"anchor":node("summary", 0),"nodes":[],"truncated":false,"related":true})) }
            })
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            value["entity"],
            json!({"kind":"Function","entity_key":"k:summary","name":"summary","path":"tools/report.py","start_line":13,"end_line":15,"language":"python"})
        );
        let query = seen.lock().unwrap().pop().unwrap();
        assert_eq!(query["reach"]["anchor_key"], "k:summary");
        assert_eq!(query["reach"]["anchor_label"], "Function");
        assert_eq!(query["selection"]["project_version"], "main");

        let (status, value) = body(
            symbol(input.as_bytes(), |_| async {
                Err(Box::new(StatusCode::NOT_FOUND.into_response()))
            })
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(value["error"]["code"], "symbol_not_found");
        for bad in [
            json!({"selection":{},"entity_key":""}),
            json!({"entity_key":"k"}),
            json!({"selection":{},"entity_key":"k","kind":""}),
        ] {
            let response = symbol(bad.to_string().as_bytes(), |_| async { Ok(Value::Null) }).await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        }
    }

    #[tokio::test]
    async fn impact_reaches_nearest_first_and_reports_a_missing_call_graph() {
        let seen = Mutex::new(Vec::new());
        let input =
            json!({"selection":{},"entity_key":"k:summary","direction":"outgoing","depth":3})
                .to_string();
        let (status, value) = body(
            impact(input.as_bytes(), |query| {
                seen.lock().unwrap().push(query);
                async {
                    Ok(json!({"anchor":node("summary", 0),
                        "nodes":[node("load", 1), node("main", 2)],"truncated":false,"related":true}))
                }
            })
            .await,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(value["status"], "available");
        assert_eq!(value["items"][1]["name"], "main");
        assert_eq!(value["items"][1]["distance"], 2);
        let query = seen.lock().unwrap().pop().unwrap();
        assert_eq!(query["reach"]["direction"], "outgoing");
        assert_eq!(query["reach"]["depth"], 3);
        assert_eq!(
            query["reach"]["relationships"],
            json!(["CALLS", "REFERENCES"])
        );
        assert_eq!(query["reach"]["anchor_label"], Value::Null);

        let (_, value) = body(
            impact(input.as_bytes(), |_| async {
                Ok(json!({"anchor":node("summary", 0),"nodes":[],"truncated":false,"related":false}))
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
            let response = impact(bad.to_string().as_bytes(), |_| async { Ok(Value::Null) }).await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{bad}");
        }
    }
}
