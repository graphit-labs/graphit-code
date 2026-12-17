//! Which routes each listener serves when the web UI has its own (`ui.port`): the MCP listener
//! serves the machine surface (MCP, the CLI's and the Git hooks' routes, role tools, the native
//! graph, task and Now routes and OAuth metadata), the UI listener everything else (pages, `/auth`
//! and the browser APIs). Both answer the probes. Without `ui.port` one listener serves all.
use axum::{
    Router,
    extract::{Request, State},
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse, Response},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Surface {
    /// MCP clients, the CLI and agents (`mcp.port`).
    Machine,
    /// The browser (`ui.port`).
    Browser,
}

pub(super) fn restrict(router: Router, surface: Surface) -> Router {
    router.layer(axum::middleware::from_fn_with_state(surface, guard))
}

async fn guard(State(surface): State<Surface>, request: Request, next: Next) -> Response {
    if serves(surface, request.uri().path()) {
        next.run(request).await
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

fn serves(surface: Surface, path: &str) -> bool {
    if path == super::probes::LIVENESS || path == super::probes::READINESS {
        return true;
    }
    machine(path) == (surface == Surface::Machine)
}

fn machine(path: &str) -> bool {
    let under = |prefix: &str| {
        path.strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    under("/mcp")
        || under("/admin")
        || under("/roles")
        || under("/.well-known")
        || under("/api/graphs")
        || under("/api/tasks/native")
        || path == "/api/now/subscribe"
        || path == crate::git_records::ROUTE
}

#[cfg(test)]
mod tests {
    use super::{Surface, serves};

    #[test]
    fn each_listener_serves_its_own_surface_and_both_answer_probes() {
        for path in [
            "/mcp",
            "/mcp/",
            "/admin/mcp",
            "/admin/daemon",
            "/admin/projects",
            "/roles/scout",
            "/.well-known/oauth-protected-resource/mcp",
            "/api/graphs/project/query",
            "/api/tasks/native/get",
            "/api/now/subscribe",
            // What the CLI and the Git hooks call on the discovered (MCP) address.
            crate::admin_auth::ROUTE,
            crate::daemon_control::ROUTE,
            crate::foreground_project_control::ROUTE,
            crate::git_records::ROUTE,
            crate::managed_roles::http::ROUTE,
            crate::managed_roles::http::RUN_ROUTE,
            crate::native_install_http::ROUTE,
            crate::project_coordinator_install::ROUTE,
            crate::project_hook_install::ROUTE,
        ] {
            assert!(serves(Surface::Machine, path), "{path}");
            assert!(!serves(Surface::Browser, path), "{path}");
        }
        for path in [
            "/",
            "/work",
            "/favicon.svg",
            "/auth/login",
            "/api/capabilities",
            "/api/search",
            "/api/now/web/subscribe",
            "/api/live/sessions/a/turns/b/mcp",
            "/api/answers/refine/t/mcp",
            "/mcpx",
            "/administration",
        ] {
            assert!(serves(Surface::Browser, path), "{path}");
            assert!(!serves(Surface::Machine, path), "{path}");
        }
        for path in ["/healthz", "/readyz"] {
            assert!(serves(Surface::Machine, path) && serves(Surface::Browser, path));
        }
    }

    #[tokio::test]
    async fn split_listeners_route_each_request_to_its_surface() {
        use super::super::test_fixture as support;
        use graphit_core::{brand::Brand, file_lock::Cancellation};
        use graphit_hub::{NativeBinding, policy::RequestContext};
        use std::time::{Duration, Instant};

        let fixture = support::fixture(&[], Brand::default(), NativeBinding::Codex);
        let reserve = || {
            graphit_core::tcp_listener::reserve(
                graphit_core::tcp_listener::Options {
                    address: std::net::Ipv4Addr::LOCALHOST.into(),
                    ports: graphit_core::tcp_listener::PortSelection::Ephemeral,
                    timeout: Duration::from_secs(5),
                },
                &Cancellation::default(),
            )
            .unwrap()
        };
        let (mcp, ui) = (reserve(), reserve());
        let (machine, browser) = (
            format!("http://{}", mcp.address()),
            format!("http://{}", ui.address()),
        );
        let server = fixture.server.clone();
        let serving = tokio::spawn(async move {
            server
                .serve_composed(mcp, Some(ui), crate::foreground_ui::router(), None)
                .await
        });
        let client = crate::source_server::test_http_client();
        let get = |url: String| {
            let client = client.clone();
            async move { client.get(url).send().await.unwrap().status().as_u16() }
        };
        assert_eq!(get(format!("{browser}/favicon.svg")).await, 200);
        assert_eq!(get(format!("{machine}/favicon.svg")).await, 404);
        for base in [&machine, &browser] {
            assert_eq!(get(format!("{base}/healthz")).await, 200, "{base}");
            assert_eq!(get(format!("{base}/readyz")).await, 200, "{base}");
        }
        let post = |url: String| {
            let client = client.clone();
            async move {
                client
                    .post(url)
                    .header("content-type", "application/json")
                    .header("accept", "application/json, text/event-stream")
                    .body("{}")
                    .send()
                    .await
                    .unwrap()
                    .status()
                    .as_u16()
            }
        };
        assert_eq!(post(format!("{browser}/mcp")).await, 404);
        assert_ne!(post(format!("{machine}/mcp")).await, 404);

        fixture.server.0.stop.cancel();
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
