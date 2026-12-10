use super::*;
use crate::task_server::{
    TaskServer,
    browser::{BrowserReadOutput, ReadFailure},
    request::Arguments,
};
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
    let input_bytes = tasks.browser_policy().0.max_input_bytes;
    let router = Router::new()
        .route("/api/mesh", get(mesh))
        .route("/api/mesh/system", get(mesh))
        .route("/api/mesh/impact", get(mesh))
        .route("/api/mesh/outage", get(mesh))
        .route("/api/mesh/lookup", get(mesh))
        .route("/api/tasks/context", post(context))
        .route("/api/tasks/contexts", post(contexts))
        .route("/api/tasks/catalogue", post(catalogue))
        .route("/api/tasks/search", post(search))
        .route("/api/tasks/get", post(get_task))
        .route("/api/tasks/session", post(get_session))
        .route("/api/tasks/session-heads", post(session_heads))
        .route("/api/tasks/references", post(references))
        // Work actions (status, flag, note) under Broker sign-in: Task writes decided by
        // the Broker per project, the same path web MCP clients use.
        .route("/api/tasks/save", post(save_task))
        .route("/api/tasks/note", post(note_task))
        .route("/api/memory/contexts", post(memory_contexts))
        .route("/api/knowledge/contexts", post(knowledge_contexts))
        .route("/api/memory/list", post(memory_list))
        .route("/api/memory/get", post(memory_get))
        .route("/api/memory/history", post(memory_history))
        .route("/api/memory/create", post(memory_create))
        .route("/api/memory/update", post(memory_update))
        .route("/api/memory/delete", post(memory_delete))
        .route("/api/memory/search", post(memory_search))
        .route("/api/knowledge/heads", post(knowledge_heads))
        .route("/api/knowledge/page", post(knowledge_page))
        .route("/api/user-memory/list", post(user_memory_list))
        .route("/api/user-memory/get", post(user_memory_get))
        .route("/api/user-memory/history", post(user_memory_history))
        .route("/api/user-memory/create", post(user_memory_create))
        .route("/api/user-memory/update", post(user_memory_update))
        .route("/api/user-memory/delete", post(user_memory_delete))
        .route("/api/user-memory/search", post(user_memory_search));
    // Answers: `/api/answers/*` the selected project's shared ones, `/api/user-answers/*` the
    // user's private ones; share, unshare and shares use both.
    let router = router
        .route("/api/answers/list", post(answer_list))
        .route("/api/answers/get", post(answer_get))
        .route("/api/answers/history", post(answer_history))
        .route("/api/answers/search", post(answer_search))
        .route("/api/answers/save", post(answer_save))
        .route("/api/answers/delete", post(answer_delete))
        .route("/api/answers/share", post(answer_share))
        .route("/api/answers/unshare", post(answer_unshare))
        .route("/api/answers/shares", post(answer_shares))
        .route("/api/user-answers/list", post(user_answer_list))
        .route("/api/user-answers/get", post(user_answer_get))
        .route("/api/user-answers/history", post(user_answer_history))
        .route("/api/user-answers/search", post(user_answer_search))
        .route("/api/user-answers/save", post(user_answer_save))
        .route("/api/user-answers/delete", post(user_answer_delete))
        .route("/api/user-answers/share", post(user_answer_share))
        .route("/api/user-answers/unshare", post(user_answer_unshare))
        .route("/api/user-answers/shares", post(user_answer_shares));
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    let router = router
        .route("/api/knowledge/search", post(knowledge_search))
        .route(
            "/api/knowledge/imported/search",
            post(imported_knowledge_search),
        )
        .route("/api/records/references", post(records_references))
        .route(
            "/api/knowledge/imported/contexts",
            post(imported_knowledge_contexts),
        )
        .route(
            "/api/knowledge/imported/page",
            post(imported_knowledge_page),
        )
        .route(
            "/api/knowledge/imported/heads",
            post(imported_knowledge_heads),
        );
    router
        .layer(DefaultBodyLimit::max(input_bytes))
        .layer(axum::middleware::map_response(private_response_async))
        .with_state(Routes {
            sessions,
            tasks,
            backend,
        })
}
enum ReadError {
    Session(Failure),
    Task(ReadFailure),
}
impl From<Failure> for ReadError {
    fn from(value: Failure) -> Self {
        Self::Session(value)
    }
}
impl IntoResponse for ReadError {
    fn into_response(self) -> Response {
        match self {
            Self::Session(error) => error.into_response(),
            Self::Task(error) => error.into_response(),
        }
    }
}
struct CancelOnDrop(Cancellation);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}
async fn execute(
    routes: &Routes,
    entry: &Session,
    id: &str,
    arguments: Arguments,
    operation: &'static str,
    (cancellation, deadline): (&Cancellation, Instant),
) -> Result<BrowserReadOutput, ReadError> {
    let shared = &routes.sessions.0;
    let original = RequestContext::new(routes.tasks.browser_policy().0, cancellation, deadline)
        .map_err(|_| Failure::Invalid)?;
    let work = async {
        let principal = shared
            .principal(entry, routes.tasks.issuer(), original.snapshot())
            .await?;
        let value = routes
            .tasks
            .read_broker(arguments, operation, &principal, &routes.backend, &original)
            .await
            .map_err(ReadError::Task)?;
        // A committed Memory or Answer write is reported as done.
        if matches!(
            value,
            BrowserReadOutput::MemoryWrite(_) | BrowserReadOutput::AnswerWrite(_)
        ) {
            return Ok(value);
        }
        if original.snapshot().check().is_err() {
            return Err(Failure::Unavailable.into());
        }
        if entry.cancelled.is_cancelled()
            || entry.expires <= Instant::now()
            || shared.stop.is_cancelled()
        {
            return Err(Failure::Unauthorized.into());
        }
        Ok(value)
    }
    .await;
    if let Err(ReadError::Session(error)) = &work
        && session::invalidates(error)
    {
        shared.invalidate(id, entry).await;
    }
    work
}
async fn read(
    routes: Routes,
    jar: CookieJar,
    headers: HeaderMap,
    arguments: Arguments,
    operation: &'static str,
) -> Response {
    read_with(routes, jar, headers, arguments, operation, false).await
}
/// `readonly` admits a same-origin GET without an `Origin` header, like Live's reads.
async fn read_with(
    routes: Routes,
    jar: CookieJar,
    headers: HeaderMap,
    arguments: Arguments,
    operation: &'static str,
    readonly: bool,
) -> Response {
    let shared = &routes.sessions.0;
    if let Err(error) = super::live::origin(shared, &headers, readonly) {
        return error.into_response();
    }
    let (id, entry) = match shared.session(&jar).await {
        Ok(value) => value,
        Err(error) => return (shared.clear(jar, false), error).into_response(),
    };
    let (_, timeout, task_stop) = routes.tasks.browser_policy();
    let Some(deadline) = Instant::now().checked_add(timeout) else {
        return Failure::Invalid.into_response();
    };
    let cancellation = Cancellation::default();
    let _cancel_on_drop = CancelOnDrop(cancellation.clone());
    let (send, receive) = oneshot::channel();
    {
        let mut jobs = shared.jobs.lock().await;
        while jobs.try_join_next().is_some() {}
        if shared.stop.is_cancelled() || task_stop.is_cancelled() {
            return Failure::Unavailable.into_response();
        }
        let routes = routes.clone();
        let entry = entry.clone();
        let original_cancel = cancellation.clone();
        let id = id.clone();
        jobs.spawn(async move {
            let result = Box::pin(execute(
                &routes,
                &entry,
                &id,
                arguments,
                operation,
                (&original_cancel, deadline),
            ))
            .await;
            let _ = send.send(result);
        });
    }
    let result = tokio::select! {
        result = receive => result.unwrap_or_else(|_| Err(Failure::Unavailable.into())),
        () = shared.stop.cancelled() => Err(Failure::Unavailable.into()),
        () = task_stop.cancelled() => Err(Failure::Unavailable.into()),
        () = tokio::time::sleep_until(deadline.into()) => Err(Failure::Unavailable.into()),
    };
    if entry.cancelled.is_cancelled() {
        shared.invalidate(&id, &entry).await;
        return (shared.clear(jar, false), result.into_response()).into_response();
    }
    result.into_response()
}
/// `GET /api/mesh`, `/api/mesh/system`, `/api/mesh/impact`, `/api/mesh/outage` and `/api/mesh/lookup`: the Broker's mesh as the
/// signed-in user may see it; `project` names the system.
async fn mesh(
    State(routes): State<Routes>,
    jar: CookieJar,
    headers: HeaderMap,
    uri: axum::http::Uri,
    query: Result<axum::extract::Query<MeshQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    let Ok(axum::extract::Query(query)) = query else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error":{"code":"invalid_arguments"}})),
        )
            .into_response();
    };
    let input = match uri.path() {
        "/api/mesh" => serde_json::json!({"operation": "graph", "versions": query.version}),
        "/api/mesh/system" => serde_json::json!({
            "operation": "system", "system": query.project, "version": query.version,
        }),
        "/api/mesh/outage" => serde_json::json!({
            "operation": "outage", "system": query.project, "depth": query.depth,
        }),
        "/api/mesh/lookup" => serde_json::json!({
            "operation": "lookup", "query": query.query, "node": query.node,
        }),
        _ => serde_json::json!({
            "operation": "impact", "system": query.project, "version": query.version,
            "kind": query.kind, "identity": query.identity, "depth": query.depth,
        }),
    };
    let arguments = Arguments {
        selection: Default::default(),
        input: Some(input),
    };
    read_with(routes, jar, headers, arguments, "mesh_read", true).await
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct MeshQuery {
    project: Option<String>,
    version: Option<String>,
    kind: Option<String>,
    identity: Option<String>,
    depth: Option<usize>,
    query: Option<String>,
    node: Option<String>,
}
macro_rules! route {
    ($function:ident, $operation:literal) => {
        async fn $function(
            State(routes): State<Routes>,
            jar: CookieJar,
            headers: HeaderMap,
            body: Result<Json<Arguments>, axum::extract::rejection::JsonRejection>,
        ) -> Response {
            let arguments = match body {
                Ok(Json(arguments)) => arguments,
                Err(error) => {
                    let status=if error.status()==StatusCode::PAYLOAD_TOO_LARGE { StatusCode::PAYLOAD_TOO_LARGE } else { StatusCode::BAD_REQUEST };
                    return (status,Json(serde_json::json!({"error":{"code":"invalid_arguments"}}))).into_response();
                }
            };
            read(routes, jar, headers, arguments, $operation).await
        }
    };
}
route!(context, "context");
route!(answer_list, "answer_list");
route!(answer_get, "answer_get");
route!(answer_history, "answer_history");
route!(answer_search, "answer_search");
route!(answer_save, "answer_save");
route!(answer_delete, "answer_delete");
route!(answer_share, "answer_share");
route!(answer_unshare, "answer_unshare");
route!(answer_shares, "answer_shares");
route!(user_answer_list, "user_answer_list");
route!(user_answer_get, "user_answer_get");
route!(user_answer_history, "user_answer_history");
route!(user_answer_search, "user_answer_search");
route!(user_answer_save, "user_answer_save");
route!(user_answer_delete, "user_answer_delete");
route!(user_answer_share, "user_answer_share");
route!(user_answer_unshare, "user_answer_unshare");
route!(user_answer_shares, "user_answer_shares");
route!(contexts, "contexts");
route!(catalogue, "find");
route!(search, "find");
route!(get_task, "get");
route!(get_session, "get");
route!(session_heads, "session_heads");
route!(save_task, "save");
route!(note_task, "note");

async fn references(
    State(routes): State<Routes>,
    jar: CookieJar,
    headers: HeaderMap,
    body: Result<axum::body::Bytes, axum::extract::rejection::BytesRejection>,
) -> Response {
    let media = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .and_then(|value| value.split(';').next())
        .map(str::trim);
    let json_media = media.is_some_and(|media| {
        media.eq_ignore_ascii_case("application/json")
            || (media.to_ascii_lowercase().starts_with("application/")
                && media.to_ascii_lowercase().ends_with("+json"))
    });
    if !json_media {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error":{"code":"invalid_arguments"}})),
        )
            .into_response();
    }
    let bytes = match body {
        Ok(bytes) => bytes,
        Err(error) => {
            let status = if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                StatusCode::BAD_REQUEST
            };
            return (
                status,
                Json(serde_json::json!({"error":{"code":"invalid_arguments"}})),
            )
                .into_response();
        }
    };
    let arguments =
        match crate::foreground_task_references::parse(&bytes, routes.tasks.browser_policy().0) {
            Ok(arguments) => arguments,
            Err(code) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({"error":{"code":code}})),
                )
                    .into_response();
            }
        };
    read(routes, jar, headers, arguments, "references").await
}

macro_rules! native_route {
    ($function:ident,$operation:literal,$parser:path) => {
        async fn $function(State(routes):State<Routes>, jar:CookieJar, headers:HeaderMap,
            body:Result<axum::body::Bytes,axum::extract::rejection::BytesRejection>) -> Response {
            let media=headers.get(axum::http::header::CONTENT_TYPE).and_then(|h|h.to_str().ok()).and_then(|s|s.split(';').next()).map(str::trim);
            if !media.is_some_and(|s|s.eq_ignore_ascii_case("application/json") || (s.to_ascii_lowercase().starts_with("application/") && s.to_ascii_lowercase().ends_with("+json"))) {
                return (StatusCode::BAD_REQUEST,Json(serde_json::json!({"error":{"code":"invalid_arguments"}}))).into_response();
            }
            let bytes=match body { Ok(bytes)=>bytes,Err(error)=>return (if error.status()==StatusCode::PAYLOAD_TOO_LARGE {StatusCode::PAYLOAD_TOO_LARGE} else {StatusCode::BAD_REQUEST},Json(serde_json::json!({"error":{"code":"invalid_arguments"}}))).into_response() };
            let arguments=match $parser(&bytes,routes.tasks.browser_policy().0,$operation) { Ok(arguments)=>arguments,Err(code)=>return (StatusCode::BAD_REQUEST,Json(serde_json::json!({"error":{"code":code}}))).into_response() };
            read(routes,jar,headers,arguments,$operation).await
        }
    };
}
native_route!(memory_list, "memory_list", crate::foreground_memory::parse);
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
native_route!(
    records_references,
    "records_references",
    crate::foreground_record_references::parse
);
native_route!(
    memory_contexts,
    "memory_contexts",
    crate::reference_explorer::parse
);
native_route!(
    knowledge_contexts,
    "knowledge_contexts",
    crate::reference_explorer::parse
);
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
native_route!(
    imported_knowledge_contexts,
    "imported_knowledge_contexts",
    crate::reference_explorer::parse
);
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
native_route!(
    imported_knowledge_page,
    "imported_knowledge_page",
    crate::reference_explorer::parse
);
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
native_route!(
    imported_knowledge_heads,
    "imported_knowledge_heads",
    crate::reference_explorer::parse
);
native_route!(memory_get, "memory_get", crate::foreground_memory::parse);
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
native_route!(
    imported_knowledge_search,
    "imported_knowledge_search",
    crate::reference_explorer::parse
);
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
native_route!(
    knowledge_search,
    "knowledge_search",
    crate::foreground_knowledge::parse
);
native_route!(
    memory_search,
    "memory_search",
    crate::foreground_memory::parse
);
native_route!(
    memory_create,
    "memory_create",
    crate::foreground_memory::parse
);
native_route!(
    memory_update,
    "memory_update",
    crate::foreground_memory::parse
);
native_route!(
    memory_delete,
    "memory_delete",
    crate::foreground_memory::parse
);
native_route!(
    memory_history,
    "memory_history",
    crate::foreground_memory::parse
);

native_route!(
    knowledge_heads,
    "knowledge_heads",
    crate::foreground_knowledge::parse
);
native_route!(
    knowledge_page,
    "knowledge_page",
    crate::foreground_knowledge::parse
);

native_route!(
    user_memory_list,
    "user_memory_list",
    crate::foreground_user_memory::parse
);
native_route!(
    user_memory_get,
    "user_memory_get",
    crate::foreground_user_memory::parse
);
native_route!(
    user_memory_history,
    "user_memory_history",
    crate::foreground_user_memory::parse
);
native_route!(
    user_memory_create,
    "user_memory_create",
    crate::foreground_user_memory::parse
);
native_route!(
    user_memory_search,
    "user_memory_search",
    crate::foreground_user_memory::parse
);
native_route!(
    user_memory_update,
    "user_memory_update",
    crate::foreground_user_memory::parse
);
native_route!(
    user_memory_delete,
    "user_memory_delete",
    crate::foreground_user_memory::parse
);
