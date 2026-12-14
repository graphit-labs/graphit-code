//! Unauthenticated liveness and readiness probes for monitors, load balancers and orchestrators.
//! They are merged after the UI origin and MCP OAuth layers, so any Host may reach them, and
//! they disclose nothing beyond a status word.
use super::SourceServer;
use axum::{
    Json, Router,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};

pub(super) const LIVENESS: &str = "/healthz";
pub(super) const READINESS: &str = "/readyz";

pub(super) fn router(server: SourceServer) -> Router {
    Router::new()
        .route(LIVENESS, get(|| async { answer(StatusCode::OK, "ok") }))
        .route(
            READINESS,
            get(move || {
                let server = server.clone();
                async move { readiness(&server) }
            }),
        )
}

/// Ready while the daemon admits work and its project selection is readable.
fn readiness(server: &SourceServer) -> Response {
    if server.0.stop.is_cancelled() {
        return answer(StatusCode::SERVICE_UNAVAILABLE, "stopping");
    }
    match server.0.live_projects.snapshot() {
        Ok(_) => answer(StatusCode::OK, "ready"),
        Err(_) => answer(StatusCode::SERVICE_UNAVAILABLE, "projects_unavailable"),
    }
}

fn answer(status: StatusCode, word: &'static str) -> Response {
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Json(serde_json::json!({ "status": word })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::super::test_fixture as support;
    use graphit_core::{brand::Brand, file_lock::Cancellation};
    use graphit_hub::{NativeBinding, policy::RequestContext};
    use serde_json::{Value, json};
    use std::time::{Duration, Instant};

    #[tokio::test]
    async fn probes_answer_any_host_without_credentials_and_readiness_ends_with_stop() {
        let fixture = support::fixture(&[], Brand::default(), NativeBinding::Codex);
        let listener = graphit_core::tcp_listener::reserve(
            graphit_core::tcp_listener::Options {
                address: std::net::Ipv4Addr::LOCALHOST.into(),
                ports: graphit_core::tcp_listener::PortSelection::Ephemeral,
                timeout: Duration::from_secs(5),
            },
            &Cancellation::default(),
        )
        .unwrap();
        let base = format!("http://{}", listener.address());
        let server = fixture.server.clone();
        let serving = tokio::spawn(async move { server.serve(listener).await });
        let client = crate::source_server::test_http_client();
        for (path, word) in [(super::LIVENESS, "ok"), (super::READINESS, "ready")] {
            // A load balancer's Host is neither loopback nor the public origin.
            let response = client
                .get(format!("{base}{path}"))
                .header("host", "10.0.0.7:8081")
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 200, "{path}");
            assert_eq!(response.headers()["cache-control"], "no-store", "{path}");
            assert_eq!(
                response.json::<Value>().await.unwrap(),
                json!({ "status": word }),
                "{path}"
            );
        }
        // The MCP endpoint keeps refusing that Host.
        let mcp = client
            .post(format!("{base}/mcp"))
            .header("host", "10.0.0.7:8081")
            .send()
            .await
            .unwrap();
        assert_ne!(mcp.status(), 200);

        fixture.server.0.stop.cancel();
        let stopped = super::readiness(&fixture.server);
        assert_eq!(stopped.status(), 503);
        let body = axum::body::to_bytes(stopped.into_body(), 1024)
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap(),
            json!({ "status": "stopping" })
        );
        tokio::time::timeout(Duration::from_secs(30), serving)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let cancellation = Cancellation::default();
        let request = RequestContext::new(
            fixture.server.0.policy.content,
            &cancellation,
            Instant::now() + Duration::from_secs(5),
        )
        .unwrap();
        fixture.auth.remove_runtime(request.snapshot()).unwrap();
    }
}
