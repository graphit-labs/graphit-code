//! Small read and write routes the web UI needs beyond the module operations:
//! capabilities, status, Task writes, actor names and direct AST symbol reads
//! (shared with Broker mode in `crate::ast_symbol`).
use super::*;

/// What the UI may show. Areas whose feature is off are hidden rather than failing.
pub(super) fn capabilities(ui: &LocalUi, mode: &Mode) -> Value {
    let local = matches!(mode, Mode::Local { .. });
    let tasks = ui.source.task_server().ok();
    let semantic = tasks
        .as_ref()
        .and_then(|tasks| tasks.memory_model().ok().flatten())
        .is_some();
    // Live and Dream run the default agent; when it cannot, `agent` says why in words and
    // names the agents that can.
    let agent = ui.live.agent();
    // Answers need the record service and the module; refining one also runs the default agent.
    let answers = tasks.is_some()
        && ui
            .source
            .module_enabled(graphit_core::module_settings::Module::Answer);
    let answer_refine = answers && agent.available;
    json!({
        "mode": if local { "local" } else { "broker" },
        "agent": agent,
        "features": {
            // Hub is served only through a Broker account.
            "hub": !local,
            "live": agent.available,
            "dream": local,
            "status": local,
            "task_write": local && tasks.is_some(),
            "memory_write": tasks.is_some(),
            "semantic_search": semantic,
            "answers": answers,
            "answer_refine": answer_refine,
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
        "models": { "configured": settings.is_some(), "slots": slots, "download": daemon.local_models },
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

const ACTOR_FIELDS: [&str; 7] = [
    "owner",
    "actor",
    "created_by",
    "updated_by",
    "deleted_by",
    // Answer revisions, thread entries and shares.
    "by",
    "shared_by",
];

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

/// `POST /api/ast/symbol` and `/api/ast/impact`, run on the project graph with the runtime key.
pub(super) async fn symbol(
    ui: &LocalUi,
    bytes: &[u8],
    raw: &str,
    original: &RequestContext<'_>,
    impact: bool,
) -> Response {
    let run = |read, body| graph(ui, raw, read, body, original);
    if impact {
        crate::ast_symbol::impact(bytes, run).await
    } else {
        crate::ast_symbol::symbol(bytes, run).await
    }
}

/// One read on the project graph routes with the runtime credential.
async fn graph(
    ui: &LocalUi,
    raw: &str,
    read: crate::ast_symbol::GraphRead,
    body: Value,
    original: &RequestContext<'_>,
) -> Result<Value, Box<Response>> {
    let operation = match read {
        crate::ast_symbol::GraphRead::Query => "query",
        crate::ast_symbol::GraphRead::Schema => "schema",
    };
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
        () = original.snapshot().cancellation().cancelled() => return Err(Box::new(failure(StatusCode::REQUEST_TIMEOUT, "request_cancelled_or_expired"))),
        () = tokio::time::sleep_until(deadline.into()) => return Err(Box::new(failure(StatusCode::REQUEST_TIMEOUT, "request_cancelled_or_expired"))),
    };
    let status = response.status();
    if !status.is_success() {
        return Err(Box::new(failure(
            if status.is_client_error() {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::SERVICE_UNAVAILABLE
            },
            "ast_unavailable",
        )));
    }
    let bytes = axum::body::to_bytes(
        response.into_body(),
        ui.source.0.policy.content.max_output_bytes,
    )
    .await
    .map_err(|_| Box::new(failure(StatusCode::INTERNAL_SERVER_ERROR, "response_limit")))?;
    serde_json::from_slice(&bytes).map_err(|_| {
        Box::new(failure(
            StatusCode::INTERNAL_SERVER_ERROR,
            "ast_unavailable",
        ))
    })
}
