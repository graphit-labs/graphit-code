//! Small read and write routes the web UI needs beyond the module operations:
//! capabilities, status, Task writes, actor names and direct AST symbol reads.
use super::*;

/// What the UI may show. Areas whose feature is off are hidden rather than failing.
pub(super) fn capabilities(ui: &LocalUi, mode: &Mode) -> Value {
    let local = matches!(mode, Mode::Local { .. });
    let tasks = ui.source.task_server().ok();
    let semantic = tasks
        .as_ref()
        .and_then(|tasks| tasks.memory_model().ok().flatten())
        .is_some();
    json!({
        "mode": if local { "local" } else { "broker" },
        "features": {
            // Hub, Live and Ask are served only through a Broker account.
            "hub": !local,
            "live": !local,
            "ask": !local,
            "dream": local,
            "status": local,
            "task_write": local && tasks.is_some(),
            "memory_write": tasks.is_some(),
            "semantic_search": semantic,
        },
    })
}

/// Daemon facts and the configured local models with their last observed outcome.
pub(super) fn status(ui: &LocalUi, original: &RequestContext<'_>) -> Response {
    use graphit_daemon::model_service::ModelSettings;
    let config = match ui.configuration(original) {
        Ok(config) => config,
        Err(_) => return failure(StatusCode::SERVICE_UNAVAILABLE, "configuration_unavailable"),
    };
    let settings = match ModelSettings::read(&config) {
        Ok(settings) => settings,
        Err(_) => return failure(StatusCode::SERVICE_UNAVAILABLE, "configuration_unavailable"),
    };
    let observations = ui
        .source
        .task_server()
        .ok()
        .and_then(|tasks| tasks.memory_model().ok().flatten())
        .and_then(|resources| {
            resources
                .local
                .as_ref()
                .map(|local| local.client.observations())
        })
        .unwrap_or_default();
    let slots: Vec<Value> = settings
        .iter()
        .flat_map(|settings| &settings.slots)
        .map(|slot| {
            let runtime = serde_json::to_value(&slot.runtime).unwrap_or(Value::Null);
            json!({
                "slot": slot.name,
                "task": slot.selection.task,
                "model": slot.selection.id,
                "revision": slot.selection.revision,
                "backend": runtime.get("backend"),
                "observation": observations.get(&slot.name),
            })
        })
        .collect();
    let daemon = ui.source.daemon_status();
    Json(json!({
        "daemon": {
            "pid": daemon.pid,
            "state": daemon.state,
            "version": env!("GRAPHIT_COMPILED_BUILD_VERSION"),
        },
        "models": { "configured": settings.is_some(), "slots": slots },
    }))
    .into_response()
}

/// Task save and note bodies: `{selection, input}` as in `graphit_task_save`/`_note`.
/// The UI only changes existing records, so a save without `id` is refused.
pub(super) async fn task_write(
    ui: &LocalUi,
    operation: &str,
    bytes: &[u8],
    raw: &str,
    original: &RequestContext<'_>,
) -> Response {
    let Ok(arguments) = serde_json::from_slice::<crate::task_server::request::Arguments>(bytes)
    else {
        return failure(StatusCode::BAD_REQUEST, "invalid_arguments");
    };
    if arguments
        .input
        .as_ref()
        .and_then(|input| input.get("id"))
        .and_then(Value::as_str)
        .is_none()
    {
        return failure(StatusCode::BAD_REQUEST, "invalid_arguments");
    }
    let Ok(tasks) = ui.source.task_server() else {
        return failure(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
    };
    let transport = CancellationToken::new();
    let work = tasks.write_as_runtime(operation, arguments, raw, transport.clone());
    tokio::pin!(work);
    let result = tokio::select! {
        result = &mut work => result,
        // A write keeps running to its own outcome; the transport only stops waiting.
        () = original.snapshot().cancellation().cancelled() => { transport.cancel(); work.await },
    };
    result.into_response()
}

/// Every actor identifier the reply mentions, with a display name and whether it is a
/// person or an agent. Unknown identifiers get a stable short label.
pub(super) async fn with_actors(response: Response, ui: &LocalUi) -> Response {
    if response.status() != StatusCode::OK {
        return response;
    }
    let (parts, body) = response.into_parts();
    let limit = ui.source.0.policy.content.max_output_bytes;
    let bytes = match axum::body::to_bytes(body, limit).await {
        Ok(bytes) => bytes,
        Err(_) => return failure(StatusCode::INTERNAL_SERVER_ERROR, "response_limit"),
    };
    let Ok(mut value) = serde_json::from_slice::<Value>(&bytes) else {
        return Response::from_parts(parts, Body::from(bytes));
    };
    let known: Vec<_> = ui
        .source
        .issuer()
        .known_actors()
        .into_iter()
        .map(|(actor, known)| (actor.identifier(), known))
        .collect();
    annotate_actors(&mut value, &known);
    Json(value).into_response()
}

const ACTOR_FIELDS: [&str; 5] = ["owner", "actor", "created_by", "updated_by", "deleted_by"];

pub(super) fn annotate_actors(value: &mut Value, known: &[(ulid::Ulid, graphit_auth::KnownActor)]) {
    fn collect(value: &Value, found: &mut std::collections::BTreeSet<String>) {
        match value {
            Value::Object(map) => {
                for (key, item) in map {
                    match item {
                        Value::String(id) if ACTOR_FIELDS.contains(&key.as_str()) => {
                            if ulid::Ulid::from_string(id).is_ok() {
                                found.insert(id.clone());
                            }
                        }
                        _ => collect(item, found),
                    }
                }
            }
            Value::Array(items) => items.iter().for_each(|item| collect(item, found)),
            _ => {}
        }
    }
    let mut found = std::collections::BTreeSet::new();
    collect(value, &mut found);
    let Value::Object(map) = value else {
        return;
    };
    let actors: serde_json::Map<String, Value> = found
        .into_iter()
        .map(|id| {
            let named = known
                .iter()
                .find(|(actor, _)| actor.to_string() == id)
                .map(|(_, known)| known);
            let entry = match named {
                Some(graphit_auth::KnownActor::Runtime) => {
                    json!({"name": "Local agents", "kind": "agent"})
                }
                Some(graphit_auth::KnownActor::LocalProfile(username)) => {
                    json!({"name": username, "kind": "person"})
                }
                None => {
                    json!({"name": format!("Actor {}", &id[id.len() - 4..]), "kind": "unknown"})
                }
            };
            (id, entry)
        })
        .collect();
    map.insert("actors".into(), Value::Object(actors));
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GraphSelection {
    project_dir: String,
    project_version: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SymbolInput {
    selection: GraphSelection,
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
    selection: GraphSelection,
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

/// `POST /api/ast/symbol`: one symbol by its entity key (the direct link to a symbol).
pub(super) async fn symbol(
    ui: &LocalUi,
    bytes: &[u8],
    raw: &str,
    original: &RequestContext<'_>,
) -> Response {
    let Ok(input) = serde_json::from_slice::<SymbolInput>(bytes) else {
        return failure(StatusCode::BAD_REQUEST, "invalid_arguments");
    };
    if !valid_key(&input.entity_key) {
        return failure(StatusCode::BAD_REQUEST, "invalid_arguments");
    }
    let query = json!({
        "selection": {"project_dir": input.selection.project_dir, "project_version": input.selection.project_version},
        "query": {
            "query": format!("MATCH (n) WHERE n.entity_key = $key RETURN {ENTITY_COLUMNS} LIMIT 1"),
            "parameters": {"key": input.entity_key},
        },
    });
    match graph(ui, raw, "query", query, original).await {
        Ok(result) => match entities(&result).next() {
            Some(entity) => Json(json!({ "entity": entity })).into_response(),
            None => failure(StatusCode::NOT_FOUND, "symbol_not_found"),
        },
        Err(response) => response,
    }
}

/// `POST /api/ast/impact`: what reaches the symbol (or what it reaches) within N hops of
/// calls and references, nearest first.
pub(super) async fn impact(
    ui: &LocalUi,
    bytes: &[u8],
    raw: &str,
    original: &RequestContext<'_>,
) -> Response {
    let Ok(input) = serde_json::from_slice::<ImpactInput>(bytes) else {
        return failure(StatusCode::BAD_REQUEST, "invalid_arguments");
    };
    let depth = input.depth.unwrap_or(2);
    let limit = input.limit.unwrap_or(100);
    if !valid_key(&input.entity_key) || !(1..=3).contains(&depth) || !(1..=200).contains(&limit) {
        return failure(StatusCode::BAD_REQUEST, "invalid_arguments");
    }
    let selection = json!({"project_dir": input.selection.project_dir, "project_version": input.selection.project_version});
    // Projects whose languages produce no call graph have no such tables at all.
    let schema = match graph(ui, raw, "schema", json!({"selection": selection}), original).await {
        Ok(schema) => schema,
        Err(response) => return response,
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
        "selection": selection,
        "query": {
            "query": format!(
                "MATCH {pattern} WHERE a.entity_key = $key AND n.entity_key <> $key \
                 RETURN {ENTITY_COLUMNS}, min(length(r)) AS distance \
                 ORDER BY distance, n.path, n.start_line LIMIT {limit}"
            ),
            "parameters": {"key": input.entity_key},
        },
    });
    match graph(ui, raw, "query", query, original).await {
        Ok(result) => {
            let items: Vec<Value> = entities(&result).collect();
            Json(json!({"status": "available", "items": items})).into_response()
        }
        Err(response) => response,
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

/// One read on the project graph routes with the runtime credential.
async fn graph(
    ui: &LocalUi,
    raw: &str,
    operation: &str,
    body: Value,
    original: &RequestContext<'_>,
) -> Result<Value, Response> {
    let request = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/graphs/project/{operation}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-graphit-auth-origin", "runtime")
        .header(header::AUTHORIZATION, authorization(raw))
        .body(Body::from(body.to_string()))
        .expect("fixed native graph request");
    let deadline = original
        .snapshot()
        .required_deadline()
        .expect("finite local UI request");
    let response = tokio::select! {
        response = ui.source.graph_server().router().oneshot(request) => response.unwrap_or_else(|never| match never {}),
        () = original.snapshot().cancellation().cancelled() => return Err(failure(StatusCode::REQUEST_TIMEOUT, "request_cancelled_or_expired")),
        () = tokio::time::sleep_until(deadline.into()) => return Err(failure(StatusCode::REQUEST_TIMEOUT, "request_cancelled_or_expired")),
    };
    let status = response.status();
    if !status.is_success() {
        return Err(failure(
            if status.is_client_error() {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::SERVICE_UNAVAILABLE
            },
            "ast_unavailable",
        ));
    }
    let bytes = axum::body::to_bytes(
        response.into_body(),
        ui.source.0.policy.content.max_output_bytes,
    )
    .await
    .map_err(|_| failure(StatusCode::INTERNAL_SERVER_ERROR, "response_limit"))?;
    serde_json::from_slice(&bytes)
        .map_err(|_| failure(StatusCode::INTERNAL_SERVER_ERROR, "ast_unavailable"))
}
