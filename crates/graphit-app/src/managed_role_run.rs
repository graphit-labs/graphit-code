//! A managed-role run on the active daemon; only its child receives the bearer.
mod context;
use crate::managed_roles::{
    self, CompiledDefinition, InstallRequest, InstallResources, ManagedRoleName,
};
use graphit_ai::agent;
use graphit_auth::{ExternalEffect, Permission, ProjectSelection, RunId, authorize};
use graphit_core::artifact_store::{ArtifactStore, PublicationScope};
use graphit_hub::{native::role_publication, policy::RequestContext};
use serde::{Deserialize, Serialize};
use std::{io, path::Path, time::Instant};
use zeroize::Zeroizing;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RunRequest {
    pub install: InstallRequest,
    pub role: ManagedRoleName,
    pub model: Option<String>,
    pub prompt: String,
}
#[derive(Default, Deserialize, Serialize)]
pub struct RunOutcome {
    pub answer: Option<String>,
    pub run_closed: bool,
    pub failure: Option<String>,
}
/// SDK causes and residual handles stay private to the service owner, never on the wire.
pub struct RunExecution {
    pub outcome: RunOutcome,
    pub cause: Option<io::Error>,
    pub native: Option<Box<dyn std::error::Error + Send + Sync>>,
    pub residual: Option<RunResidual>,
}
pub struct RunResidual {
    pub run: RunId,
}
/// The retained Runtime caller authorizes the native effect; Role tools get only their own run.
pub async fn execute_run(
    resources: InstallResources<'_>,
    credential: &str,
    input: &RunRequest,
    original: &RequestContext<'_>,
) -> RunExecution {
    let binding = input.install.binding.unwrap_or(resources.policy.binding);
    let environment: Vec<_> = std::env::vars_os().collect();
    let found = agent::resolve(binding, &environment, resources.policy.installation.root());
    let Some(program) = found else {
        let reason = if binding.has_driver() {
            crate::agent_service::Unavailable::NotInstalled(binding)
        } else {
            crate::agent_service::Unavailable::NoDriver(binding)
        };
        return RunExecution {
            outcome: RunOutcome {
                failure: Some(reason.message()),
                ..RunOutcome::default()
            },
            cause: Some(io::Error::new(io::ErrorKind::Unsupported, reason.message())),
            native: None,
            residual: None,
        };
    };
    execute_with_program(resources, credential, input, original, &program).await
}
pub(crate) async fn execute_with_program(
    resources: InstallResources<'_>,
    credential: &str,
    input: &RunRequest,
    original: &RequestContext<'_>,
    program: &Path,
) -> RunExecution {
    let mut execution = RunExecution {
        outcome: RunOutcome::default(),
        cause: None,
        native: None,
        residual: None,
    };
    let issuer = resources.auth.issuer();
    let binding = input.install.binding.unwrap_or(resources.policy.binding);
    let setup = (|| -> io::Result<_> {
        let deadline = original.snapshot().required_deadline()?;
        let content = resources.policy.content;
        if resources.modules.len() != resources.projects.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Role project configuration alignment invalid",
            ));
        }
        if input.install.destination != managed_roles::InstallDestination::Project
            || input.prompt.is_empty()
            || input.prompt.len() > content.max_input_bytes
            || !input.install.skill_bundles.is_empty()
            || input
                .model
                .as_ref()
                .is_some_and(|model| model.is_empty() || model.len() > content.max_scalar_bytes)
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let parent = issuer
            .authenticate_runtime(credential)
            .map_err(io::Error::other)?;
        for permission in [
            Permission::External(ExternalEffect::NativeLaunch),
            Permission::Configure,
            Permission::External(ExternalEffect::PublishedFilesystem),
        ] {
            authorize(&parent, permission).map_err(io::Error::other)?;
        }
        let (paths, id, version) =
            managed_roles::select_project(resources.projects, resources.current, &input.install)?;
        let scope = PublicationScope::project(paths, *id)?;

        let mut captured_install = input.install.clone();
        captured_install.project_version = Some(version.version().to_owned());
        let CompiledDefinition {
            name,
            instructions,
            native,
            definition,
            ..
        } = managed_roles::compile_definition(
            Some(paths),
            input.role,
            &captured_install,
            resources.policy,
            &parent,
            issuer,
            original,
        )?;
        let reference = definition.reference().clone();
        let hub = &resources.policy.native_install.hub;
        let store = ArtifactStore::new(scope.clone(), hub.artifacts());
        role_publication::publish_role(
            &store,
            role_publication::RoleDestination::Project(paths.root()),
            native,
            &reference,
            original,
            || original.snapshot().check(),
        )
        .map_err(io::Error::other)?;
        let encoded = Zeroizing::new(
            reference
                .encode(content.max_input_bytes, original)
                .map_err(io::Error::other)?,
        );
        let reference_text = std::str::from_utf8(&encoded)
            .map_err(io::Error::other)?
            .to_owned();
        let selection = serde_json::to_string(&serde_json::json!({
            "project_dir": graphit_core::native_path::NativePath::new(paths.root().to_owned())?,
            "project_id": id,
            "project_version": version.version(),
        }))?;
        let global_key = paths.brand().environment_variable("GLOBAL_DIR")?;
        let global_root = resources
            .policy
            .installation
            .root()
            .to_str()
            .ok_or(io::ErrorKind::InvalidInput)?;
        let executable = std::env::current_exe()?;
        let executable_directory = executable.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let inherited_path = std::env::var_os("PATH");
        let native_path = std::env::join_paths(
            std::iter::once(executable_directory.to_owned())
                .chain(inherited_path.iter().flat_map(std::env::split_paths)),
        )
        .map_err(|cause| io::Error::new(io::ErrorKind::InvalidInput, cause))?;

        let issued = issuer
            .issue_role(
                &parent,
                &definition,
                ProjectSelection {
                    scope: &scope,
                    version,
                },
                &managed_roles::permissions(input.role.role()),
                deadline.saturating_duration_since(std::time::Instant::now()),
            )
            .map_err(io::Error::other)?;
        let (run, bearer) = (issued.run, issued.bearer);
        let mut environment: Vec<_> = std::env::vars_os()
            .filter(|(key, _)| {
                ![
                    "GRAPHIT_ROLE_BEARER",
                    "GRAPHIT_ROLE_REFERENCE",
                    "GRAPHIT_ROLE_SELECTION",
                    "GRAPHIT_ROLE_BINDING",
                ]
                .iter()
                .any(|private| key.as_os_str() == std::ffi::OsStr::new(private))
                    && key.as_os_str() != std::ffi::OsStr::new(global_key.as_str())
                    && key.as_os_str() != std::ffi::OsStr::new("PATH")
            })
            .collect();
        environment.extend([
            (
                "GRAPHIT_ROLE_BEARER".into(),
                bearer.expose_for_transport().into(),
            ),
            (
                "GRAPHIT_ROLE_REFERENCE".into(),
                reference_text.as_str().into(),
            ),
            ("GRAPHIT_ROLE_SELECTION".into(), selection.into()),
            ("GRAPHIT_ROLE_BINDING".into(), binding.as_str().into()),
            (global_key.into(), global_root.into()),
            ("PATH".into(), native_path),
        ]);
        Ok((
            run,
            environment,
            name,
            instructions,
            bearer,
            Zeroizing::new(reference_text),
            reference,
        ))
    })();
    match setup {
        Ok((run, environment, name, instructions, bearer, reference, role_reference)) => {
            let result = async {
                let project = managed_roles::select_project(
                    resources.projects,
                    resources.current,
                    &input.install,
                )?;
                let selected = resources
                    .projects
                    .iter()
                    .position(|candidate| std::ptr::eq(candidate, project))
                    .ok_or(io::ErrorKind::InvalidInput)?;
                let grant = issuer
                    .verify_role(bearer.expose_for_transport())
                    .map_err(io::Error::other)?;
                let prompt = context::prompt(
                    &resources,
                    selected,
                    input,
                    original,
                    role_reference.role(),
                    &grant,
                )
                .await?;
                original.snapshot().check()?;
                // The role's own Graphit credential reaches its tools through `graphit mcp
                // --role`; the agent runs the published role profile where it has one.
                let mcp = agent::McpServer {
                    command: std::env::current_exe()?,
                    args: vec!["mcp".into(), "--role".into()],
                    env: environment
                        .iter()
                        .filter(|(key, _)| {
                            key.to_str().is_some_and(|key| {
                                key.starts_with("GRAPHIT_ROLE_") || key.ends_with("GLOBAL_DIR")
                            })
                        })
                        .map(|(key, value)| {
                            (
                                key.to_string_lossy().into_owned(),
                                value.to_string_lossy().into_owned(),
                            )
                        })
                        .collect(),
                };
                let launch = agent::Launch {
                    binding,
                    program: program.to_owned(),
                    cwd: project.0.root().to_owned(),
                    environment,
                    access: agent::Access::Write,
                    model: input.model.clone(),
                    resume: None,
                    instructions: Some(instructions.clone()),
                    mcp: Some(mcp),
                    tools: None,
                    agent: Some(name.clone()),
                    limits: crate::agent_service::AgentService::limits(),
                };
                agent::run(&launch, &prompt, original.snapshot(), &mut |_| Ok(()))
                    .await
                    .map_err(io::Error::from)
            }
            .await;
            match result {
                Ok(outcome) => {
                    execution.outcome.answer = Some(
                        outcome
                            .answer
                            .replace(bearer.expose_for_transport(), "[redacted]")
                            .replace(reference.as_str(), "[redacted]"),
                    );
                }
                Err(error) => {
                    execution.outcome.failure = Some(format!("the role run failed: {error}"));
                    execution.cause = Some(error);
                }
            }
            execution.residual = Some(RunResidual { run });
        }
        Err(error) => {
            execution.cause = Some(error);
        }
    }
    if let Some(mut residual) = execution.residual.take() {
        let (closed, cause) = residual
            .close(resources.auth, resources.policy.timeout)
            .await;
        if let Some(cause) = cause {
            execution.cause.get_or_insert(cause);
        }
        execution.outcome.run_closed = closed;
        if !closed {
            execution.residual = Some(residual);
        }
    }
    if let Some(cause) = &execution.cause {
        execution.outcome.answer = None;
        execution.outcome.failure = Some(format!("managed role operation failed: {cause}"));
    }
    execution
}

impl RunResidual {
    pub(crate) async fn close(
        &mut self,
        auth: &graphit_daemon::auth_startup::DaemonAuth,
        timeout: std::time::Duration,
    ) -> (bool, Option<io::Error>) {
        if Instant::now().checked_add(timeout).is_none() {
            return (false, Some(io::ErrorKind::InvalidInput.into()));
        }
        let mut first = None;
        let closed = auth.issuer().close_run(self.run).map_err(io::Error::other);
        let known = closed.is_ok();
        if let Err(cause) = closed {
            first.get_or_insert(cause);
        }
        (known, first)
    }
}
