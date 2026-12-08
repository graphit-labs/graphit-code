//! Answer refinement routes for local daemons, with the same paths and shapes as the Broker
//! ones: `POST /api/answers/refine` starts (or rejoins, by `turn_id`) a refinement and
//! `GET /api/answers/refine/{turn_id}/events` streams its progress.
use super::*;

pub(super) async fn route(
    ui: &LocalUi,
    request: Request,
    original: &RequestContext<'_>,
) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let query = request.uri().query().map(str::to_owned);
    let Some(caller) = runtime_caller(ui, &mut None, original) else {
        return failure(StatusCode::UNAUTHORIZED, "runtime_unavailable");
    };
    let Ok(tasks) = ui.source.task_server() else {
        return failure(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
    };
    let parts: Vec<&str> = path
        .trim_start_matches("/api/answers/refine")
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    match (method, parts.as_slice()) {
        (Method::POST, []) => {
            let Ok(bytes) = axum::body::to_bytes(
                request.into_body(),
                ui.source.0.policy.content.max_input_bytes,
            )
            .await
            else {
                return failure(StatusCode::PAYLOAD_TOO_LARGE, "invalid_arguments");
            };
            let Ok(arguments) =
                serde_json::from_slice::<crate::task_server::request::Arguments>(&bytes)
            else {
                return failure(StatusCode::BAD_REQUEST, "invalid_arguments");
            };
            match tasks.local_refine(arguments, &caller, None, original).await {
                Ok(job) => crate::answer_refine::accepted(&job),
                Err(error) => error.into_response(),
            }
        }
        (Method::GET, [turn_id, "events"]) => {
            let Some(after) = crate::answer_refine::after(query.as_deref()) else {
                return failure(StatusCode::BAD_REQUEST, "invalid_arguments");
            };
            let owner = caller.actor().identifier().to_string();
            let Some(job) = tasks.refine_job(&owner, turn_id) else {
                return failure(StatusCode::NOT_FOUND, "refine_not_found");
            };
            let stop = ui.source.0.stop.clone();
            crate::answer_refine::events(
                job,
                after,
                Box::pin(async move { stop.cancelled().await }),
            )
        }
        _ => failure(StatusCode::NOT_FOUND, "unknown_operation"),
    }
}
