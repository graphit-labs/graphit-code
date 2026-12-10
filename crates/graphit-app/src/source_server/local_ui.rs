//! Same-origin desktop UI. Runtime credentials stay inside the service owner.
use super::*;
use axum::{
    Json,
    body::Body,
    extract::{Request, State as AxumState},
    http::{Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use graphit_auth::profile::{ProfileError, ProviderKind};
use tower::ServiceExt;

#[derive(Clone)]
pub(super) struct LocalUi {
    source: SourceServer,
    address: std::net::SocketAddr,
    origin: String,
    live: crate::live_local::LiveLocal,
}
impl LocalUi {
    pub(super) fn new(source: SourceServer, address: std::net::SocketAddr) -> Self {
        Self {
            live: live::service(&source),
            source,
            address,
            origin: format!("http://{address}"),
        }
    }
    /// The installation's configuration (no project layer).
    fn configuration(
        &self,
        original: &RequestContext<'_>,
    ) -> io::Result<graphit_core::config::ConfigSnapshot> {
        let installation = &self.source.0.policy.installation;
        match &self.source.0.hook {
            Some(hook) => hook.selected_configuration(installation, None, original.snapshot()),
            None => graphit_core::config::ConfigSnapshot::new(
                installation.brand(),
                [graphit_core::config::ConfigStore::global(installation)?.load()?],
            ),
        }
    }
    /// Read for every request, so the UI follows a provider change on the running daemon.
    fn mode(&self, original: &RequestContext<'_>) -> io::Result<Mode> {
        let installation = &self.source.0.policy.installation;
        let config = self.configuration(original)?;
        let snapshot = crate::foreground_source::auth_snapshot(installation, &config, original)?;
        match snapshot.document().active() {
            Ok((provider, profile)) => Ok(match provider.config().kind {
                ProviderKind::Broker(_) => Mode::Broker,
                ProviderKind::Local { .. } => Mode::Local {
                    provider: provider.name().to_owned(),
                    profile: Some((profile.name().to_owned(), profile.revision())),
                    username: profile.data().and_then(|data| match &data.credentials {
                        graphit_auth::profile::ProfileCredentials::Local(credentials)
                            if !credentials.anonymous =>
                        {
                            Some(data.username.clone())
                        }
                        _ => None,
                    }),
                },
            }),
            Err(ProfileError::NoActive) if snapshot.document().broker().is_some() => {
                Ok(Mode::Broker)
            }
            Err(ProfileError::NoActive) => Ok(Mode::Local {
                provider: "local".into(),
                profile: None,
                username: None,
            }),
            Err(error) => Err(io::Error::other(error)),
        }
    }
    fn allowed(&self, request: &Request) -> bool {
        let headers = request.headers();
        self.address.ip().is_loopback()
            && headers.get_all(header::HOST).iter().count() == 1
            && headers.get(header::HOST).and_then(|v| v.to_str().ok())
                == Some(self.address.to_string().as_str())
            && headers.get_all(header::ORIGIN).iter().count() <= 1
            && headers
                .get(header::ORIGIN)
                .is_none_or(|v| v.to_str().ok() == Some(self.origin.as_str()))
            && headers
                .get("sec-fetch-site")
                .is_none_or(|v| matches!(v.to_str(), Ok("same-origin" | "none")))
            && (request.method() == Method::GET
                || (headers
                    .get("x-graphit-request")
                    .and_then(|v| v.to_str().ok())
                    == Some("ui")
                    && headers.get(header::ORIGIN).and_then(|v| v.to_str().ok())
                        == Some(self.origin.as_str())))
    }
}
#[derive(PartialEq, Eq)]
enum Mode {
    Local {
        provider: String,
        profile: Option<(String, u64)>,
        username: Option<String>,
    },
    Broker,
}
fn authorization(raw: &str) -> header::HeaderValue {
    let text = Zeroizing::new(format!("Bearer {raw}"));
    let mut value = header::HeaderValue::from_str(&text).expect("runtime key header");
    value.set_sensitive(true);
    value
}
fn failure(status: StatusCode, code: &'static str) -> Response {
    (status, Json(json!({"error":{"code":code}}))).into_response()
}
fn private(mut response: Response) -> Response {
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}
fn ui_path(path: &str) -> bool {
    path.starts_with("/auth/")
        || path == "/api/capabilities"
        || path == "/api/status"
        || path == "/api/daemon/status"
        || path == "/api/dream/status"
        || path == "/api/projects"
        || path == "/api/records/references"
        || path == "/api/search"
        || path == "/api/mesh"
        || [
            "/api/index/",
            "/api/live/",
            "/api/tasks/",
            "/api/memory/",
            "/api/user-memory/",
            "/api/answers/",
            "/api/user-answers/",
            "/api/knowledge/",
            "/api/ast/",
            "/api/hub/",
            "/api/now/web/",
            "/api/mesh/",
        ]
        .iter()
        .any(|prefix| path.starts_with(prefix))
            && !path.starts_with("/api/tasks/native/")
}
pub(super) async fn dispatch(
    AxumState(ui): AxumState<LocalUi>,
    request: Request,
    next: Next,
) -> Response {
    if !ui_path(request.uri().path()) {
        return next.run(request).await;
    }
    let cancel = Cancellation::default();
    let guard = CancelOnDrop(cancel.clone());
    let original = match RequestContext::new(
        ui.source.0.policy.content,
        &cancel,
        Instant::now() + ui.source.0.policy.timeout,
    ) {
        Ok(v) => v,
        Err(_) => {
            return private(failure(
                StatusCode::REQUEST_TIMEOUT,
                "request_cancelled_or_expired",
            ));
        }
    };
    let mode = match ui.mode(&original) {
        Ok(v) => v,
        Err(_) => {
            return private(if original.check().is_err() {
                failure(StatusCode::REQUEST_TIMEOUT, "request_cancelled_or_expired")
            } else {
                failure(StatusCode::SERVICE_UNAVAILABLE, "provider_unavailable")
            });
        }
    };
    if request.uri().path() == "/api/capabilities" {
        if request.method() != Method::GET {
            return StatusCode::METHOD_NOT_ALLOWED.into_response();
        }
        if mode != Mode::Broker && !ui.allowed(&request) {
            return private(failure(StatusCode::FORBIDDEN, "local_origin_required"));
        }
        return private(Json(api::capabilities(&ui, &mode)).into_response());
    }
    if mode == Mode::Broker {
        return next.run(request).await;
    }
    if !ui.allowed(&request) {
        return private(failure(StatusCode::FORBIDDEN, "local_origin_required"));
    }
    if request.uri().path().starts_with("/api/live/") {
        // Live turns run on their own tasks and the event stream stays open, so these
        // routes answer directly instead of through the bounded request job below.
        return private(live::route(&ui, request).await);
    }
    if request.uri().path() == "/api/answers/refine"
        || request.uri().path().starts_with("/api/answers/refine/")
    {
        // A refinement runs on its own task and its event stream stays open.
        return private(refine::route(&ui, request, &original).await);
    }
    let owned_write = request.method() == Method::POST
        && (matches!(
            request.uri().path(),
            "/api/user-memory/create" | "/api/user-memory/update" | "/api/user-memory/delete"
        ) || request
            .uri()
            .path()
            .strip_prefix("/api/answers/")
            .or_else(|| request.uri().path().strip_prefix("/api/user-answers/"))
            .is_some_and(|operation| matches!(operation, "save" | "delete" | "share" | "unshare")));
    let source = ui.source.clone();
    let stop = source.0.stop.clone();
    let deadline = original
        .snapshot()
        .required_deadline()
        .expect("finite local UI request");
    let (send, mut receive) = oneshot::channel();
    let worker_ui = ui.clone();
    let worker_cancel = cancel.clone();
    {
        let mut jobs = source.0.jobs.lock().await;
        jobs.reap();
        if stop.is_cancelled() {
            return private(failure(StatusCode::SERVICE_UNAVAILABLE, "stopped"));
        }
        jobs.tasks.spawn(async move {
            let original = match RequestContext::new(
                worker_ui.source.0.policy.content,
                &worker_cancel,
                deadline,
            ) {
                Ok(v) => v,
                Err(_) => {
                    let _ = send.send(private(failure(
                        StatusCode::REQUEST_TIMEOUT,
                        "request_cancelled_or_expired",
                    )));
                    return;
                }
            };
            let response = if worker_ui.mode(&original).ok().as_ref() == Some(&mode) {
                execute(&worker_ui, request, &mode, &original).await
            } else {
                failure(StatusCode::CONFLICT, "provider_changed")
            };
            let (parts, body) = response.into_parts();
            let response = match axum::body::to_bytes(
                body,
                worker_ui.source.0.policy.content.max_output_bytes,
            )
            .await
            {
                Ok(bytes) => Response::from_parts(parts, Body::from(bytes)),
                Err(_) => failure(StatusCode::INTERNAL_SERVER_ERROR, "response_limit"),
            };
            let response = if owned_write {
                // USER mutations return safe receipts, including recovery data after a commit.
                response
            } else if worker_ui.source.0.stop.is_cancelled() {
                failure(StatusCode::SERVICE_UNAVAILABLE, "stopped")
            } else if original.check().is_err() {
                failure(StatusCode::REQUEST_TIMEOUT, "request_cancelled_or_expired")
            } else if worker_ui.mode(&original).ok().as_ref() != Some(&mode) {
                failure(StatusCode::CONFLICT, "provider_changed")
            } else {
                response
            };
            let _ = send.send(private(response));
        });
    }
    let interrupted = tokio::select! {
        response = &mut receive => {
            return response.unwrap_or_else(|_| private(failure(StatusCode::SERVICE_UNAVAILABLE, "unavailable")));
        }
        () = stop.cancelled() => failure(StatusCode::SERVICE_UNAVAILABLE, "stopped"),
        () = tokio::time::sleep_until(deadline.into()) => failure(StatusCode::REQUEST_TIMEOUT, "request_cancelled_or_expired"),
    };
    drop(guard);
    if owned_write {
        return receive.await.unwrap_or_else(|_| private(interrupted));
    }
    private(interrupted)
}
/// The service owner's runtime credential, authenticated for this request.
/// `None` means the runtime credential is unavailable (401).
fn runtime_caller<'a>(
    ui: &'a LocalUi,
    raw: &mut Option<Zeroizing<String>>,
    original: &'a RequestContext<'a>,
) -> Option<graphit_auth::Principal> {
    let key = ui.source.0.auth.runtime().check(original.snapshot()).ok()?;
    let secret = key.secret(original.snapshot()).ok()?;
    let secret = raw.insert(Zeroizing::new(std::str::from_utf8(secret).ok()?.to_owned()));
    ui.source.0.auth.issuer().authenticate_runtime(secret).ok()
}
async fn execute(
    ui: &LocalUi,
    request: Request,
    mode: &Mode,
    original: &RequestContext<'_>,
) -> Response {
    let path = request.uri().path().to_owned();
    if request.method() == Method::GET {
        return match path.as_str() {
            "/auth/session" => {
                let Mode::Local {
                    provider, username, ..
                } = mode
                else {
                    unreachable!()
                };
                Json(json!({"mode":"local","provider":provider,"username":username,"subject":null,"anonymous":username.is_none(),"expires_at":null})).into_response()
            }
            "/auth/providers" => Json(json!({"providers":[]})).into_response(),
            "/api/daemon/status" => Json(ui.source.daemon_status()).into_response(),
            "/api/status" => api::status(ui, original),
            "/api/projects" => {
                // `?cursor=` continues the 20-row page of the previous response.
                let Ok(axum::extract::Query(input)) =
                    axum::extract::Query::try_from_uri(request.uri())
                else {
                    return failure(StatusCode::BAD_REQUEST, "invalid_arguments");
                };
                match runtime_caller(ui, &mut None, original) {
                    Some(caller) => {
                        match super::projects::items(&ui.source.0, input, &caller, original) {
                            Ok(value) => Json(value).into_response(),
                            Err(code) => failure(StatusCode::SERVICE_UNAVAILABLE, code),
                        }
                    }
                    None => failure(StatusCode::UNAUTHORIZED, "runtime_unavailable"),
                }
            }
            "/api/mesh" | "/api/mesh/system" | "/api/mesh/impact" | "/api/mesh/outage"
            | "/api/mesh/lookup" | "/api/mesh/file" => {
                mesh(ui, &path, request.uri(), original).await
            }
            _ => failure(StatusCode::NOT_FOUND, "unknown_operation"),
        };
    }
    if request.method() != Method::POST {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    if path == "/auth/logout" {
        return StatusCode::NO_CONTENT.into_response();
    }
    let maximum = ui.source.0.policy.content.max_input_bytes;
    if request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(';').next())
        != Some("application/json")
    {
        return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
    }
    let bytes = tokio::select! {
        result = axum::body::to_bytes(request.into_body(), maximum) => match result {
            Ok(value) => value,
            Err(_) => return failure(StatusCode::PAYLOAD_TOO_LARGE, "invalid_arguments"),
        },
        () = original.snapshot().cancellation().cancelled() => {
            return failure(StatusCode::REQUEST_TIMEOUT, "request_cancelled_or_expired");
        }
    };
    let mut secret = None;
    let Some(caller) = runtime_caller(ui, &mut secret, original) else {
        return failure(StatusCode::UNAUTHORIZED, "runtime_unavailable");
    };
    let raw = secret.as_deref().map(String::as_str).unwrap_or_default();
    if path == "/api/dream/status" {
        return dream_status(&ui.source, &bytes, &caller, original);
    }
    if let Some(operation) = match path.as_str() {
        "/api/mesh/save" => Some("mesh_save"),
        "/api/mesh/delete" => Some("mesh_delete"),
        _ => None,
    } {
        return mesh_write(ui, operation, &bytes, &caller, original).await;
    }
    match path.as_str() {
        "/api/tasks/save" => return api::task_write(ui, "save", &bytes, raw, original).await,
        "/api/tasks/note" => return api::task_write(ui, "note", &bytes, raw, original).await,
        "/api/ast/symbol" => return api::symbol(ui, &bytes, raw, original, false).await,
        "/api/ast/impact" => return api::symbol(ui, &bytes, raw, original, true).await,
        _ => {}
    }
    if path == "/api/ast/source" {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Input {
            selection: crate::task_server::request::Selection,
            source: crate::ast_source::SourceParameters,
        }
        let input: Input = match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(_) => return failure(StatusCode::BAD_REQUEST, "invalid_arguments"),
        };
        if input.source.validate().is_err() {
            return failure(StatusCode::BAD_REQUEST, "invalid_arguments");
        }
        let snapshot = match ui.source.0.live_projects.snapshot() {
            Ok(v) => v,
            Err(_) => return failure(StatusCode::SERVICE_UNAVAILABLE, "selection_unavailable"),
        };
        let selected = match input
            .selection
            .select_read(&snapshot.projects, snapshot.current.unwrap_or(0))
            .ok()
            .and_then(|i| snapshot.projects.get(i))
        {
            Some(v) => v,
            None => return failure(StatusCode::NOT_FOUND, "selection_unavailable"),
        };
        return match ui
            .source
            .graph_server()
            .inspect_source_native(
                (&selected.0, selected.1, &selected.2),
                &input.source,
                raw,
                false,
                original,
            )
            .await
        {
            Ok(value) => Json(value).into_response(),
            Err(error) => crate::graph_server::ReadFailure::Project(error).into_response(),
        };
    }
    if path == "/api/ast/search" {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Input {
            selection: crate::task_server::request::Selection,
            search: Value,
        }
        let input: Input = match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(_) => return failure(StatusCode::BAD_REQUEST, "invalid_arguments"),
        };
        let Value::Object(mut arguments) = input.search else {
            return failure(StatusCode::BAD_REQUEST, "invalid_arguments");
        };
        if let Some(dir) = input.selection.project_dir {
            arguments.insert("project_dir".into(), json!(dir));
        }
        if let Some(version) = input.selection.project_version {
            arguments.insert("project_version".into(), json!(version));
        }
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            "x-graphit-auth-origin",
            header::HeaderValue::from_static("runtime"),
        );
        headers.insert(header::AUTHORIZATION, authorization(raw));
        let transport = CancellationToken::new();
        let graphs = ui.source.graph_server();
        let work = graphs.call_search_mcp(
            &ui.source,
            CallToolRequestParams::new("graphit_ast_search").with_arguments(arguments),
            headers,
            transport.clone(),
        );
        tokio::pin!(work);
        let result = tokio::select! {
            result = &mut work => result,
            () = original.snapshot().cancellation().cancelled() => { transport.cancel(); work.await },
            () = tokio::time::sleep_until(original.snapshot().required_deadline().expect("finite local UI request").into()) => { transport.cancel(); work.await },
        };
        return if result.is_error == Some(true) {
            failure(StatusCode::BAD_REQUEST, "ast_search_failed")
        } else {
            match result.structured_content {
                Some(value) => Json(value).into_response(),
                None => failure(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "response_encoding_failed",
                ),
            }
        };
    }
    if let Some(op) = path.strip_prefix("/api/ast/")
        && op == "query"
    {
        let mut request = Request::builder()
            .method(Method::POST)
            .uri(format!("/api/graphs/project/{op}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-graphit-auth-origin", "runtime")
            .header(header::AUTHORIZATION, authorization(raw))
            .body(Body::from(bytes))
            .expect("fixed native graph request");
        request.headers_mut().remove(header::ORIGIN);
        return tokio::select! {
            response = ui.source.graph_server().router().oneshot(request) => response.unwrap_or_else(|never| match never {}),
            () = original.snapshot().cancellation().cancelled() => failure(StatusCode::REQUEST_TIMEOUT, "request_cancelled_or_expired"),
            () = tokio::time::sleep_until(original.snapshot().required_deadline().expect("finite local UI request").into()) => failure(StatusCode::REQUEST_TIMEOUT, "request_cancelled_or_expired"),
        };
    }
    if path == "/api/search" {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            "x-graphit-auth-origin",
            header::HeaderValue::from_static("runtime"),
        );
        headers.insert(header::AUTHORIZATION, authorization(raw));
        return match ui.source.local_search(&bytes, &headers, original).await {
            Ok(value) => Json(value).into_response(),
            Err((status, value)) => (status, Json(value)).into_response(),
        };
    }
    if path == "/api/records/references" {
        let arguments = match crate::foreground_record_references::parse(
            &bytes,
            ui.source.0.policy.content,
            "records_references",
        ) {
            Ok(arguments) => arguments,
            Err(code) => return failure(StatusCode::BAD_REQUEST, code),
        };
        return match ui.source.task_server() {
            Ok(tasks) => tasks
                .local_record_references(arguments, &caller, original)
                .await
                .into_response(),
            Err(_) => failure(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        };
    }
    let (domain, operation) = match path.strip_prefix("/api/").and_then(|v| v.split_once('/')) {
        Some(v) => v,
        None => return failure(StatusCode::NOT_FOUND, "unknown_operation"),
    };
    if domain == "answers" || domain == "user-answers" {
        let scope = if domain == "answers" {
            crate::foreground_answers::Scope::Project
        } else {
            crate::foreground_answers::Scope::User
        };
        let arguments: crate::task_server::request::Arguments = match serde_json::from_slice(&bytes)
        {
            Ok(arguments) => arguments,
            Err(_) => return failure(StatusCode::BAD_REQUEST, "invalid_arguments"),
        };
        let operation = format!("answer_{operation}");
        return match ui.source.task_server() {
            Ok(tasks) => match tasks
                .local_answer(
                    arguments,
                    &operation,
                    scope,
                    &caller,
                    None,
                    graphit_records::answer_store::model::AnswerOrigin::Ui,
                    original,
                )
                .await
            {
                // Revisions, thread entries and shares name their authors.
                Ok(value) => api::with_actors(Json(value).into_response(), ui).await,
                Err(error) => error.into_response(),
            },
            Err(_) => failure(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        };
    }
    if domain == "user-memory" {
        let operation = match operation {
            "list" => "user_memory_list",
            "get" => "user_memory_get",
            "history" => "user_memory_history",
            "search" => "user_memory_search",
            "create" => "user_memory_create",
            "update" => "user_memory_update",
            "delete" => "user_memory_delete",
            _ => return failure(StatusCode::NOT_FOUND, "unknown_operation"),
        };
        let arguments = match crate::foreground_user_memory::parse(
            &bytes,
            ui.source.0.policy.content,
            operation,
        ) {
            Ok(arguments) => arguments,
            Err(code) => return failure(StatusCode::BAD_REQUEST, code),
        };
        return match ui.source.task_server() {
            Ok(tasks) => {
                let response = tasks
                    .execute_user_memory(arguments, &caller, original)
                    .await
                    .into_response();
                api::with_actors(response, ui).await
            }
            Err(_) => failure(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
        };
    }
    let operation = match (domain, operation) {
        ("tasks", "contexts") => "contexts",
        ("tasks", "catalogue") => "find",
        ("tasks", "get") => "get",
        ("tasks", "session-heads") => "session_heads",
        ("now", "web/snapshot") => "now_snapshot",
        ("memory", "list") => "memory_list",
        ("memory", "get") => "memory_get",
        ("memory", "history") => "memory_history",
        ("memory", "search") => "memory_search",
        ("memory", "create") => "memory_create",
        ("memory", "update") => "memory_update",
        ("memory", "delete") => "memory_delete",
        ("knowledge", "heads") => "knowledge_heads",
        ("knowledge", "page") => "knowledge_page",
        ("knowledge", "search") => "knowledge_search",
        ("knowledge", "lint") => "knowledge_lint",
        ("index", "status") => "index_status",
        ("index", "run") => "index_run",
        _ => return failure(StatusCode::NOT_FOUND, "unknown_operation"),
    };
    let limits = ui.source.0.policy.content;
    let parsed = if operation.starts_with("memory_") {
        crate::foreground_memory::parse(&bytes, limits, operation)
    } else if operation == "knowledge_lint" {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Lint {
            selection: crate::task_server::request::Selection,
        }
        serde_json::from_slice::<Lint>(&bytes)
            .map(|body| crate::task_server::request::Arguments {
                selection: body.selection,
                input: Some(json!({"Lint": {}})),
            })
            .map_err(|_| "invalid_arguments")
    } else if operation.starts_with("knowledge_") {
        crate::foreground_knowledge::parse(&bytes, limits, operation)
    } else {
        serde_json::from_slice(&bytes).map_err(|_| "invalid_arguments")
    };
    let arguments = match parsed {
        Ok(v) => v,
        Err(code) => return failure(StatusCode::BAD_REQUEST, code),
    };
    match ui.source.task_server() {
        Ok(tasks) => {
            let response = tasks
                .read_local(arguments, operation, &caller, original)
                .await
                .into_response();
            if matches!(operation, "find" | "get" | "session_heads" | "now_snapshot")
                || operation.starts_with("memory_")
            {
                api::with_actors(response, ui).await
            } else {
                response
            }
        }
        Err(_) => failure(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}

/// `GET /api/mesh`, `/api/mesh/system`, `/api/mesh/impact`, `/api/mesh/outage`,
/// `/api/mesh/lookup` and `/api/mesh/file`: the local mesh, resolved over the local projects;
/// `project` names the system (an id or name), not the selection, except for `file`.
async fn mesh(
    ui: &LocalUi,
    path: &str,
    uri: &axum::http::Uri,
    original: &RequestContext<'_>,
) -> Response {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Query {
        project: Option<String>,
        version: Option<String>,
        kind: Option<String>,
        identity: Option<String>,
        depth: Option<usize>,
        query: Option<String>,
        node: Option<String>,
    }
    let Ok(axum::extract::Query(query)) = axum::extract::Query::<Query>::try_from_uri(uri) else {
        return failure(StatusCode::BAD_REQUEST, "invalid_arguments");
    };
    let mut selection = crate::task_server::request::Selection::default();
    let input = match path {
        // The page filters kinds itself; `version` chooses default or every version.
        "/api/mesh" => json!({"operation": "graph", "versions": query.version}),
        "/api/mesh/system" => {
            json!({"operation": "system", "system": query.project, "version": query.version})
        }
        "/api/mesh/outage" => {
            json!({"operation": "outage", "system": query.project, "depth": query.depth})
        }
        "/api/mesh/lookup" => {
            json!({"operation": "lookup", "query": query.query, "node": query.node})
        }
        // The mesh file of the named project's checkout, so the selection names it.
        "/api/mesh/file" => {
            let Some(id) = query
                .project
                .as_deref()
                .and_then(|p| serde_json::from_value(json!(p)).ok())
            else {
                return failure(StatusCode::BAD_REQUEST, "invalid_arguments");
            };
            selection.project_id = Some(id);
            selection.project_version = query.version.clone();
            json!({"operation": "file"})
        }
        _ => json!({
            "operation": "impact", "system": query.project, "version": query.version,
            "kind": query.kind, "identity": query.identity, "depth": query.depth,
        }),
    };
    let Some(caller) = runtime_caller(ui, &mut None, original) else {
        return failure(StatusCode::UNAUTHORIZED, "runtime_unavailable");
    };
    let arguments = crate::task_server::request::Arguments {
        selection,
        input: Some(input),
    };
    match ui.source.task_server() {
        Ok(tasks) => tasks
            .read_local(arguments, "mesh_read", &caller, original)
            .await
            .into_response(),
        Err(_) => failure(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}

/// `POST /api/mesh/save` and `/api/mesh/delete`: a person edits the mesh file of the project
/// the selection names; what they save is recorded with the `person` origin.
async fn mesh_write(
    ui: &LocalUi,
    operation: &'static str,
    bytes: &[u8],
    caller: &graphit_auth::Principal,
    original: &RequestContext<'_>,
) -> Response {
    let Ok(mut arguments) = serde_json::from_slice::<crate::task_server::request::Arguments>(bytes)
    else {
        return failure(StatusCode::BAD_REQUEST, "invalid_arguments");
    };
    match arguments.input.as_mut().and_then(Value::as_object_mut) {
        Some(input) if !input.contains_key("origin") => {
            if operation == "mesh_save" {
                input.insert("origin".into(), json!("person"));
            }
        }
        _ => return failure(StatusCode::BAD_REQUEST, "invalid_arguments"),
    }
    match ui.source.task_server() {
        Ok(tasks) => tasks
            .read_local(arguments, operation, caller, original)
            .await
            .into_response(),
        Err(_) => failure(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}

fn dream_status<'a>(
    source: &'a SourceServer,
    bytes: &[u8],
    caller: &'a graphit_auth::Principal,
    original: &'a RequestContext<'a>,
) -> Response {
    use graphit_auth::{Permission, ProjectSelection};
    use graphit_core::{artifact_store::PublicationScope, config::ConfigKey};

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Input {
        selection: crate::task_server::request::Selection,
    }
    let Ok(Input { selection }) = serde_json::from_slice(bytes) else {
        return failure(StatusCode::BAD_REQUEST, "invalid_arguments");
    };
    let read = || -> Result<Value, crate::reference_explorer::Failure> {
        use crate::reference_explorer::Failure;
        let tasks = source.task_server().map_err(|_| Failure::Unavailable)?;
        let snapshot = tasks.record_snapshot().map_err(|_| Failure::Unavailable)?;
        let resources = tasks.record_resources(&snapshot);
        let target = resources.select_exact(&selection)?;
        resources.require_active(target)?;
        let (paths, id, version) = target;
        let project = PublicationScope::project(paths, *id).map_err(Failure::Physical)?;
        let reader = caller.with_project(ProjectSelection {
            scope: &project,
            version,
        })?;
        graphit_auth::authorize(
            &reader,
            Permission::Read(graphit_core::module_settings::Module::Memory),
        )?;
        let installation = &source.0.policy.installation;
        let config = match &source.0.hook {
            Some(hook) => {
                hook.selected_configuration(installation, Some(paths), original.snapshot())
            }
            None => {
                use graphit_core::config::{ConfigSnapshot, ConfigStore};
                (|| {
                    ConfigSnapshot::new(
                        installation.brand(),
                        [
                            ConfigStore::global(installation)?.load()?,
                            ConfigStore::project(paths)?.load()?,
                        ],
                    )
                })()
            }
        }
        .map_err(Failure::Physical)?;
        let configured = crate::foreground_dream::enabled(&config).map_err(Failure::Physical)?;
        let seconds = |key: &str, default| -> Result<u64, Failure> {
            let key = ConfigKey::new(key).map_err(Failure::Physical)?;
            config
                .get::<u64>(&key)
                .map(|value| value.unwrap_or(default))
                .map_err(Failure::Physical)
        };
        let worker_attached = source
            .0
            .human_activity
            .as_ref()
            .map(|activity| activity.read())
            .transpose()
            .map_err(|_| Failure::Unavailable)?
            .as_deref()
            .and_then(Option::as_ref)
            .is_some_and(|(context, activity)| {
                context.id == *id
                    && context.root() == paths.root()
                    && &context.version == version
                    && activity.receiver_count() > 0
            });
        resources.require_active(target)?;
        original.check().map_err(Failure::Physical)?;
        Ok(json!({
            "enabled": configured, "worker_attached": worker_attached,
            "idle_timeout_seconds": seconds("dream.idle_timeout", 7200)?,
            "max_duration_seconds": seconds("dream.max_duration", 600)?,
        }))
    };
    match read() {
        Ok(value) => Json(value).into_response(),
        Err(error) => {
            let (status, code) = error.response();
            failure(status, code)
        }
    }
}
mod api;
mod live;
mod refine;
struct CancelOnDrop(Cancellation);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

#[cfg(test)]
mod tests;
