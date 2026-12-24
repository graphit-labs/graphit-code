//! Configure a native installation and initialize an explicitly selected project.
use clap::Args;
use graphit_core::{
    config::{ConfigKey, ConfigStore},
    file_io::SnapshotContext,
    project_identity::{ProjectId, ProjectIdentity, ProjectIdentityStore, ProjectMetadata},
    project_paths::{InstallationPaths, ProjectPaths},
};
use graphit_hub::NativeBinding;
use std::{fs, io, path::PathBuf, time::Instant};

pub(crate) struct Arguments {
    pub agent: NativeBinding,
    pub project_dir: PathBuf,
    pub project_id: Option<ProjectId>,
    pub name: Option<String>,
}

#[derive(Args)]
pub(crate) struct InitArguments {
    /// Agent binding. Uses the configured agent or defaults to OpenCode.
    #[arg(long)]
    pub agent: Option<NativeBinding>,
    /// Install the agent's Graphit integration in your user configuration instead of a
    /// project, so every session of that agent in any folder gets it (a plugin where the
    /// agent's plugin system is the better route). `sync` keeps it current;
    /// `remove --global --agent <name>` takes it away.
    #[arg(long, conflicts_with_all = ["project_id", "name", "broker"])]
    pub global: bool,
    /// Project root to initialize. A dot discovers the current project.
    #[arg(long, default_value = ".")]
    pub project_dir: PathBuf,
    /// Initial project ULID. An existing project must have this ID.
    #[arg(long)]
    pub project_id: Option<ProjectId>,
    /// Initial project name. Existing metadata is preserved.
    #[arg(long)]
    pub name: Option<String>,
    /// A Graphit Broker URL. The Broker becomes this installation's one provider, replacing
    /// the one configured now: init adds it, signs in, and every model call goes to the Broker.
    /// No local model is used. Without it the local provider is the active one.
    #[arg(long, value_name = "URL")]
    pub broker: Option<String>,
    /// Provider and profile name for `--broker`.
    #[arg(long, default_value = "broker", requires = "broker")]
    pub broker_provider: String,
    /// Sign in to the Broker with a device code instead of the browser.
    #[arg(long, requires = "broker", conflicts_with = "service_credential")]
    pub device: bool,
    /// Sign the installation in with a Broker service credential read from this file (a
    /// shared server): no browser, no refresh, valid until it expires or is revoked.
    #[arg(
        long = "service-credential-file",
        value_name = "PATH",
        requires = "broker",
        value_parser = graphit_app::auth_cli::secret_file
    )]
    pub service_credential: Option<secrecy::SecretString>,
}

/// The Broker provider `init --broker` adds: the Broker's endpoint, with its embedding and
/// rerank services. It replaces the provider configured before; under a Broker no model runs
/// on this machine.
pub(crate) fn broker_provider(name: &str, endpoint: &str) -> graphit_app::auth_cli::Command {
    use graphit_app::auth_cli::{
        ProviderArguments, ProviderCommand, ProviderFields, ProviderType, ServiceMode,
    };
    let fields = ProviderFields {
        broker_endpoint: Some(endpoint.to_owned()),
        embedding_mode: Some(ServiceMode::Broker),
        rerank_mode: Some(ServiceMode::Broker),
        ..ProviderFields::default()
    };
    let command = ProviderCommand::Add {
        name: name.to_owned(),
        kind: ProviderType::Broker,
        fields,
    };
    graphit_app::auth_cli::Command::Provider(Box::new(ProviderArguments { command }))
}

/// The sign-in `init --broker` runs; it activates the Broker profile.
pub(crate) fn broker_login(
    name: &str,
    device: bool,
    service_credential: Option<secrecy::SecretString>,
) -> graphit_app::auth_cli::Command {
    graphit_app::auth_cli::Command::Login(Box::new(graphit_app::auth_cli::LoginArguments {
        service_credential,
        device,
        profile: name.to_owned(),
        provider: name.to_owned(),
        username: None,
        organization: None,
        teams: Vec::new(),
        anonymous: false,
        s3_disabled: false,
        mcp_key: None,
        broker_key: None,
        embedding_api_key: None,
        rerank_api_key: None,
        s3_access_key: None,
        s3_secret_key: None,
        s3_session_token: None,
        s3_expires_at: None,
        aws_profile: None,
    }))
}

pub(crate) struct Configuration {
    pub agent: NativeBinding,
    pub project: (ProjectPaths, ProjectIdentity),
}

pub(crate) fn initialize(
    arguments: Arguments,
    installation: &InstallationPaths,
    original: &SnapshotContext,
) -> io::Result<Configuration> {
    original.check()?;
    let root = fs::canonicalize(installation.start_directory().join(arguments.project_dir))?;
    if !root.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "project directory required",
        ));
    }
    match fs::canonicalize(installation.root()) {
        Ok(global) if global == root => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "installation directory is not a project",
            ));
        }
        Ok(_) => (),
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error),
    }
    let metadata = match &arguments.name {
        Some(name) => ProjectMetadata::new(name)?,
        None => ProjectMetadata::for_directory(&root)?,
    };
    let paths = ProjectPaths::at(root, installation)?;
    original.check()?;
    let directory = paths.brand_directory();
    match fs::create_dir(&directory) {
        Ok(()) => (),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let metadata = fs::symlink_metadata(&directory)?;
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "project configuration must be a directory, not a link or file",
                ));
            }
        }
        Err(error) => return Err(error),
    }
    let mut writer =
        ProjectIdentityStore::at(&paths).writer(remaining(original)?, original.cancellation())?;
    let identity = match arguments.project_id {
        Some(id) => writer.ensure_with_id(&metadata, id)?,
        None => writer.ensure(&metadata)?,
    };
    Ok(Configuration {
        agent: arguments.agent,
        project: (paths, identity),
    })
}

pub(crate) fn persist_agent(
    configuration: &Configuration,
    installation: &InstallationPaths,
    original: &SnapshotContext,
) -> io::Result<()> {
    ConfigStore::global(installation)?.set(
        ConfigKey::new("agent")?,
        serde_json::Value::String(configuration.agent.as_str().into()),
        remaining(original)?,
        original.cancellation(),
    )?;
    Ok(())
}

fn remaining(original: &SnapshotContext) -> io::Result<std::time::Duration> {
    original.check()?;
    original
        .required_deadline()?
        .checked_duration_since(Instant::now())
        .ok_or_else(|| io::Error::from(io::ErrorKind::TimedOut))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use graphit_core::{brand::Brand, file_lock::Cancellation};
    use std::time::Duration;

    #[test]
    fn broker_url_setup_makes_the_broker_the_provider_without_local_models() {
        use graphit_auth::profile::{AiService, ProviderKind};
        use graphit_core::config::ConfigSnapshot;
        use graphit_hub::policy::HubResourcePolicy;
        use std::process::ExitCode;
        let directory = tempfile::tempdir().unwrap();
        let paths = InstallationPaths::resolve(
            Brand::default(),
            directory.path(),
            None,
            Some(&directory.path().join("installation")),
        )
        .unwrap();
        let config = ConfigSnapshot::new(
            paths.brand(),
            [HubResourcePolicy::distribution_defaults(paths.brand()).unwrap()],
        )
        .unwrap();
        let policy = HubResourcePolicy::resolve(&config).unwrap();
        let cancellation = Cancellation::default();
        let original = policy
            .request_context(Instant::now(), &cancellation)
            .unwrap();
        let endpoint = "https://broker.example.com";
        // Configuring the Broker twice replaces it with itself; the second answer names it.
        for replaced in [None, Some("broker")] {
            let (mut output, mut diagnostic) = (Vec::new(), Vec::new());
            let code = graphit_app::auth_entry::run(
                broker_provider("broker", endpoint),
                &paths,
                &policy,
                &original,
                &mut output,
                &mut diagnostic,
                |_| Ok(()),
            )
            .unwrap();
            assert_eq!(
                code,
                ExitCode::SUCCESS,
                "{}",
                String::from_utf8_lossy(&diagnostic)
            );
            let answer: serde_json::Value = serde_json::from_slice(&output).unwrap();
            assert_eq!(answer["replaced"].as_str(), replaced);
            assert!(answer["active"].is_null());
        }
        let snapshot = graphit_auth::store::AuthStore::new(
            paths.root(),
            graphit_auth::profile::ProfileLimits::default(),
        )
        .unwrap()
        .load()
        .unwrap();
        // The Broker is the installation's one provider: the local provider is never active
        // while it is configured.
        let providers = snapshot.document().providers();
        assert_eq!(providers.len(), 1);
        let broker = &providers[0];
        assert_eq!(broker.name(), "broker");
        let ProviderKind::Broker(service) = &broker.config().kind else {
            panic!("a Broker provider")
        };
        assert_eq!(service.endpoint, endpoint);
        assert!(matches!(broker.config().embedding, AiService::Broker));
        assert!(matches!(broker.config().rerank, AiService::Broker));
        // No local model is selected or provisioned.
        assert!(
            ConfigStore::global(&paths)
                .unwrap()
                .load()
                .unwrap()
                .get::<serde_json::Value>(&ConfigKey::new("daemon.models").unwrap())
                .unwrap()
                .is_none()
        );
        // The sign-in that follows activates the Broker profile.
        let graphit_app::auth_cli::Command::Login(login) = broker_login("broker", true, None)
        else {
            panic!("a login")
        };
        assert_eq!(
            (login.provider.as_str(), login.profile.as_str()),
            ("broker", "broker")
        );
        assert!(login.device);
    }

    fn context() -> SnapshotContext {
        SnapshotContext::new(
            Instant::now() + Duration::from_secs(10),
            Cancellation::default(),
        )
    }

    fn configure(
        arguments: Arguments,
        installation: &InstallationPaths,
        original: &SnapshotContext,
    ) -> io::Result<Configuration> {
        let configuration = initialize(arguments, installation, original)?;
        persist_agent(&configuration, installation, original)?;
        Ok(configuration)
    }

    #[derive(Parser)]
    struct InitParser {
        #[command(flatten)]
        arguments: InitArguments,
    }

    #[test]
    fn init_parser_defaults_to_the_current_directory_without_a_required_agent() {
        let id = "01ARZ3NDEKTSV4RRFFQ69G5FAV";
        let parsed = InitParser::try_parse_from(["init", "--project-id", id]).unwrap();
        assert_eq!(parsed.arguments.project_id, Some(id.parse().unwrap()));
        assert_eq!(parsed.arguments.project_dir, PathBuf::from("."));
        assert!(parsed.arguments.agent.is_none());
        for invalid in [
            "invalid",
            "00000000000000000000000000",
            "01arz3ndektsv4rrffq69g5fav",
        ] {
            assert!(
                InitParser::try_parse_from([
                    "init",
                    "--agent",
                    "codex",
                    "--project-dir",
                    ".",
                    "--project-id",
                    invalid,
                ])
                .is_err()
            );
        }
    }

    #[test]
    fn explicit_project_id_reuses_identity_and_conflict_preserves_agent_configuration() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        fs::create_dir(&project).unwrap();
        let installation = InstallationPaths::resolve(
            Brand::default(),
            &project,
            None,
            Some(&temp.path().join("installation")),
        )
        .unwrap();
        let id = "01ARZ3NDEKTSV4RRFFQ69G5FAV".parse().unwrap();
        let make = |id, agent, name: &str| Arguments {
            agent,
            project_dir: project.clone(),
            project_id: Some(id),
            name: Some(name.into()),
        };
        let first = configure(
            make(id, NativeBinding::Codex, "first"),
            &installation,
            &context(),
        )
        .unwrap();
        let (paths, first) = first.project;
        assert_eq!(first.id(), id);
        let same = configure(
            make(id, NativeBinding::Codex, "other"),
            &installation,
            &context(),
        )
        .unwrap();
        assert_eq!(same.project.1, first);
        let identity_file = paths
            .root()
            .join(installation.brand().directory())
            .join("project.json");
        let identity_before = fs::read(&identity_file).unwrap();
        let config_before = fs::read(installation.config_file()).unwrap();
        let conflict = "01ARZ3NDEKTSV4RRFFQ69G5FAW".parse().unwrap();
        let result = configure(
            make(conflict, NativeBinding::KiroV3, "conflict"),
            &installation,
            &context(),
        );
        assert!(matches!(result, Err(error) if error.kind() == io::ErrorKind::InvalidInput));
        assert_eq!(fs::read(identity_file).unwrap(), identity_before);
        assert_eq!(fs::read(installation.config_file()).unwrap(), config_before);
    }

    #[test]
    fn new_project_and_repeat_use_real_identity_without_replacing_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        fs::create_dir(&project).unwrap();
        let installation = InstallationPaths::resolve(
            Brand::default(),
            &project,
            None,
            Some(&temp.path().join("installation")),
        )
        .unwrap();
        let make = |name: &str| Arguments {
            agent: NativeBinding::KiroV3,
            project_dir: project.clone(),
            project_id: None,
            name: Some(name.into()),
        };
        let first = configure(make("first-name"), &installation, &context()).unwrap();
        let (_, first) = first.project;
        let second = configure(make("other-name"), &installation, &context()).unwrap();
        let (_, second) = second.project;
        assert_eq!(first, second);
        assert_eq!(
            ConfigStore::global(&installation)
                .unwrap()
                .load()
                .unwrap()
                .get::<String>(&ConfigKey::new("agent").unwrap())
                .unwrap()
                .as_deref(),
            Some("kiro-v3")
        );
    }

    #[test]
    fn installation_as_project_is_rejected_before_configuration_changes() {
        let temp = tempfile::tempdir().unwrap();
        let installation =
            InstallationPaths::resolve(Brand::default(), temp.path(), None, Some(temp.path()))
                .unwrap();
        let result = configure(
            Arguments {
                agent: NativeBinding::KiroV3,
                project_dir: temp.path().into(),
                project_id: None,
                name: None,
            },
            &installation,
            &context(),
        );
        assert!(matches!(result, Err(error) if error.kind() == io::ErrorKind::InvalidInput));
        assert!(!installation.config_file().exists());
        assert!(!temp.path().join(".graphit").exists());
    }

    #[test]
    fn cancelled_setup_creates_no_installation_or_project_state() {
        let temp = tempfile::tempdir().unwrap();
        let installation = InstallationPaths::resolve(
            Brand::default(),
            temp.path(),
            None,
            Some(&temp.path().join("installation")),
        )
        .unwrap();
        let original = context();
        original.cancellation().cancel();
        let result = configure(
            Arguments {
                agent: NativeBinding::Codex,
                project_dir: temp.path().into(),
                project_id: None,
                name: None,
            },
            &installation,
            &original,
        );
        assert!(matches!(result, Err(error) if error.kind() == io::ErrorKind::Interrupted));
        assert!(!installation.root().exists());
        assert!(!temp.path().join(".graphit").exists());
    }
}
