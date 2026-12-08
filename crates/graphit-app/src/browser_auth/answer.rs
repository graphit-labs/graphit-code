//! Cookie-authenticated Answer refinement: `POST /api/answers/refine` starts (or rejoins, by
//! `turn_id`) a refinement as the signed-in user, with a fresh Broker decision per project
//! access, and `GET /api/answers/refine/{turn_id}/events` streams its progress until it ends,
//! the session ends or the service stops.
use super::*;
use crate::task_server::{TaskServer, request::Arguments};
use axum::extract::{Path, Query};
use graphit_auth::broker::project_access::BrokerProjectAccess;
use graphit_hub::policy::RequestContext;

#[derive(Clone)]
struct Routes {
    sessions: BrowserAuth,
    tasks: TaskServer,
    backend: Arc<BrokerProjectAccess>,
}
pub(super) fn router(
    sessions: BrowserAuth,
    tasks: TaskServer,
    backend: Arc<BrokerProjectAccess>,
) -> Router {
    let maximum = tasks.browser_policy().0.max_input_bytes;
    Router::new()
        .route("/api/answers/refine", post(refine))
        .route("/api/answers/refine/{turn_id}/events", get(events))
        .layer(DefaultBodyLimit::max(maximum))
        .layer(axum::middleware::map_response(private_response_async))
        .with_state(Routes {
            sessions,
            tasks,
            backend,
        })
}

/// The signed-in user of this request, under `readonly` origin rules.
pub(super) async fn caller(
    sessions: &BrowserAuth,
    tasks: &TaskServer,
    jar: CookieJar,
    headers: &HeaderMap,
    readonly: bool,
    original: &RequestContext<'_>,
) -> Result<(graphit_auth::Principal, Arc<Session>), Box<Response>> {
    let shared = &sessions.0;
    super::live::origin(shared, headers, readonly)
        .map_err(|error| Box::new(error.into_response()))?;
    let (id, entry) = match shared.session(&jar).await {
        Ok(value) => value,
        Err(error) => return Err(Box::new((shared.clear(jar, false), error).into_response())),
    };
    if entry.expires <= Instant::now() {
        return Err(Box::new(Failure::Unavailable.into_response()));
    }
    match shared
        .principal(&entry, tasks.issuer(), original.snapshot())
        .await
    {
        Ok(principal) => Ok((principal, entry)),
        Err(error) if session::invalidates(&error) => {
            shared.invalidate(&id, &entry).await;
            Err(Box::new((shared.clear(jar, false), error).into_response()))
        }
        Err(error) => Err(Box::new(error.into_response())),
    }
}

fn request<'a>(
    routes: &Routes,
    cancellation: &'a Cancellation,
) -> Result<RequestContext<'a>, Box<Response>> {
    let (limits, timeout, _) = routes.tasks.browser_policy();
    Instant::now()
        .checked_add(timeout)
        .and_then(|deadline| RequestContext::new(limits, cancellation, deadline).ok())
        .ok_or_else(|| Box::new(Failure::Invalid.into_response()))
}

async fn refine(
    State(routes): State<Routes>,
    jar: CookieJar,
    headers: HeaderMap,
    body: Result<Json<Arguments>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let arguments = match body {
        Ok(Json(arguments)) => arguments,
        Err(error) => {
            let status = if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                StatusCode::BAD_REQUEST
            };
            return (status, Json(json!({"error":{"code":"invalid_arguments"}}))).into_response();
        }
    };
    let cancellation = Cancellation::default();
    let _cancel_on_drop = CancelOnDrop(cancellation.clone());
    let original = match request(&routes, &cancellation) {
        Ok(original) => original,
        Err(response) => return *response,
    };
    let stop = routes.tasks.browser_policy().2;
    let work = async {
        let (web, _) = caller(
            &routes.sessions,
            &routes.tasks,
            jar,
            &headers,
            false,
            &original,
        )
        .await?;
        let job = routes
            .tasks
            .broker_refine(arguments, &web, &routes.backend, &original)
            .await
            .map_err(|error| Box::new(error.into_response()))?;
        Ok::<_, Box<Response>>(crate::answer_refine::accepted(&job))
    };
    tokio::select! {
        result = work => result.unwrap_or_else(|response| *response),
        () = routes.sessions.0.stop.cancelled() => Failure::Unavailable.into_response(),
        () = stop.cancelled() => Failure::Unavailable.into_response(),
    }
}

async fn events(
    State(routes): State<Routes>,
    Path(turn_id): Path<String>,
    jar: CookieJar,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let Some(after) = query
        .get("sequence")
        .map_or(Some(0), |sequence| sequence.parse().ok())
    else {
        return Failure::Invalid.into_response();
    };
    let cancellation = Cancellation::default();
    let _cancel_on_drop = CancelOnDrop(cancellation.clone());
    let original = match request(&routes, &cancellation) {
        Ok(original) => original,
        Err(response) => return *response,
    };
    let (web, entry) = match caller(
        &routes.sessions,
        &routes.tasks,
        jar,
        &headers,
        true,
        &original,
    )
    .await
    {
        Ok(value) => value,
        Err(response) => return *response,
    };
    let owner = web.actor().identifier().to_string();
    let Some(job) = routes.tasks.refine_job(&owner, &turn_id) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error":{"code":"refine_not_found"}})),
        )
            .into_response();
    };
    let session = entry.cancelled.clone();
    let expires = entry.expires;
    let stop = routes.tasks.browser_policy().2;
    let shared = routes.sessions.0.stop.clone();
    crate::answer_refine::events(
        job,
        after,
        Box::pin(async move {
            tokio::select! {
                () = session.cancelled() => {}
                () = tokio::time::sleep_until(expires.into()) => {}
                () = stop.cancelled() => {}
                () = shared.cancelled() => {}
            }
        }),
    )
}

struct CancelOnDrop(Cancellation);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}
