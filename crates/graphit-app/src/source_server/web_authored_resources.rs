//! Read authored Resources for a Web user allowed to read the live PROJECT's Hub.
use super::SourceServer;
use crate::authored_resources::inputs::Query;
use graphit_auth::{
    Permission, Principal, ProjectSelection, broker::project_access::BrokerProjectAccess,
};
use graphit_core::{artifact_store::PublicationScope, module_settings::Module};
use graphit_hub::policy::RequestContext;
use std::io;
fn denied(error: impl std::error::Error + Send + Sync + 'static) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, error)
}

impl SourceServer {
    pub(crate) async fn web_authored_resource(
        &self,
        caller: &Principal,
        backend: &BrokerProjectAccess,
        original: &RequestContext<'_>,
        query: Query,
    ) -> io::Result<Vec<u8>> {
        let state = &self.0;
        let policy = &state.policy.native_install.hub;
        query.validate(policy)?;
        original.check()?;
        let projects = state.live_projects.snapshot()?;
        let (project_id, project_version) = query.selection();
        let selection = crate::task_server::request::Selection {
            project_dir: None,
            project_id: Some(project_id),
            project_version: Some(project_version.into()),
        };
        let index = selection.select(&projects.projects, 0).map_err(|code| {
            io::Error::from(if code == "selection_ambiguous" {
                io::ErrorKind::AlreadyExists
            } else {
                io::ErrorKind::NotFound
            })
        })?;
        let (paths, id, version) = projects
            .projects
            .get(index)
            .ok_or(io::ErrorKind::NotFound)?;
        let scope = PublicationScope::project(paths, *id)?;

        state
            .auth
            .issuer()
            .broker_project(
                caller,
                backend,
                ProjectSelection {
                    scope: &scope,
                    version,
                },
                Permission::Read(Module::Hub),
                original,
            )
            .await
            .map_err(denied)?;
        let mut before = || -> io::Result<()> {
            original.check()?;
            if state.stop.is_cancelled() {
                return Err(io::ErrorKind::NotConnected.into());
            }
            if !state.live_projects.is_active(paths, *id, version)? {
                return Err(io::ErrorKind::NotFound.into());
            }
            Ok(())
        };
        before()?;
        crate::authored_resources::read((paths, *id), &scope, query, policy, original, &mut before)
    }
}
