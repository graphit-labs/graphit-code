//! Installation-scoped Auth command component. The caller supplies genuine profile authority.
mod args;
pub mod broker;
pub mod device;
pub use args::*;
use graphit_auth::{
    profile::{AiService, LocalCredentials, LocalS3, ProviderConfig, ProviderKind, Secret},
    profile_manager::{LocalProfileInput, NativeProfileManager, ProfileManagerError},
    store::AuthPublicationEffect,
};
use serde_json::{Value, json};
use std::fmt;

/// Read projections and completed publication effects from the authorized command.
#[must_use]
pub enum CommandResult {
    Read(Value),
    Publication(AuthPublicationEffect),
}
#[derive(Debug)]
pub enum CommandError {
    Profile(ProfileManagerError),
    InvalidInput(&'static str),
    NotFound,
}
impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Profile(error) => error.fmt(f),
            Self::InvalidInput(message) => f.write_str(message),
            Self::NotFound => f.write_str("provider or profile not found"),
        }
    }
}
impl std::error::Error for CommandError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Profile(error) => Some(error),
            _ => None,
        }
    }
}
impl From<ProfileManagerError> for CommandError {
    fn from(error: ProfileManagerError) -> Self {
        Self::Profile(error)
    }
}
/// Run one profile command through a manager the caller authorized.
pub fn execute(
    command: Command,
    manager: &NativeProfileManager<'_>,
    now: i64,
) -> Result<CommandResult, CommandError> {
    let snapshot = manager.snapshot()?;
    let document_revision = snapshot.revision();
    let configured = snapshot
        .providers()
        .next()
        .map(|p| (p.name().to_owned(), p.revision()));
    let publication = match command {
        Command::Provider(arguments) => match arguments.command {
            ProviderCommand::Show => {
                let data = snapshot.providers().next().map(|p| {
                    json!({"name": p.name(), "provider_revision": p.revision(), "created_at": p.created_at(), "updated_at": p.updated_at(), "config": provider(p.config())})
                });
                return Ok(CommandResult::Read(
                    json!({"revision": document_revision, "provider": data}),
                ));
            }
            ProviderCommand::Add { name, kind, fields } => {
                let config = fields
                    .apply(Some(kind), None)
                    .map_err(CommandError::InvalidInput)?;
                manager.add_provider(name.clone(), config, now)?;
                // One provider at a time: say which one this replaced.
                let replaced = configured.map(|(old, _)| old);
                return Ok(CommandResult::Read(
                    json!({"status": "applied", "provider": name, "replaced": replaced, "active": active_name(manager)?}),
                ));
            }
            ProviderCommand::Update { kind, fields } => {
                let p = snapshot.providers().next().ok_or(CommandError::NotFound)?;
                let name = p.name().to_owned();
                let config = fields
                    .apply(kind, Some(p.config()))
                    .map_err(CommandError::InvalidInput)?;
                manager.update_provider(&name, config, now)?
            }
            ProviderCommand::Remove { yes } => {
                if !yes {
                    return Err(CommandError::InvalidInput(
                        "provider removal requires --yes",
                    ));
                }
                let (name, _) = configured.ok_or(CommandError::NotFound)?;
                manager.remove_provider(&name, now)?;
                return Ok(CommandResult::Read(
                    json!({"status": "applied", "removed": name, "active": active_name(manager)?}),
                ));
            }
        },
        Command::Account(arguments) => match arguments.command {
            AccountCommand::Show => {
                let data = snapshot
                    .profiles()
                    .next()
                    .map(|p| profile(&p, snapshot.active_name()));
                return Ok(CommandResult::Read(
                    json!({"revision": document_revision, "profile": data}),
                ));
            }
        },
        Command::Login(input) => {
            if input.device {
                return Err(CommandError::InvalidInput(
                    "--device requires a Broker provider",
                ));
            }
            if input.service_credential.is_some() {
                return Err(CommandError::InvalidInput(
                    "--service-credential-file requires a Broker provider",
                ));
            }
            if input.s3_disabled {
                return Err(CommandError::InvalidInput(
                    "--s3-disabled requires native Broker login",
                ));
            }
            if snapshot.providers().all(|p| p.name() != input.provider) {
                return Err(CommandError::NotFound);
            }
            if input.anonymous && input.username.is_some() {
                return Err(CommandError::InvalidInput(
                    "anonymous local login cannot supply a username",
                ));
            }
            let s3 = if input.s3_access_key.is_some()
                || input.s3_secret_key.is_some()
                || input.s3_session_token.is_some()
                || input.aws_profile.is_some()
            {
                Some(LocalS3 {
                    access_key_id: input.s3_access_key.map(Secret::new),
                    secret_access_key: input.s3_secret_key.map(Secret::new),
                    session_token: input.s3_session_token.map(Secret::new),
                    expires_at: input.s3_expires_at,
                    aws_profile: input.aws_profile,
                })
            } else {
                None
            };
            let username = if input.anonymous {
                "anonymous".into()
            } else {
                input.username.ok_or(CommandError::InvalidInput(
                    "local login requires --username or --anonymous",
                ))?
            };
            manager.install_local(
                LocalProfileInput {
                    name: input.profile,
                    provider: input.provider,
                    username,
                    organization: input.organization,
                    teams: input.teams,
                    credentials: LocalCredentials {
                        anonymous: input.anonymous,
                        mcp_key: input.mcp_key.map(Secret::new),
                        broker_key: input.broker_key.map(Secret::new),
                        embedding_api_key: input.embedding_api_key.map(Secret::new),
                        rerank_api_key: input.rerank_api_key.map(Secret::new),
                        s3,
                    },
                },
                now,
            )?
        }
        Command::Refresh(_) => {
            return Err(CommandError::InvalidInput(
                "refresh requires the native Broker executor",
            ));
        }
        Command::Logout(_) => manager.logout(None, now)?,
    };
    Ok(CommandResult::Publication(publication))
}

/// The active profile after a publication.
fn active_name(manager: &NativeProfileManager<'_>) -> Result<Option<String>, CommandError> {
    Ok(manager.snapshot()?.active_name().map(str::to_owned))
}
fn profile(p: &graphit_auth::profile_manager::ProfileView<'_>, active: Option<&str>) -> Value {
    json!({"name": p.name(), "provider": p.provider(), "username": p.username(), "organization": p.organization(), "teams": p.teams().map(|teams| teams.collect::<Vec<_>>()), "active": active == Some(p.name()), "revision": p.revision(), "provider_revision": p.provider_revision(), "token_revision": p.token_revision(), "created_at": p.created_at(), "updated_at": p.updated_at(), "broker_identity": p.broker_identity().map(|(issuer, subject)| json!({"issuer": endpoint(issuer), "subject": subject})), "anonymous": p.local_anonymous(), "s3_disabled": p.broker_s3_disabled(), "service_credential": p.broker_service_credential()})
}
fn endpoint(raw: &str) -> Option<String> {
    let mut url = url::Url::parse(raw).ok()?;
    url.set_username("").ok()?;
    url.set_password(None).ok()?;
    url.set_query(None);
    url.set_fragment(None);
    Some(url.into())
}
fn service(value: &AiService) -> Value {
    match value {
        AiService::Disabled => json!({"mode": "disabled"}),
        AiService::Broker => json!({"mode": "broker"}),
        AiService::Local(execution) => {
            json!({"mode": "local", "device": match execution.device { graphit_auth::profile::LocalDevice::Auto => "auto", graphit_auth::profile::LocalDevice::Cpu => "cpu", graphit_auth::profile::LocalDevice::Vulkan => "vulkan", graphit_auth::profile::LocalDevice::Metal => "metal" }, "device_id": execution.device_id})
        }
        AiService::Direct {
            protocol,
            endpoint: raw,
            model,
            model_revision,
            recipe,
            dimensions,
            request_dimensions,
            batch_endpoint,
        } => {
            json!({"request_dimensions":request_dimensions,"batch_endpoint":batch_endpoint.as_deref().and_then(endpoint),"mode": "direct", "protocol": protocol_name(*protocol), "endpoint": endpoint(raw), "model": model, "model_revision":model_revision, "recipe":recipe, "dimensions": dimensions})
        }
    }
}
fn protocol_name(value: graphit_auth::profile::DirectProtocol) -> &'static str {
    use graphit_auth::profile::DirectProtocol::*;
    match value {
        OpenAi => "openai",
        OpenAiCompatible => "openai-compatible",
        Cohere => "cohere",
        CohereV2 => "cohere-v2",
        Voyage => "voyage",
        VoyageV1 => "voyage-v1",
        GoogleGemini1 => "google-gemini-1",
        GoogleGemini2 => "google-gemini-2",
        Jina => "jina",
        JinaV1 => "jina-v1",
    }
}
fn provider(config: &ProviderConfig) -> Value {
    let (kind, broker, allow_aws) = match &config.kind {
        ProviderKind::Local {
            allow_aws_credential_chain,
            broker,
        } => ("local", broker.as_ref(), Some(*allow_aws_credential_chain)),
        ProviderKind::Broker(broker) => ("broker", Some(broker), None),
    };
    json!({"type": kind, "allow_aws_credential_chain": allow_aws, "broker": broker.map(|b| json!({"endpoint": endpoint(&b.endpoint), "mcp_resource": b.mcp_resource.as_deref().and_then(endpoint), "allow_anonymous": b.allow_anonymous})), "embedding": service(&config.embedding), "rerank": service(&config.rerank), "s3": {"bucket": config.s3.bucket, "region": config.s3.region, "endpoint": config.s3.endpoint.as_deref().and_then(endpoint), "prefix": config.s3.prefix, "source": match config.s3.source { graphit_auth::profile::S3Source::LocalCredentials => "login", graphit_auth::profile::S3Source::AwsChain => "aws-chain", graphit_auth::profile::S3Source::BrokerScope => "broker" }}})
}

#[cfg(test)]
mod tests;
