//! Catalogue calls from Broker users over web MCP. The Broker-mode record path decides each
//! project per module, exactly as for the web UI; nothing here grants access by itself.
use super::*;
use axum::response::IntoResponse;

impl SourceServer {
    pub(super) async fn call_broker(
        &self,
        call: CallToolRequestParams,
        caller: &mcp_oauth::BrokerCaller,
        cancelled: tokio_util::sync::CancellationToken,
    ) -> CallToolResult {
        let failure = |code: &str| crate::mcp_output::error(code, code.replace('_', " "));
        if !crate::task_server::browser::broker_tools::TOOLS.contains(&call.name.as_ref()) {
            return failure("tool_unavailable_for_broker_callers");
        }
        let Some(oauth) = self.0.mcp_oauth.as_ref() else {
            return failure("broker_sign_in_unavailable");
        };
        let principal = match oauth.principal(self.0.auth.issuer(), caller) {
            Ok(principal) => principal,
            Err(_) => return failure("broker_identity_denied"),
        };
        let Ok(tasks) = self.task_server() else {
            return failure("record_service_unavailable");
        };
        let cancel = Cancellation::default();
        let deadline = Instant::now() + self.0.policy.timeout;
        let Ok(original) = RequestContext::new(self.0.policy.content, &cancel, deadline) else {
            return failure("request_cancelled_or_expired");
        };
        let work = tasks.broker_tool(
            &call.name,
            call.arguments.unwrap_or_default(),
            &principal,
            oauth.backend(),
            &original,
        );
        let response = tokio::select! {
            result = work => match result {
                Ok(output) => output.into_response(),
                Err(error) => error.into_response(),
            },
            () = cancelled.cancelled() => return failure("request_cancelled"),
            () = self.0.stop.cancelled() => return failure("service_stopped"),
        };
        let status = response.status();
        let Ok(bytes) =
            axum::body::to_bytes(response.into_body(), self.0.policy.content.max_output_bytes)
                .await
        else {
            return failure("result_limit");
        };
        let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
            return failure("invalid_record_response");
        };
        if status.is_success() {
            crate::mcp_output::typed(value)
        } else {
            crate::mcp_output::typed_error(value)
        }
    }
}
