//! Role `search`: the run's project only (a role has no USER scope). Each leg is the Role
//! catalogue call of its entry with the run's own credential, so a leg the role's grant does
//! not cover is skipped.
use super::*;
use crate::agent_catalog::{Entry, Surface};
use crate::unified_search::{self as search, Caller, Leg, Scope};
use futures_util::future::BoxFuture;
use serde_json::Map;

struct RoleLegs<'a> {
    server: &'a RoleToolServer,
    headers: &'a HeaderMap,
    transport: CancellationToken,
    grant: Option<Principal>,
    version: Option<String>,
}
impl Caller for RoleLegs<'_> {
    fn skip(&self, leg: Leg) -> Option<&'static str> {
        let entry = leg.entry();
        if leg.scope == Scope::User || !entry.on(Surface::Role) {
            return Some("unavailable");
        }
        match &self.grant {
            Some(grant) if !entry.need.granted(grant) => Some("permission"),
            _ => None,
        }
    }
    fn version(&self) -> Option<String> {
        self.version.clone()
    }
    fn call(
        &self,
        entry: &'static Entry,
        args: Map<String, Value>,
    ) -> BoxFuture<'_, Result<Value, Value>> {
        Box::pin(async move {
            let credential = Credential::read(self.headers, &self.server.0.task)
                .map_err(|code| json!({"code": code}))?;
            let result = self
                .server
                .dispatch_entry(
                    entry,
                    args,
                    self.headers,
                    credential,
                    self.transport.clone(),
                )
                .await;
            let value = result.structured_content.unwrap_or(Value::Null);
            if result.is_error == Some(true) {
                Err(value)
            } else {
                Ok(value)
            }
        })
    }
}

impl RoleToolServer {
    /// The role's grant for the selected project and that project's version.
    fn search_grant(
        &self,
        project: Option<Value>,
        headers: &HeaderMap,
        credential: &Credential,
    ) -> Result<(Principal, String), &'static str> {
        let selection = self.selection(project, headers)?;
        let snapshot = self
            .0
            .live_projects
            .snapshot()
            .map_err(|_| "selection_unavailable")?;
        let current = snapshot.current.ok_or("selection_unavailable")?;
        let index = selection
            .select(&snapshot.projects, current)
            .map_err(|_| "selection_unavailable")?;
        let selected = &snapshot.projects[index];
        require_active(&self.0, selected).map_err(|_| "selection_unavailable")?;
        let (paths, id, version) = selected;
        let project =
            PublicationScope::project(paths, *id).map_err(|_| "project_capture_failed")?;
        let grant = role_principal(
            &self.0,
            credential,
            ProjectSelection {
                scope: &project,
                version,
            },
        )
        .map_err(|_| "authentication_or_permission_denied")?;
        Ok((grant, version.version().to_owned()))
    }
}

pub(super) async fn run(
    server: &RoleToolServer,
    args: Map<String, Value>,
    headers: &HeaderMap,
    credential: &Credential,
    transport: CancellationToken,
) -> CallToolResult {
    let request = match search::Request::parse(&args, jiff::Timestamp::now()) {
        Ok(request) => request,
        Err(code) => return failed(code),
    };
    if !matches!(&credential.origin, Origin::Role) {
        return failed("role_credential_required");
    }
    let (grant, version) = match server.search_grant(
        request.project.clone().map(Value::from),
        headers,
        credential,
    ) {
        Ok((grant, version)) => (Some(grant), Some(version)),
        Err(code) => return failed(code),
    };
    let legs = RoleLegs {
        server,
        headers,
        transport,
        grant,
        version,
    };
    let deadline = Instant::now() + server.0.task.timeout;
    crate::mcp_output::typed(search::run(&legs, &request, deadline).await)
}
