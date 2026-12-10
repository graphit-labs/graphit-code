use super::*;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn shipped_assets_have_exact_bytes_mime_head_and_finite_routes() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let stop = CancellationToken::new();
    let shutdown = stop.clone();
    let server = tokio::spawn(async move {
        axum::serve(listener, router())
            .with_graceful_shutdown(shutdown.cancelled_owned())
            .await
            .unwrap();
    });
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .unwrap();
    for (path, bytes, mime) in [
        ("/now", INDEX, "text/html; charset=utf-8"),
        ("/work", INDEX, "text/html; charset=utf-8"),
        (
            "/work/sessions/session-id",
            INDEX,
            "text/html; charset=utf-8",
        ),
        ("/work/tasks/task-id", INDEX, "text/html; charset=utf-8"),
        ("/code", INDEX, "text/html; charset=utf-8"),
        (
            "/code/symbol/k1:abc-def_1",
            INDEX,
            "text/html; charset=utf-8",
        ),
        ("/mesh", INDEX, "text/html; charset=utf-8"),
        ("/memory", INDEX, "text/html; charset=utf-8"),
        (
            "/memory/project/memory-id",
            INDEX,
            "text/html; charset=utf-8",
        ),
        ("/memory/user/memory-id", INDEX, "text/html; charset=utf-8"),
        ("/answers", INDEX, "text/html; charset=utf-8"),
        (
            "/answers/project/answer-id",
            INDEX,
            "text/html; charset=utf-8",
        ),
        ("/answers/user/answer-id", INDEX, "text/html; charset=utf-8"),
        ("/search", INDEX, "text/html; charset=utf-8"),
        ("/docs", INDEX, "text/html; charset=utf-8"),
        ("/docs/page-slug", INDEX, "text/html; charset=utf-8"),
        ("/hub", INDEX, "text/html; charset=utf-8"),
        ("/hub/installed", INDEX, "text/html; charset=utf-8"),
        ("/live", INDEX, "text/html; charset=utf-8"),
        ("/live/session-id", INDEX, "text/html; charset=utf-8"),
        ("/status", INDEX, "text/html; charset=utf-8"),
        ("/logo.svg", LOGO, "image/svg+xml"),
        ("/favicon.svg", FAVICON, "image/svg+xml"),
    ] {
        let response = client.get(format!("{origin}{path}")).send().await.unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], mime);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-cache");
        assert_eq!(
            response.headers()[header::X_CONTENT_TYPE_OPTIONS],
            "nosniff"
        );
        assert_eq!(response.bytes().await.unwrap().as_ref(), bytes);
        let response = client.head(format!("{origin}{path}")).send().await.unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], mime);
        assert!(response.bytes().await.unwrap().is_empty());
    }
    for path in ["/"] {
        let response = client.get(format!("{origin}{path}")).send().await.unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::TEMPORARY_REDIRECT);
        assert_eq!(response.headers()[header::LOCATION], "/now");
    }
    for path in [
        "/api/missing",
        "/auth/missing",
        "/mcp/missing",
        "/task/gantt",
        "/workspace",
        "/now/extra",
        "/work/tasks",
        "/work/tasks/task-id/extra",
        "/code/symbol",
        "/mesh/extra",
        "/memory/project",
        "/memory/project/memory-id/extra",
        "/answers/user",
        "/answers/user/answer-id/extra",
        "/search/extra",
        "/docs/slug/extra",
        "/hub/installed/extra",
        "/status/extra",
        "/api/ast/missing",
        "/assets/missing.css",
    ] {
        let response = client.get(format!("{origin}{path}")).send().await.unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::NOT_FOUND);
        assert!(
            !response
                .headers()
                .get(header::CONTENT_TYPE)
                .is_some_and(|value| value.to_str().unwrap().contains("text/html"))
        );
    }
    assert_eq!(
        client
            .post(format!("{origin}/now"))
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::METHOD_NOT_ALLOWED
    );
    stop.cancel();
    server.await.unwrap();
}
