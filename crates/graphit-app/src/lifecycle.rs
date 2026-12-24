//! Project withdrawal and user installation removal.
use graphit_app::{
    foreground_project_control::{ProjectCommand, client as project_control},
    git_records,
    project_coordinator_install::client as coordinator,
    service_entry::ServiceCommand,
};
use graphit_core::{
    artifact_store::{ArtifactStore, PublicationScope},
    config::ConfigSnapshot,
    git_record_event::GitRecordFacts,
    installation_identity::InstallationIdentityStore,
    native_path::NativePath,
    project_identity::{ProjectIdentity, ProjectIdentityStore},
    project_inventory::{GlobalProjectInventory, ProjectInventorySnapshot},
    project_paths::{InstallationPaths, ProjectPaths},
};
use graphit_hub::{
    AdapterId, InstallationTarget, NativeBinding,
    policy::{HubResourcePolicy, RequestContext},
    publication::ScopedCoordinator,
    registry::HubRegistry,
};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

pub(crate) mod installed_package;

type Failure = Box<dyn std::error::Error>;

const DATA_DIRECTORIES: &[&str] = &[
    "ast", "cache", "daemon", "models", "projects", "runtime", "services", "users",
];
#[derive(clap::Args)]
pub(crate) struct RemoveArguments {
    /// Project root to remove. A dot discovers the current project.
    #[arg(long, default_value = ".")]
    project_dir: PathBuf,
    /// Withdraw only the integrations owned for this agent.
    #[arg(long)]
    agent: Option<NativeBinding>,
    /// Remove the agent's global integration (`init --global`) instead of a project's.
    #[arg(long, requires = "agent")]
    pub global: bool,
}

pub(crate) struct Context<'a> {
    pub installation: &'a InstallationPaths,
    pub variables: &'a [(OsString, OsString)],
    pub config: &'a ConfigSnapshot,
    pub policy: &'a HubResourcePolicy,
    pub original: &'a RequestContext<'a>,
}

impl Context<'_> {
    fn remaining(&self) -> io::Result<std::time::Duration> {
        self.original
            .remaining()?
            .ok_or_else(|| io::ErrorKind::InvalidInput.into())
    }

    fn inventory(&self) -> io::Result<ProjectInventorySnapshot> {
        GlobalProjectInventory::at(self.installation, self.policy.content().max_input_bytes)?
            .load(self.original.snapshot())
    }

    pub async fn remove(
        &self,
        arguments: RemoveArguments,
        outcome: &mut Value,
    ) -> Result<(), Failure> {
        if arguments.global {
            outcome["failed_step"] = "global_integration".into();
            let agent = arguments
                .agent
                .expect("clap requires --agent with --global");
            let removed = graphit_app::global_install::remove(self.installation, agent)?;
            outcome["global"] = json!(removed);
            return Ok(());
        }
        outcome["failed_step"] = "project_selection".into();
        let selected = self
            .installation
            .start_directory()
            .join(&arguments.project_dir);
        let project = if arguments.project_dir == Path::new(".") {
            ProjectPaths::discover(selected, self.installation)?
        } else {
            ProjectPaths::at(selected, self.installation)?
        };
        self.remove_checkout(&project, arguments.agent, true, outcome)
            .await
    }

    async fn remove_checkout(
        &self,
        project: &ProjectPaths,
        agent: Option<NativeBinding>,
        remove_identity: bool,
        outcome: &mut Value,
    ) -> Result<(), Failure> {
        self.original.check()?;
        outcome["project"] = json!(project.root());
        outcome["agent"] = json!(agent);
        let identity_store = ProjectIdentityStore::at(project);
        let Some(identity) = identity_store.load()? else {
            outcome["state"] = "absent".into();
            return Ok(());
        };
        let installed = InstallationIdentityStore::new(self.installation)?
            .load()?
            .unit_id()
            .is_some();
        if installed {
            outcome["failed_step"] = "daemon".into();
            crate::cli::ensure_source_with_package(
                self.installation,
                self.variables,
                self.policy.content(),
                self.original,
                Some(project.root()),
                remove_identity,
            )
            .await?;
            let version = graphit_app::cli_catalog::checkout_version(
                self.installation,
                project.root(),
                self.original,
            )
            .await?;
            outcome["failed_step"] = "agent_integrations".into();
            outcome["agent_integrations"] = json!([]);
            for binding in NativeBinding::ALL
                .iter()
                .copied()
                .filter(|binding| agent.is_none_or(|agent| agent == *binding))
            {
                let body = coordinator::prepare(
                    coordinator::Arguments {
                        command: coordinator::Command::Remove { binding },
                    },
                    project,
                    Some(version.clone()),
                    self.policy,
                    self.original,
                )?;
                let mut receipt = Vec::new();
                let status = coordinator::run(
                    body,
                    self.installation,
                    self.policy,
                    self.original,
                    &mut receipt,
                )
                .await?;
                outcome["agent_integrations"].as_array_mut().expect("integration receipts")
                    .push(json!({"agent":binding,"result":serde_json::from_slice::<Value>(&receipt)?}));
                if status != std::process::ExitCode::SUCCESS {
                    return Err(io::Error::other("agent integration removal failed").into());
                }
            }
            outcome["failed_step"] = "owned_files".into();
            self.remove_owned_files(project, &identity, agent, outcome)?;
        }
        if agent.is_some() {
            outcome["state"] = if installed { "agent_removed" } else { "absent" }.into();
            return Ok(());
        }

        let inventory = self.inventory()?;
        outcome["failed_step"] = "git_hooks".into();
        if self.git_hooks_shared(project, &inventory)? {
            outcome["git_hooks"] = "shared".into();
        } else {
            let mut receipt = Vec::new();
            let status = git_records::run(
                git_records::Arguments {
                    command: git_records::Command::Remove,
                },
                project,
                self.installation,
                self.policy,
                self.original,
                self.config,
                &mut io::empty(),
                &mut receipt,
            )
            .await?;
            outcome["git_hooks"] = serde_json::from_slice(&receipt)?;
            if status != std::process::ExitCode::SUCCESS {
                return Err(io::Error::other("Git hook removal failed").into());
            }
        }
        if inventory.get(identity.id()).is_some_and(|entry| {
            entry
                .checkouts()
                .any(|checkout| checkout.path() == project.root())
        }) {
            outcome["failed_step"] = "checkout_retirement".into();
            let mut receipt = Vec::new();
            let status = project_control::run(
                ProjectCommand::RetireCheckout {
                    project_id: identity.id(),
                    project_dir: NativePath::new(project.root().to_owned())?,
                },
                self.installation,
                self.policy,
                self.original,
                &mut receipt,
            )
            .await?;
            outcome["checkout"] = serde_json::from_slice(&receipt)?;
            if status != std::process::ExitCode::SUCCESS {
                return Err(io::Error::other("checkout retirement failed").into());
            }
        }
        if remove_identity {
            outcome["failed_step"] = "project_document".into();
            self.original.check()?;
            outcome["project_document_removed"] = identity_store
                .writer(self.remaining()?, self.original.cancellation())?
                .remove(identity.id())?
                .into();
        }
        outcome["state"] = "removed".into();
        Ok(())
    }

    fn git_hooks_shared(
        &self,
        project: &ProjectPaths,
        inventory: &ProjectInventorySnapshot,
    ) -> io::Result<bool> {
        let inspect = |root: &Path| {
            GitRecordFacts::inspect(root, self.remaining()?, self.original.cancellation())
        };
        let Some(facts) = inspect(project.root())? else {
            return Ok(false);
        };
        for sibling in inventory.projects().flat_map(|entry| entry.checkouts()) {
            let path = sibling.path();
            if path != project.root()
                && path.try_exists()?
                && inspect(path)?.is_some_and(|other| other.common_dir == facts.common_dir)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn remove_owned_files(
        &self,
        project: &ProjectPaths,
        identity: &ProjectIdentity,
        agent: Option<NativeBinding>,
        outcome: &mut Value,
    ) -> Result<(), Failure> {
        let scope = PublicationScope::project(project, identity.id())?;
        let slot = scope.publication_slot();
        let core = ArtifactStore::new(scope, self.policy.artifacts());
        let registry = HubRegistry::project(project, identity, self.policy.hub())?;
        let entries = registry.load()?;
        let owned = core.load()?;
        outcome["owned_files_removed"] = json!(0);
        let mut count = 0usize;
        let scoped = ScopedCoordinator::new(
            registry,
            core.clone(),
            NativePath::new(project.root().to_owned())?,
        )?;
        let mut writer = scoped.writer(self.original)?;
        for (kind, id, entry) in entries.entries_for_consumer(&slot) {
            for install in &entry.installations {
                // Checkout artifacts (hooks) belong to the project, not to one agent.
                if agent.is_none_or(|agent| {
                    install.target != InstallationTarget::Checkout && install.target.includes(agent)
                }) {
                    self.original.check()?;
                    writer.remove(&install.target.key(kind, id)?)?;
                    count += 1;
                    outcome["owned_files_removed"] = count.into();
                }
            }
        }
        drop(writer);
        let Some(owned) = owned else {
            return Ok(());
        };
        let mut writer = core.writer_with_context(self.original.snapshot())?;
        for entry in owned
            .entries()
            .iter()
            .filter(|entry| entry.publication_slot() == slot)
        {
            let key = entry.key();
            let selected = match key.artifact_type() {
                "managed-role" => agent.is_none_or(|agent| key.adapter() == agent.as_str()),
                "module-skill" => agent.is_none_or(|agent| {
                    let adapter = skill_adapter(agent);
                    let shared = NativeBinding::ALL.iter().copied().any(|other| {
                        other != agent
                            && skill_adapter(other) == adapter
                            && owned.entries().iter().any(|entry| {
                                entry.publication_slot() == slot
                                    && entry.key().artifact_type() == "managed-role"
                                    && entry.key().adapter() == other.as_str()
                            })
                    });
                    key.adapter() == adapter.as_str() && !shared
                }),
                _ => false,
            };
            if selected {
                self.original.check()?;
                match writer.remove(key) {
                    Ok(_) => count += 1,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                    Err(error) => return Err(error.into()),
                }
                outcome["owned_files_removed"] = count.into();
            }
        }
        Ok(())
    }

    pub async fn uninstall(&self, outcome: &mut Value) -> Result<(), Failure> {
        outcome["installation"] = json!(self.installation.root());
        outcome["failed_step"] = "package_inventory".into();
        let settings = InstallationIdentityStore::new(self.installation)?.load()?;
        let mut usage = installed_package::usage(self.original)?;
        let package = match usage.as_ref() {
            Some(usage) => {
                usage.plan_uninstall(self.installation, settings.unit_id(), self.original)?
            }
            None => installed_package::Removal::Unmanaged,
        };
        outcome["projects"] = json!([]);
        if settings.unit_id().is_some() {
            outcome["failed_step"] = "project_integrations".into();
            let inventory = self.inventory()?;
            for entry in inventory.projects() {
                for checkout in entry.checkouts() {
                    let mut project_outcome = json!({"project":checkout.path()});
                    let result = if checkout.path().try_exists()? {
                        let project = ProjectPaths::at(checkout.path(), self.installation)?;
                        if ProjectIdentityStore::at(&project)
                            .load()?
                            .is_some_and(|identity| identity.id() == entry.identity().id())
                        {
                            self.remove_checkout(&project, None, false, &mut project_outcome)
                                .await
                        } else {
                            project_outcome["state"] = "identity_changed".into();
                            Ok(())
                        }
                    } else {
                        project_outcome["state"] = "unavailable".into();
                        Ok(())
                    };
                    outcome["projects"]
                        .as_array_mut()
                        .expect("project receipts")
                        .push(project_outcome);
                    result?;
                }
            }
        }
        // Agents installed globally lose what Graphit wrote into their configuration.
        outcome["failed_step"] = "global_integrations".into();
        outcome["global"] = json!([]);
        for agent in graphit_app::global_install::installed(self.installation)? {
            let removed = graphit_app::global_install::remove(self.installation, agent)?;
            outcome["global"]
                .as_array_mut()
                .expect("global receipts")
                .push(json!(removed));
        }
        let guard = if self.installation.root().try_exists()? {
            Some(
                graphit_app::daemon_launcher::lifecycle_lock(self.installation, self.original)
                    .await?,
            )
        } else {
            None
        };
        if let Some(guard) = &guard {
            outcome["failed_step"] = "daemon".into();
            for operation in [ServiceCommand::Stop, ServiceCommand::Uninstall] {
                crate::cli::daemon_service_request_with_guard(
                    self.installation,
                    self.variables,
                    self.original,
                    &operation,
                    Some(guard),
                )
                .await?;
            }
            outcome["daemon"] = "removed".into();
        }
        if settings.is_provisioned() {
            outcome["failed_step"] = "local_data".into();
            purge_installation(self.installation, self.original, &mut outcome["local_data"])?;
        }
        outcome["failed_step"] = "package".into();
        installed_package::remove(
            package,
            usage.as_mut(),
            self.original,
            &mut outcome["package"],
        )?;
        Ok(())
    }
}

fn skill_adapter(binding: NativeBinding) -> AdapterId {
    binding.skill_adapter()
}

/// Delete Graphit's own data directories and files under the installation root.
fn purge_installation(
    installation: &InstallationPaths,
    original: &RequestContext<'_>,
    outcome: &mut Value,
) -> io::Result<()> {
    let root = installation.root();
    *outcome = json!({"removed":[]});
    for name in DATA_DIRECTORIES {
        original.check()?;
        match fs::remove_dir_all(root.join(name)) {
            Ok(()) => outcome["removed"]
                .as_array_mut()
                .expect("removed paths")
                .push(json!(name)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    let config = graphit_core::config::ConfigStore::global(installation)?;
    let timeout = original.remaining()?.ok_or(io::ErrorKind::InvalidInput)?;
    let _config_lock = config.writer(timeout, original.cancellation())?;
    for name in [
        "auth.json",
        "project-inventory.json",
        "broker-agent-instructions.json",
        "daemon.pid",
        "installation-data-ownership.json",
        "config.json",
    ] {
        original.check()?;
        match fs::remove_file(root.join(name)) {
            Ok(()) => outcome["removed"]
                .as_array_mut()
                .expect("removed paths")
                .push(json!(name)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
        }
    }
    // Keep the lock inodes available to concurrent callers after releasing the guards.
    Ok(())
}
