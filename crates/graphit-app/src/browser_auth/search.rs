//! Cookie-authenticated `POST /api/search`: the unified search for the signed-in user. The body
//! is the `search` tool input; every leg is admitted by the Broker on its own, so a module the
//! user may not read is reported as skipped.
use super::*;
use crate::task_server::TaskServer;
use graphit_auth::broker::project_access::BrokerProjectAccess;

#[derive(Clone)]
struct Routes {
    sessions: BrowserAuth,
    tasks: TaskServer,
    backend: Arc<BrokerProjectAccess>,
    source: Option<crate::source_server::SourceServer>,
}
pub(super) fn router(
    sessions: BrowserAuth,
    tasks: TaskServer,
    backend: Arc<BrokerProjectAccess>,
    source: Option<crate::source_server::SourceServer>,
) -> Router {
    let maximum = tasks.browser_policy().0.max_input_bytes;
    Router::new()
        .route("/api/search", post(search))
        .layer(DefaultBodyLimit::max(maximum))
        .layer(axum::middleware::map_response(private_response_async))
        .with_state(Routes {
            sessions,
            tasks,
            backend,
            source,
        })
}

async fn search(
    State(routes): State<Routes>,
    jar: CookieJar,
    headers: HeaderMap,
    body: Result<
        Json<serde_json::Map<String, serde_json::Value>>,
        axum::extract::rejection::JsonRejection,
    >,
) -> Response {
    let failure = |status: StatusCode, code: &str| {
        (status, Json(json!({"error":{"code":code}}))).into_response()
    };
    let args = match body {
        Ok(Json(args)) => args,
        Err(error) if error.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            return failure(StatusCode::PAYLOAD_TOO_LARGE, "invalid_arguments");
        }
        Err(_) => return failure(StatusCode::BAD_REQUEST, "invalid_arguments"),
    };
    let Some(source) = routes.source.clone() else {
        return failure(StatusCode::SERVICE_UNAVAILABLE, "search_unavailable");
    };
    let cancellation = Cancellation::default();
    let _cancel_on_drop = CancelOnDrop(cancellation.clone());
    let (limits, timeout, stop) = routes.tasks.browser_policy();
    let Some(original) = Instant::now().checked_add(timeout).and_then(|deadline| {
        graphit_hub::policy::RequestContext::new(limits, &cancellation, deadline).ok()
    }) else {
        return Failure::Invalid.into_response();
    };
    let work = async {
        let (web, _, _) = super::answer::caller(
            &routes.sessions,
            &routes.tasks,
            jar,
            &headers,
            true,
            &original,
        )
        .await?;
        Ok::<_, Box<Response>>(
            match Box::pin(source.broker_search(args, &web, &routes.backend, &original)).await {
                Ok(value) => Json(value).into_response(),
                Err(value) => (StatusCode::BAD_REQUEST, Json(value)).into_response(),
            },
        )
    };
    tokio::select! {
        result = work => result.unwrap_or_else(|response| *response),
        () = routes.sessions.0.stop.cancelled() => Failure::Unavailable.into_response(),
        () = stop.cancelled() => Failure::Unavailable.into_response(),
    }
}

struct CancelOnDrop(Cancellation);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}
