//! CLI/MCP share one authenticated producer for the complete reconciliation.
use graphit_core::{
    config::{ConfigKey, ConfigSnapshot},
    project_paths::{InstallationPaths, ProjectPaths},
};
use graphit_hub::{
    NativeBinding,
    policy::{HubResourcePolicy, RequestContext},
};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};

pub const TOOL: &str = "graphit_sync";
#[derive(Clone, clap::Args, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Arguments {
    /// Native agent; defaults to the effective Graphit agent configuration.
    #[arg(long)]
    pub agent: Option<NativeBinding>,
    #[arg(long)]
    pub project_dir: Option<PathBuf>,
    #[arg(skip)]
    pub project_version: Option<String>,
}
#[derive(clap::Args)]
pub struct SkillsArguments {
    #[command(subcommand)]
    pub command: SkillsCommand,
}
#[derive(clap::Subcommand)]
pub enum SkillsCommand {
    Sync(crate::managed_roles::client::Selection),
}

pub fn prepare(
    mut input: Arguments,
    config: &ConfigSnapshot,
    project: &ProjectPaths,
    version: Option<String>,
    original: &RequestContext<'_>,
) -> io::Result<rmcp::model::CallToolRequestParams> {
    original.check()?;
    if input.agent.is_none() {
        input.agent = config
            .get::<String>(&ConfigKey::new("agent")?)?
            .map(|value| {
                value
                    .parse()
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))
            })
            .transpose()?;
    }
    input.project_dir = Some(project.root().to_owned());
    input.project_version = version;
    Ok(
        rmcp::model::CallToolRequestParams::new(TOOL).with_arguments(
            serde_json::to_value(input)?
                .as_object()
                .ok_or(io::ErrorKind::InvalidData)?
                .clone(),
        ),
    )
}
pub async fn run(
    prepared: rmcp::model::CallToolRequestParams,
    installation: &InstallationPaths,
    _policy: &HubResourcePolicy,
    original: &RequestContext<'_>,
    output: &mut impl Write,
) -> io::Result<ExitCode> {
    if let Err(error) = crate::hub_publish::call(installation, prepared, original, output).await {
        if let Some(failure) = error.get_ref().and_then(|cause| {
            cause.downcast_ref::<crate::hub_publish::PublicationDeliveryFailure>()
        }) && let Some(result) = &failure.result.structured_content
        {
            serde_json::to_writer(&mut *output, result)?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
        return Err(error);
    }
    Ok(ExitCode::SUCCESS)
}
