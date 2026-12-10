//! Fixed, shipped Vite assets for the local and Broker UI on the Foreground listener.
use axum::{
    Router,
    http::header,
    response::{IntoResponse, Redirect, Response},
    routing::get,
};

const INDEX: &[u8] = include_bytes!("../assets/ui/index.html");
const LOGO: &[u8] = include_bytes!("../assets/ui/logo.svg");
const FAVICON: &[u8] = include_bytes!("../assets/ui/favicon.svg");

/// Where the browser lands: the Now page.
pub(crate) const ENTRY: &str = "/now";

/// The app's pages. Anything else is a 404, never the page.
pub(crate) fn router() -> Router {
    Router::new()
        .route("/", get(entry))
        .route("/now", get(index))
        .route("/work", get(index))
        .route("/work/sessions/{session_id}", get(index))
        .route("/work/tasks/{task_id}", get(index))
        .route("/code", get(index))
        .route("/code/symbol/{entity_key}", get(index))
        .route("/mesh", get(index))
        .route("/memory", get(index))
        .route("/memory/{scope}/{memory_id}", get(index))
        .route("/answers", get(index))
        .route("/answers/{scope}/{answer_id}", get(index))
        .route("/search", get(index))
        .route("/docs", get(index))
        .route("/docs/{slug}", get(index))
        .route("/hub", get(index))
        .route("/hub/{section}", get(index))
        .route("/live", get(index))
        .route("/live/{session_id}", get(index))
        .route("/status", get(index))
        .route("/logo.svg", get(logo))
        .route("/favicon.svg", get(favicon))
}

async fn entry() -> Redirect {
    Redirect::temporary(ENTRY)
}
fn asset(bytes: &'static [u8], mime: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, mime),
            (header::CACHE_CONTROL, "no-cache"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        bytes,
    )
        .into_response()
}
async fn index() -> Response {
    asset(INDEX, "text/html; charset=utf-8")
}
async fn logo() -> Response {
    asset(LOGO, "image/svg+xml")
}
async fn favicon() -> Response {
    asset(FAVICON, "image/svg+xml")
}

#[cfg(test)]
mod tests;
