//! Inputs of the authenticated remote Hub catalog (projects and artifact search).
use crate::remote_file_install::client::Transport;
use graphit_core::project_identity::ProjectId;
use graphit_hub::policy::HubResourcePolicy;
use serde::{Deserialize, Serialize};
use std::io;

#[derive(clap::Args, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectsArguments {
    #[arg(long, value_enum, default_value = "broker")]
    pub transport: Transport,
    #[arg(long)]
    pub provider: String,
    #[arg(long)]
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null"
    )]
    pub profile: Option<String>,
    #[arg(long)]
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null"
    )]
    pub identity_provider: Option<String>,
    #[arg(long, conflicts_with = "name_prefix")]
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null"
    )]
    pub id: Option<ProjectId>,
    #[arg(long, conflicts_with = "id")]
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null"
    )]
    pub name_prefix: Option<String>,
    #[arg(long, default_value_t = 50)]
    pub limit: usize,
    #[arg(long)]
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null"
    )]
    pub cursor: Option<String>,
}
fn non_null<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}
impl ProjectsArguments {
    pub(crate) fn validate(&self, policy: &HubResourcePolicy) -> io::Result<()> {
        if self.limit == 0
            || self.limit > 1000
            || self.limit > policy.content().max_collection_entries
            || (self.id.is_some() && self.name_prefix.is_some())
            || (matches!(self.transport, Transport::Broker)
                && (self.profile.is_some() || self.identity_provider.is_some()))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        for value in std::iter::once(self.provider.as_str())
            .chain(self.profile.as_deref())
            .chain(self.identity_provider.as_deref())
            .chain(self.name_prefix.as_deref())
            .chain(self.cursor.as_deref())
        {
            if value.is_empty()
                || value.trim() != value
                || value.len() > policy.content().max_scalar_bytes
                || value.chars().any(char::is_control)
            {
                return Err(io::ErrorKind::InvalidInput.into());
            }
        }
        if let Some(cursor) = super::cursor(self, None, policy)? {
            let shape = match self.transport {
                Transport::Broker => cursor.after.is_none() && cursor.broker.is_some(),
                Transport::Standalone => cursor.after.is_some() && cursor.broker.is_none(),
            };
            if !shape {
                return Err(io::ErrorKind::InvalidInput.into());
            }
        }
        Ok(())
    }
}
#[derive(clap::Args, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SearchArguments {
    #[arg(long, value_enum, default_value = "broker")]
    pub transport: Transport,
    #[arg(long)]
    pub provider: String,
    #[arg(long)]
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null"
    )]
    pub profile: Option<String>,
    #[arg(long)]
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null"
    )]
    pub identity_provider: Option<String>,
    #[arg(long)]
    pub producer: ProjectId,
    #[arg(long = "kind", value_parser = parse_artifact_type)]
    #[serde(
        default,
        rename = "artifact_type",
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null"
    )]
    pub kind: Option<graphit_hub::ArtifactType>,
    #[arg(long)]
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null"
    )]
    pub id: Option<String>,
    #[arg(long)]
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null"
    )]
    pub version: Option<String>,
    #[arg(long, default_value_t = 50)]
    pub limit: usize,
    #[arg(long)]
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null"
    )]
    pub cursor: Option<String>,
}
fn parse_artifact_type(value: &str) -> Result<graphit_hub::ArtifactType, String> {
    graphit_hub::ArtifactType::ALL
        .into_iter()
        .find(|kind| kind.as_str() == value)
        .ok_or_else(|| "invalid artifact type".into())
}
impl SearchArguments {
    pub(crate) fn validate(&self, policy: &HubResourcePolicy) -> io::Result<()> {
        if self.limit == 0
            || self.limit > 1000
            || self.limit > policy.content().max_collection_entries
            || (matches!(self.transport, Transport::Broker)
                && (self.profile.is_some() || self.identity_provider.is_some()))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        for value in std::iter::once(self.provider.as_str())
            .chain(self.profile.as_deref())
            .chain(self.identity_provider.as_deref())
            .chain(self.id.as_deref())
            .chain(self.version.as_deref())
            .chain(self.cursor.as_deref())
        {
            if value.is_empty()
                || value.trim() != value
                || value.len() > policy.content().max_scalar_bytes
                || value.chars().any(char::is_control)
            {
                return Err(io::ErrorKind::InvalidInput.into());
            }
        }
        if let Some(id) = &self.id {
            graphit_hub::ArtifactId::new(id, policy.projection())
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        }
        if let Some(version) = &self.version {
            graphit_hub::ConcreteVersion::new(version, policy.projection())
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        }
        super::artifacts::cursor(self.cursor.as_deref(), None, policy)?;
        Ok(())
    }
}
