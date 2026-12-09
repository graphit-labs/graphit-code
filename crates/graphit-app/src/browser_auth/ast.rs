//! Cookie-authenticated AST reads with separate, fresh PROJECT authorization.
use super::*;
use crate::graph_server::{BrowserOperation, GraphServer};
use axum::body::Bytes;
use graphit_auth::broker::project_access::BrokerProjectAccess;
use graphit_hub::policy::RequestContext;

#[derive(Clone)]
pub(super) struct Routes {
    pub(super) sessions: BrowserAuth,
    pub(super) graphs: GraphServer,
    pub(super) sources: crate::source_server::SourceServer,
    pub(super) backend: Arc<BrokerProjectAccess>,
}
pub(super) fn router(
    sessions: BrowserAuth,
    sources: crate::source_server::SourceServer,
    backend: Arc<BrokerProjectAccess>,
) -> Router {
    let graphs = sources.graph_server();
    Router::new()
        .route("/api/ast/contexts", post(contexts))
        .route("/api/ast/imports", post(imports))
        .route("/api/ast/imported/schema", post(imported_schema))
        .route("/api/ast/imported/query", post(imported_query))
        .route("/api/ast/imported/sample", post(imported_sample))
        .route(
            "/api/ast/imported/neighborhood",
            post(imported_neighborhood),
        )
        .route("/api/ast/imported/reach", post(imported_reach))
        .route("/api/ast/imported/source", post(imported_source))
        .route("/api/ast/source", post(source))
        .route("/api/ast/search", post(search))
        .route("/api/ast/imported/search", post(imported_search))
        .route("/api/ast/query", post(query))
        .route("/api/ast/schema", post(schema))
        .route("/api/ast/sample", post(sample))
        .route("/api/ast/neighborhood", post(neighborhood))
        .route("/api/ast/reach", post(reach))
        .route("/api/ast/symbol", post(symbol))
        .route("/api/ast/impact", post(impact))
        .layer(DefaultBodyLimit::max(
            graphs.browser_policy().0.content.max_input_bytes,
        ))
        .layer(axum::middleware::map_response(private_response_async))
        .with_state(Routes {
            sessions,
            graphs,
            sources,
            backend,
        })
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
    body: Bytes,
    operation: BrowserOperation,
    cancellation: &Cancellation,
    deadline: Instant,
) -> Result<Response, Failure> {
    let shared = &routes.sessions.0;
    let original = RequestContext::new(
        routes.graphs.browser_policy().0.content,
        cancellation,
        deadline,
    )
    .map_err(|_| Failure::Invalid)?;
    let result = async {
        let principal = shared
            .principal(entry, routes.sources.issuer(), original.snapshot())
            .await?;
        let output = routes
            .graphs
            .read_broker(
                body,
                operation,
                &principal,
                &routes.backend,
                &routes.sources,
                &original,
            )
            .await;
        original
            .snapshot()
            .check()
            .map_err(|_| Failure::Unavailable)?;
        if entry.cancelled.is_cancelled()
            || entry.expires <= Instant::now()
            || shared.stop.is_cancelled()
        {
            return Err(Failure::Unauthorized);
        }
        Ok(output)
    }
    .await;
    if let Err(error) = &result
        && session::invalidates(error)
    {
        shared.invalidate(id, entry).await;
    }
    result
}
pub(super) async fn read(
    routes: Routes,
    jar: CookieJar,
    headers: HeaderMap,
    body: Bytes,
    operation: BrowserOperation,
) -> Response {
    let shared = &routes.sessions.0;
    if let Err(error) = shared.origin(&headers) {
        return error.into_response();
    }
    let media = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next());
    if media != Some("application/json") {
        return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
    }
    let (id, entry) = match shared.session(&jar).await {
        Ok(value) => value,
        Err(error) => return (shared.clear(jar, false), error).into_response(),
    };
    let (policy, graph_stop) = routes.graphs.browser_policy();
    let Some(deadline) = Instant::now().checked_add(policy.timeout) else {
        return Failure::Invalid.into_response();
    };
    let graph_stop = graph_stop.clone();
    let cancellation = Cancellation::default();
    let _cancel_on_drop = CancelOnDrop(cancellation.clone());
    let (send, receive) = oneshot::channel();
    {
        let mut jobs = shared.jobs.lock().await;
        while jobs.try_join_next().is_some() {}
        if shared.stop.is_cancelled() || graph_stop.is_cancelled() {
            return Failure::Unavailable.into_response();
        }
        let routes = routes.clone();
        let entry = entry.clone();
        let cancellation = cancellation.clone();
        let id = id.clone();
        jobs.spawn(async move {
            let result = execute(
                &routes,
                &entry,
                &id,
                body,
                operation,
                &cancellation,
                deadline,
            )
            .await;
            let _ = send.send(result);
        });
    }
    let result = tokio::select! {
        result = receive => result.unwrap_or(Err(Failure::Unavailable)),
        () = shared.stop.cancelled() => Err(Failure::Unavailable),
        () = graph_stop.cancelled() => Err(Failure::Unavailable),
        () = tokio::time::sleep_until(deadline.into()) => Err(Failure::Unavailable),
    };
    if entry.cancelled.is_cancelled() {
        shared.invalidate(&id, &entry).await;
        return (shared.clear(jar, false), result.into_response()).into_response();
    }
    result.into_response()
}
macro_rules! route {
    ($name:ident, $operation:expr) => {
        async fn $name(
            State(routes): State<Routes>,
            jar: CookieJar,
            headers: HeaderMap,
            body: Result<Bytes, axum::extract::rejection::BytesRejection>,
        ) -> Response {
            match body {
                Ok(body) => read(routes, jar, headers, body, $operation).await,
                Err(error) => error.into_response(),
            }
        }
    };
}
route!(contexts, BrowserOperation::Contexts);
route!(query, BrowserOperation::Query);
route!(schema, BrowserOperation::Schema);
route!(sample, BrowserOperation::Sample);
route!(neighborhood, BrowserOperation::Neighborhood);
route!(reach, BrowserOperation::Reach);
route!(imports, BrowserOperation::Imports);
route!(
    imported_schema,
    BrowserOperation::Imported(crate::graph_server::Operation::Schema)
);
route!(
    imported_query,
    BrowserOperation::Imported(crate::graph_server::Operation::Query)
);
route!(
    imported_sample,
    BrowserOperation::Imported(crate::graph_server::Operation::Sample)
);
route!(
    imported_neighborhood,
    BrowserOperation::Imported(crate::graph_server::Operation::Neighborhood)
);
route!(
    imported_reach,
    BrowserOperation::Imported(crate::graph_server::Operation::Reach)
);
route!(imported_source, BrowserOperation::ImportedSource);

async fn source(
    State(routes): State<Routes>,
    jar: CookieJar,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    read(routes, jar, headers, body, BrowserOperation::Source).await
}

route!(search, BrowserOperation::Search);
route!(imported_search, BrowserOperation::ImportedSearch);

/// One symbol by key, and what reaches it, through the same per-request Broker decisions as
/// the graph reads they are built from.
async fn symbol(
    State(routes): State<Routes>,
    jar: CookieJar,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let run = reach_runner(&routes, &jar, &headers);
    crate::ast_symbol::symbol(&body, run).await
}
async fn impact(
    State(routes): State<Routes>,
    jar: CookieJar,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let run = reach_runner(&routes, &jar, &headers);
    crate::ast_symbol::impact(&body, run).await
}
fn reach_runner(
    routes: &Routes,
    jar: &CookieJar,
    headers: &HeaderMap,
) -> impl Fn(
    serde_json::Value,
) -> std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<serde_json::Value, Box<Response>>> + Send>,
> {
    let (routes, jar, headers) = (routes.clone(), jar.clone(), headers.clone());
    move |value| {
        let (routes, jar, headers) = (routes.clone(), jar.clone(), headers.clone());
        Box::pin(async move {
            let operation = BrowserOperation::Reach;
            let limit = routes.graphs.browser_policy().0.content.max_output_bytes;
            let response = read(
                routes,
                jar,
                headers,
                Bytes::from(value.to_string()),
                operation,
            )
            .await;
            if !response.status().is_success() {
                return Err(Box::new(response));
            }
            let bytes = axum::body::to_bytes(response.into_body(), limit)
                .await
                .map_err(|_| {
                    Box::new(crate::ast_symbol::failure(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "response_limit",
                    ))
                })?;
            serde_json::from_slice(&bytes).map_err(|_| {
                Box::new(crate::ast_symbol::failure(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "ast_unavailable",
                ))
            })
        })
    }
}
