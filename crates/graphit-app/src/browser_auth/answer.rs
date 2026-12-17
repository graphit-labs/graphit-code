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

/// The signed-in user of this request, under `readonly` origin rules, with the Web session's
/// id and entry.
pub(super) async fn caller(
    sessions: &BrowserAuth,
    tasks: &TaskServer,
    jar: CookieJar,
    headers: &HeaderMap,
    readonly: bool,
    original: &RequestContext<'_>,
) -> Result<(graphit_auth::Principal, String, Arc<Session>), Box<Response>> {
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
        Ok(principal) => Ok((principal, id, entry)),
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
        let (web, web_session, entry) = caller(
            &routes.sessions,
            &routes.tasks,
            jar,
            &headers,
            false,
            &original,
        )
        .await?;
        // With Web Live mounted, the agent reads through the user's own tools.
        let tools = routes.sessions.0.tools.get().map(|ingress| {
            let bridge = RefineTools {
                ingress: ingress.clone(),
                sessions: routes.sessions.clone(),
                tasks: routes.tasks.clone(),
                backend: Arc::clone(&routes.backend),
                web_session,
                entry,
                principal: web.clone(),
            };
            Box::new(move |project| {
                Box::new(RefinementTools { bridge, project })
                    as Box<dyn crate::answer_refine::ToolBridge>
            }) as crate::task_server::RefineTools
        });
        let job = routes
            .tasks
            .broker_refine(arguments, &web, &routes.backend, tools, &original)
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
    let (web, _, entry) = match caller(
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

/// What an Answer refinement needs to serve the signed-in user's read tools.
struct RefineTools {
    ingress: super::live_mcp::ToolIngress,
    sessions: BrowserAuth,
    tasks: TaskServer,
    backend: Arc<BrokerProjectAccess>,
    web_session: String,
    entry: Arc<Session>,
    principal: graphit_auth::Principal,
}
/// One refinement's tools: `project`'s Knowledge and the user's Answers.
struct RefinementTools {
    bridge: RefineTools,
    project: crate::knowledge_live::ProjectSelection,
}
impl crate::answer_refine::ToolBridge for RefinementTools {
    fn run<'a>(
        self: Box<Self>,
        turn: String,
        cancel: Cancellation,
        deadline: Instant,
        agent: crate::answer_refine::AgentRun<'a>,
    ) -> futures_util::future::BoxFuture<
        'a,
        Result<graphit_ai::agent::Outcome, graphit_ai::agent::Error>,
    > {
        use super::live_mcp::{RefineRegistration, RunContext, Served};
        use graphit_ai::agent::Error;
        Box::pin(async move {
            let Self { bridge, project } = *self;
            let failed = |error: io::Error| Error::Spawn(error);
            let (limits, ..) = bridge.tasks.browser_policy();
            let original = RequestContext::new(limits, &cancel, deadline)
                .map_err(|_| failed(io::ErrorKind::InvalidInput.into()))?;
            let mut route = bridge
                .ingress
                .mcp
                .begin_refine(RefineRegistration {
                    sessions: &bridge.sessions,
                    web_session: &bridge.web_session,
                    entry: Arc::clone(&bridge.entry),
                    turn: &turn,
                    project: &project,
                    principal: &bridge.principal,
                    original: &original,
                })
                .await
                .map_err(failed)?;
            let (installation, _, _) = bridge
                .tasks
                .live_configuration(None, original.snapshot())
                .map_err(failed)?;
            let launch = route
                .launch(
                    &bridge.principal,
                    &original,
                    bridge.ingress.address,
                    &installation,
                    &bridge.ingress.executable,
                )
                .map_err(failed)?;
            let available = bridge
                .tasks
                .agent()
                .map_err(failed)?
                .ok_or_else(|| failed(io::ErrorKind::Unsupported.into()))?;
            let inherited = available
                .service()
                .map_or(&[][..], |agent| agent.environment());
            let (server, environment) = launch
                .prepare(original.snapshot(), inherited)
                .map_err(failed)?;
            let snapshot = bridge
                .tasks
                .record_snapshot()
                .map_err(|_| failed(io::ErrorKind::NotFound.into()))?;
            let resources = bridge.tasks.record_resources(&snapshot);
            let access = crate::knowledge_live::Access::user(&bridge.principal, &original)
                .map_err(failed)?;
            let model = bridge.tasks.memory_model().ok().flatten();
            let allowed = || true;
            let finish = route.stop_handle();
            let serving = route.serve(RunContext {
                resources: &resources,
                backend: &bridge.backend,
                original: &original,
                access: &access,
                served: Served::Refine,
                selected: &[],
                source: None,
                ast: &[],
                model: model.as_ref(),
                allowed: &allowed,
            });
            let running = agent(server, environment);
            tokio::pin!(serving, running);
            tokio::select! {
                outcome = &mut running => {
                    finish.stop();
                    let _ = serving.await;
                    outcome
                }
                served = &mut serving => {
                    // The tools ended first (the session ended or the service stops).
                    cancel.cancel();
                    let outcome = running.await;
                    served.map_err(failed)?;
                    outcome
                }
            }
        })
    }
}
