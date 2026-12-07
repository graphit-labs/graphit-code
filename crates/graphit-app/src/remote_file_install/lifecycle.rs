//! Explicit local lifecycle targets; removal never reads remote payload storage.
use graphit_hub::{
    ArtifactId, ArtifactType, ConcreteVersion, NativeBinding,
    policy::{HubResourcePolicy, RequestContext},
};
use rmcp::model::CallToolRequestParams;
use serde::{Deserialize, Serialize};
use std::{io, path::PathBuf};

#[derive(Clone, Copy)]
pub(crate) enum Operation {
    Remove,
    Forget,
}
impl Operation {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Remove => "remove",
            Self::Forget => "forget",
        }
    }
    pub(crate) const fn tool(self) -> &'static str {
        match self {
            Self::Remove => "graphit_hub_remove",
            Self::Forget => "graphit_hub_forget",
        }
    }
    pub(crate) fn from_tool(name: &str) -> Option<Self> {
        match name {
            "graphit_hub_remove" => Some(Self::Remove),
            "graphit_hub_forget" => Some(Self::Forget),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, clap::ValueEnum, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Project,
    GlobalCache,
    GlobalNative,
}
fn parse_kind(value: &str) -> Result<ArtifactType, String> {
    ArtifactType::ALL
        .into_iter()
        .find(|kind| kind.as_str() == value)
        .ok_or_else(|| "unsupported artifact type".into())
}

#[derive(clap::Args, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Arguments {
    #[arg(long, value_parser = parse_kind)]
    #[serde(rename = "artifact_type")]
    pub kind: ArtifactType,
    #[arg(long, value_enum, default_value = "project")]
    pub scope: Scope,
    #[arg(long)]
    pub id: String,
    /// Optional exact installed artifact version; never a release selector.
    #[arg(long)]
    pub version: Option<String>,
    #[arg(long)]
    pub project_dir: Option<PathBuf>,
    #[arg(skip)]
    pub project_version: Option<String>,
    #[arg(long = "agent")]
    pub binding: Option<NativeBinding>,
}
impl Arguments {
    pub(crate) fn validate(
        &self,
        policy: &HubResourcePolicy,
        operation: Operation,
    ) -> io::Result<()> {
        match self.scope {
            Scope::Project if matches!(self.kind, ArtifactType::Ast | ArtifactType::Knowledge) => {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            Scope::GlobalCache | Scope::GlobalNative => {
                if !matches!(operation, Operation::Remove)
                    || self.version.is_none()
                    || self.project_dir.is_some()
                    || self.project_version.is_some()
                    || self.binding.is_some()
                    || match self.scope {
                        Scope::GlobalCache => {
                            matches!(self.kind, ArtifactType::Ast | ArtifactType::Knowledge)
                        }
                        Scope::GlobalNative => !matches!(
                            self.kind,
                            ArtifactType::Ast | ArtifactType::Knowledge | ArtifactType::Language
                        ),
                        Scope::Project => false,
                    }
                {
                    return Err(io::ErrorKind::InvalidInput.into());
                }
            }
            Scope::Project => {}
        }
        ArtifactId::new(&self.id, policy.projection())
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        if let Some(version) = &self.version {
            ConcreteVersion::new(version, policy.projection())
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        }
        if self
            .project_dir
            .as_ref()
            .is_some_and(|root| !root.is_absolute())
            || self.project_version.as_ref().is_some_and(|version| {
                version.is_empty()
                    || version.trim() != version
                    || version.len() > policy.content().max_scalar_bytes
                    || version.chars().any(char::is_control)
            })
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(())
    }
}
pub(crate) fn prepare(
    arguments: &Arguments,
    operation: Operation,
    project_version: Option<&str>,
    policy: &HubResourcePolicy,
    request: &RequestContext<'_>,
) -> io::Result<CallToolRequestParams> {
    request.check()?;
    arguments.validate(policy, operation).map_err(|error| {
        io::Error::new(
            error.kind(),
            DeliveryFailure {
                code: "invalid_arguments",
                exit: 2,
                reason: None,
            },
        )
    })?;
    let mut value = serde_json::to_value(arguments).map_err(io::Error::other)?;
    if let Some(version) = project_version {
        value["project_version"] = version.into();
    }
    if serde_json::to_vec(&value).map_err(io::Error::other)?.len()
        > request.content_limits().max_input_bytes
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            DeliveryFailure {
                code: "invalid_arguments",
                exit: 2,
                reason: None,
            },
        ));
    }
    request.check()?;
    Ok(CallToolRequestParams::new(operation.tool()).with_arguments(
        value
            .as_object()
            .ok_or(io::ErrorKind::InvalidInput)?
            .clone(),
    ))
}

#[derive(Debug)]
pub(crate) struct DeliveryFailure {
    code: &'static str,
    exit: u8,
    /// Why an owner refused the removal, from the outcome.
    reason: Option<String>,
}
impl std::fmt::Display for DeliveryFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Hub lifecycle failed: {}", self.code)?;
        match (&self.reason, self.code) {
            (Some(reason), _) => write!(formatter, " ({reason})")?,
            (None, "required_by_broker") => {
                formatter.write_str(" (the active Broker's policy requires this artifact)")?
            }
            (None, "required_by_power") => {
                formatter.write_str(" (an installed power still needs this artifact)")?
            }
            _ => {}
        }
        Ok(())
    }
}
impl std::error::Error for DeliveryFailure {}
pub(crate) fn delivery_failure(
    result: &rmcp::model::CallToolResult,
    guard: Option<&io::Error>,
) -> DeliveryFailure {
    if guard.is_some_and(|error| error.kind() == io::ErrorKind::Interrupted) {
        return DeliveryFailure {
            code: "request_cancelled",
            exit: 130,
            reason: None,
        };
    }
    let code = result
        .structured_content
        .as_ref()
        .and_then(|value| value.get("code"))
        .and_then(serde_json::Value::as_str);
    let (code, exit) = match code {
        Some("invalid_arguments") => ("invalid_arguments", 2),
        Some("authentication_or_permission_denied") => ("authentication_or_permission_denied", 1),
        Some("request_cancelled_or_expired") => ("request_cancelled_or_expired", 1),
        Some("installation_conflict") => ("installation_conflict", 1),
        Some("required_by_broker") => ("required_by_broker", 1),
        Some("required_by_power") => ("required_by_power", 1),
        Some("artifact_not_found") => ("artifact_not_found", 1),
        _ => ("file_lifecycle_failed", 1),
    };
    let reason = result
        .structured_content
        .as_ref()
        .and_then(|value| value.pointer("/outcome/reason"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    DeliveryFailure { code, exit, reason }
}
pub fn cli_exit_code(error: &(dyn std::error::Error + 'static)) -> Option<u8> {
    let mut error = Some(error);
    while let Some(current) = error {
        if let Some(failure) = current.downcast_ref::<DeliveryFailure>() {
            return Some(failure.exit);
        }
        error = current
            .downcast_ref::<io::Error>()
            .and_then(io::Error::get_ref)
            .map(|error| error as &(dyn std::error::Error + 'static))
            .or_else(|| current.source());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use graphit_core::{brand::Brand, config::ConfigSnapshot, file_lock::Cancellation};
    use std::time::Instant;

    #[test]
    fn lifecycle_selection_is_local_strict_and_preserves_exact_versions() {
        let brand = Brand::default();
        let config = ConfigSnapshot::new(
            &brand,
            [HubResourcePolicy::distribution_defaults(&brand).unwrap()],
        )
        .unwrap();
        let policy = HubResourcePolicy::resolve(&config).unwrap();
        let cancellation = Cancellation::default();
        let request = policy
            .request_context(Instant::now(), &cancellation)
            .unwrap();
        let input = serde_json::json!({"artifact_type":"skill","scope":"project","id":"org/ação","version":"release/版本","binding":"codex"});
        let mut arguments: Arguments = serde_json::from_value(input.clone()).unwrap();
        let prepared = prepare(
            &arguments,
            Operation::Forget,
            Some("feature/branch"),
            &policy,
            &request,
        )
        .unwrap();
        assert_eq!(prepared.name, "graphit_hub_forget");
        let wire = prepared.arguments.unwrap();
        assert_eq!(wire["project_version"], "feature/branch");
        assert_eq!(wire["version"], "release/版本");
        for field in ["global", "provider", "producer", "alias"] {
            let mut invalid = input.clone();
            invalid[field] = true.into();
            assert!(serde_json::from_value::<Arguments>(invalid).is_err());
        }
        arguments.version = Some("latest".into());
        let literal = prepare(&arguments, Operation::Remove, None, &policy, &request).unwrap();
        assert_eq!(
            literal.arguments.unwrap()["version"],
            "latest",
            "lifecycle never resolves a release selector"
        );
        arguments.version = Some(String::new());
        assert!(arguments.validate(&policy, Operation::Forget).is_err());
        arguments.version = None;
        arguments.project_dir = Some("relative".into());
        assert!(arguments.validate(&policy, Operation::Forget).is_err());
        cancellation.cancel();
        assert!(prepare(&arguments, Operation::Remove, None, &policy, &request).is_err());
    }

    #[test]
    fn global_removal_has_explicit_target_exact_version_and_no_project_projection() {
        use clap::Parser;
        #[derive(Parser)]
        struct Cli {
            #[command(flatten)]
            input: Arguments,
        }
        let brand = Brand::default();
        let config = ConfigSnapshot::new(
            &brand,
            [HubResourcePolicy::distribution_defaults(&brand).unwrap()],
        )
        .unwrap();
        let policy = HubResourcePolicy::resolve(&config).unwrap();
        let cancellation = Cancellation::default();
        let request = policy
            .request_context(Instant::now(), &cancellation)
            .unwrap();
        for (scope, kind) in [("global-cache", "skill"), ("global-native", "ast")] {
            let cli = Cli::try_parse_from([
                "hub",
                "--scope",
                scope,
                "--kind",
                kind,
                "--id",
                "fixture/global",
                "--version",
                "release/one",
            ])
            .unwrap();
            let prepared = prepare(&cli.input, Operation::Remove, None, &policy, &request).unwrap();
            let wire = prepared.arguments.unwrap();
            assert_eq!(
                wire["scope"],
                if kind == "ast" {
                    "global_native"
                } else {
                    "global_cache"
                }
            );
            assert_eq!(wire["version"], "release/one");
            assert!(prepare(&cli.input, Operation::Forget, None, &policy, &request).is_err());
            let mut value = serde_json::to_value(&cli.input).unwrap();
            for (field, invalid) in [
                ("version", serde_json::Value::Null),
                ("project_dir", serde_json::json!("/project")),
                ("project_version", serde_json::json!("main")),
                ("binding", serde_json::json!("codex")),
            ] {
                let mut bad = value.clone();
                bad[field] = invalid;
                assert!(
                    serde_json::from_value::<Arguments>(bad)
                        .unwrap()
                        .validate(&policy, Operation::Remove)
                        .is_err()
                );
            }
            value["artifact_type"] = if kind == "ast" {
                serde_json::json!("skill")
            } else {
                serde_json::json!("ast")
            };
            assert!(
                serde_json::from_value::<Arguments>(value)
                    .unwrap()
                    .validate(&policy, Operation::Remove)
                    .is_err()
            );
        }
        assert!(
            serde_json::from_value::<Arguments>(
                serde_json::json!({"artifact_type":"skill","id":"fixture/global","version":"one"})
            )
            .is_err(),
            "missing scope is never an implicit global"
        );
    }
}
