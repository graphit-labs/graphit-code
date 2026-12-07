//! CLI inputs for the same authenticated Hub FILE tools exposed by Source.
use graphit_core::project_identity::ProjectId;
use graphit_hub::{
    ArtifactId, ArtifactType, ConcreteVersion, NativeBinding,
    policy::{HubResourcePolicy, RequestContext},
};
use rmcp::model::CallToolRequestParams;
use serde::{Deserialize, Serialize};
use std::{io, path::PathBuf};

#[derive(Clone, Copy, clap::ValueEnum, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Skill,
    Command,
    Workflow,
    Agent,
    Rule,
    Mcp,
    Language,
    Power,
    Hook,
}
impl Kind {
    pub(crate) fn artifact_type(self) -> ArtifactType {
        match self {
            Self::Skill => ArtifactType::Skill,
            Self::Command => ArtifactType::Command,
            Self::Workflow => ArtifactType::Workflow,
            Self::Agent => ArtifactType::Agent,
            Self::Rule => ArtifactType::Rule,
            Self::Mcp => ArtifactType::Mcp,
            Self::Language => ArtifactType::Language,
            Self::Power => ArtifactType::Power,
            Self::Hook => ArtifactType::Hook,
        }
    }
}
#[derive(Clone, Copy, clap::ValueEnum, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    Broker,
    Standalone,
}

#[derive(clap::Args, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteArguments {
    #[arg(long, value_enum, default_value = "broker")]
    pub transport: Transport,
    #[arg(long)]
    pub provider: String,
    /// Explicit standalone transport profile. Omit only for unsigned standalone S3.
    #[arg(long)]
    pub profile: Option<String>,
    /// Explicit Native identity for standalone ACLs; does not select S3 credentials.
    #[arg(long)]
    pub identity_provider: Option<String>,
    #[arg(long)]
    pub producer: String,
    #[arg(long, value_enum)]
    #[serde(rename = "artifact_type")]
    pub kind: Kind,
    #[arg(long)]
    pub id: String,
    #[arg(long, default_value = "latest")]
    pub version: String,
    /// Treat a numeric version as a literal rather than a stable release prefix.
    #[arg(long)]
    pub exact: bool,
}
impl RemoteArguments {
    pub(crate) fn validate(&self, policy: &HubResourcePolicy) -> io::Result<()> {
        let limit = policy.content().max_scalar_bytes;
        for text in std::iter::once(self.provider.as_str())
            .chain(self.profile.as_deref())
            .chain(self.identity_provider.as_deref())
        {
            if text.is_empty()
                || text.trim() != text
                || text.len() > limit
                || text.chars().any(char::is_control)
            {
                return Err(io::ErrorKind::InvalidInput.into());
            }
        }
        if matches!(self.transport, Transport::Broker)
            && (self.profile.is_some() || self.identity_provider.is_some())
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.producer
            .parse::<ProjectId>()
            .map_err(io::Error::other)?;
        ArtifactId::new(&self.id, policy.projection()).map_err(io::Error::other)?;
        ConcreteVersion::new(&self.version, policy.projection()).map_err(io::Error::other)?;
        Ok(())
    }
}

/// Physical PROJECT publication mode; this does not select a NativeRoot installer.
#[derive(Clone, Copy, Debug, Eq, PartialEq, clap::ValueEnum, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PhysicalMode {
    Copy,
}
fn present_mode<'de, D: serde::Deserializer<'de>>(
    value: D,
) -> Result<Option<PhysicalMode>, D::Error> {
    PhysicalMode::deserialize(value).map(Some)
}

#[derive(clap::Args, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InstallArguments {
    #[command(flatten)]
    pub selection: RemoteArguments,
    #[arg(long)]
    pub global: bool,
    #[arg(long)]
    pub project_dir: Option<PathBuf>,
    #[arg(skip)]
    pub project_version: Option<String>,
    #[arg(long = "agent")]
    pub binding: Option<NativeBinding>,
    #[arg(long)]
    pub alias: Option<String>,
    #[arg(long)]
    pub entry_name: Option<String>,
    /// PROJECT installation mode. The checkout receives a copy.
    #[arg(long, value_enum)]
    #[serde(
        default,
        deserialize_with = "present_mode",
        skip_serializing_if = "Option::is_none"
    )]
    pub mode: Option<PhysicalMode>,
}

/// A captured installation target. An omitted selector updates its remote entries.
#[derive(clap::Args, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateAllArguments {
    #[arg(long)]
    pub global: bool,
    #[arg(long)]
    pub project_dir: Option<PathBuf>,
    #[arg(skip)]
    pub project_version: Option<String>,
    #[arg(long = "agent")]
    pub binding: Option<NativeBinding>,
    #[arg(long)]
    pub identity_provider: Option<String>,
}

/// Refresh all recorded installations without choosing a new release.
pub fn prepare_sync(
    arguments: &UpdateAllArguments,
    project_version: Option<&str>,
    _policy: &HubResourcePolicy,
    original: &RequestContext<'_>,
) -> io::Result<CallToolRequestParams> {
    if arguments.global
        && (arguments.project_dir.is_some()
            || arguments.project_version.is_some()
            || project_version.is_some()
            || arguments.binding.is_some())
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut value = serde_json::to_value(arguments).map_err(io::Error::other)?;
    if let Some(version) = project_version {
        value["project_version"] = version.into();
    }
    prepare("graphit_hub_sync", value, original)
}

#[derive(clap::Args, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InstalledContentArguments {
    #[arg(long, value_enum)]
    #[serde(rename = "artifact_type")]
    pub kind: Kind,
    #[arg(long)]
    pub id: String,
    /// Exact installed artifact version; required when a global ID has multiple versions.
    #[arg(long)]
    pub version: Option<String>,
    /// Explicit verified Native identity for a stored standalone origin.
    #[arg(long)]
    pub identity_provider: Option<String>,
    #[arg(long)]
    pub global: bool,
    #[arg(long)]
    pub project_dir: Option<PathBuf>,
    #[arg(skip)]
    pub project_version: Option<String>,
    #[arg(long = "agent")]
    pub binding: Option<NativeBinding>,
    /// Relative file in a directory artifact; omit for a projected single file.
    #[arg(long)]
    pub path: Option<String>,
}
#[derive(clap::Args, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteContentArguments {
    #[command(flatten)]
    pub selection: RemoteArguments,
    #[arg(long)]
    pub path: String,
}

#[derive(clap::Args, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ListArguments {
    #[arg(long)]
    pub global: bool,
    /// Explicit Native identity used only for stored standalone origins.
    #[arg(long)]
    pub identity_provider: Option<String>,
    #[arg(long)]
    pub project_dir: Option<PathBuf>,
    #[arg(skip)]
    pub project_version: Option<String>,
    #[arg(long, value_enum)]
    #[serde(rename = "artifact_type")]
    pub kind: Option<Kind>,
    #[arg(long)]
    pub id: Option<String>,
    #[arg(long)]
    pub version: Option<String>,
    #[arg(long = "agent")]
    pub binding: Option<NativeBinding>,
    #[arg(long, default_value_t = 0)]
    #[serde(default)]
    pub offset: usize,
    #[arg(long, default_value_t = 50)]
    #[serde(default = "default_page_limit")]
    pub limit: usize,
}
fn default_page_limit() -> usize {
    50
}

fn prepare(
    name: &str,
    value: serde_json::Value,
    original: &RequestContext<'_>,
) -> io::Result<CallToolRequestParams> {
    original.check()?;
    if serde_json::to_vec(&value).map_err(io::Error::other)?.len()
        > original.content_limits().max_input_bytes
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(CallToolRequestParams::new(name.to_owned()).with_arguments(
        value
            .as_object()
            .ok_or(io::ErrorKind::InvalidInput)?
            .clone(),
    ))
}
