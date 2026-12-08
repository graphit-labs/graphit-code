//! The user's default agent, driven headless for Live, Dream, agent hooks and role runs.
//!
//! The agent is the one `graphit init --agent` configured (`agent`); `ai.cli` may name a
//! different executable for it. When that agent cannot run headless, or is not installed,
//! features say so in words and name the agents that can; nothing switches silently.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
use graphit_ai::agent::{self, Access, Launch, McpServer, Model, Outcome, Sink};
use graphit_core::{file_io::SnapshotContext, file_lock::Cancellation};
use graphit_hub::NativeBinding;
use graphit_process::Limits;
use serde::Serialize;
use std::{
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

/// Concurrent agent runs one daemon admits.
const SLOTS: usize = 4;

/// Why the default agent cannot run a feature.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Unavailable {
    /// The agent has no headless mode Graphit drives.
    NoDriver(NativeBinding),
    /// No executable for the agent on the daemon's `PATH`.
    NotInstalled(NativeBinding),
}
impl Unavailable {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NoDriver(_) => "agent_has_no_driver",
            Self::NotInstalled(_) => "agent_not_installed",
        }
    }
    pub fn binding(&self) -> NativeBinding {
        match self {
            Self::NoDriver(binding) | Self::NotInstalled(binding) => *binding,
        }
    }
    /// A sentence for the CLI and logs, naming the agents that can run the feature.
    pub fn message(&self) -> String {
        match self {
            Self::NoDriver(binding) => format!(
                "{} has no headless mode Graphit can drive. Agents that can: {}. Choose one with `graphit init --agent <id>`.",
                binding.spec().name,
                drivable_names()
            ),
            Self::NotInstalled(binding) => format!(
                "{} is the default agent, but `{}` is not on the daemon's PATH. Install it or choose another agent with `graphit init --agent <id>` ({}).",
                binding.spec().name,
                binding.executable(),
                drivable_names()
            ),
        }
    }
}
fn drivable_names() -> String {
    agent::drivable()
        .map(|binding| format!("{} ({})", binding.spec().name, binding.as_str()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The default agent as the UI shows it.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct AgentInfo {
    pub binding: NativeBinding,
    pub name: &'static str,
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Agents that can run Live and Dream, for the message.
    pub drivable: Vec<NativeBinding>,
}

pub(crate) enum AgentAvailability {
    Available(Box<AgentService>),
    Unavailable(Unavailable),
}
impl AgentAvailability {
    /// Resolve the agent's executable from `environment`'s PATH, or from `program` when the
    /// configuration names one.
    pub fn capture(
        binding: NativeBinding,
        program: Option<&str>,
        environment: Vec<(OsString, OsString)>,
        cwd: &Path,
    ) -> io::Result<Self> {
        if !binding.has_driver() {
            return Ok(Self::Unavailable(Unavailable::NoDriver(binding)));
        }
        let resolved = match program {
            Some(program) => {
                if program.trim().is_empty() || program.contains('\0') {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "configured agent CLI is invalid",
                    ));
                }
                let path = environment
                    .iter()
                    .find(|(key, _)| key == OsStr::new("PATH"))
                    .map(|(_, value)| value.clone());
                which::which_in(program, path, cwd).ok()
            }
            None => agent::resolve(binding, &environment, cwd),
        };
        Ok(match resolved {
            Some(program) => {
                Self::Available(Box::new(AgentService::new(binding, program, environment)))
            }
            None => Self::Unavailable(Unavailable::NotInstalled(binding)),
        })
    }
    pub fn service(&self) -> Option<&AgentService> {
        match self {
            Self::Available(service) => Some(service),
            Self::Unavailable(_) => None,
        }
    }
    pub fn info(&self) -> AgentInfo {
        let (binding, unavailable) = match self {
            Self::Available(service) => (service.binding, None),
            Self::Unavailable(reason) => (reason.binding(), Some(reason)),
        };
        AgentInfo {
            binding,
            name: binding.spec().name,
            available: unavailable.is_none(),
            unavailable: unavailable.map(Unavailable::code),
            message: unavailable.map(Unavailable::message),
            drivable: agent::drivable().collect(),
        }
    }
    pub fn unavailable_message(&self) -> String {
        match self {
            Self::Unavailable(reason) => reason.message(),
            Self::Available(_) => "the agent service stopped".into(),
        }
    }
}

/// One feature's run on the default agent.
pub(crate) struct Run<'a> {
    pub cwd: &'a Path,
    pub access: Access,
    pub model: Option<&'a str>,
    pub resume: Option<&'a str>,
    pub instructions: Option<String>,
    pub mcp: Option<McpServer>,
    pub tools: Option<Vec<String>>,
    pub agent: Option<&'a str>,
    /// Extra environment for this run (Live's MCP bridge).
    pub environment: Vec<(OsString, OsString)>,
}
impl<'a> Run<'a> {
    pub fn read_only(cwd: &'a Path) -> Self {
        Self {
            cwd,
            access: Access::ReadOnly,
            model: None,
            resume: None,
            instructions: None,
            mcp: None,
            tools: None,
            agent: None,
            environment: Vec::new(),
        }
    }
}

pub(crate) struct AgentService {
    binding: NativeBinding,
    program: PathBuf,
    environment: Vec<(OsString, OsString)>,
    slots: Arc<tokio::sync::Semaphore>,
    stop: Cancellation,
    models: Mutex<Option<Vec<Model>>>,
}
impl AgentService {
    fn new(
        binding: NativeBinding,
        program: PathBuf,
        environment: Vec<(OsString, OsString)>,
    ) -> Self {
        Self {
            binding,
            program,
            environment,
            slots: Arc::new(tokio::sync::Semaphore::new(SLOTS)),
            stop: Cancellation::default(),
            models: Mutex::new(None),
        }
    }
    pub fn binding(&self) -> NativeBinding {
        self.binding
    }
    // Only the Linux source-server test reads it.
    #[cfg(all(test, target_os = "linux"))]
    pub fn program(&self) -> &Path {
        &self.program
    }
    /// Bounds for one agent process: the prompt on stdin, its JSON output and stderr.
    pub fn limits() -> Limits {
        Limits {
            stdin_bytes: 4 * 1024 * 1024,
            stdout_bytes: 64 * 1024 * 1024,
            stderr_bytes: 1024 * 1024,
            termination_grace: Duration::from_secs(2),
            cleanup: Duration::from_secs(10),
        }
    }
    /// A run slot; `WouldBlock` when every slot is busy, `Interrupted` after stop.
    pub fn slot(&self) -> io::Result<tokio::sync::OwnedSemaphorePermit> {
        if self.stop.is_cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        Arc::clone(&self.slots)
            .try_acquire_owned()
            .map_err(|_| io::ErrorKind::WouldBlock.into())
    }
    pub fn launch(&self, run: Run<'_>) -> Launch {
        let mut environment = self.environment.clone();
        environment.retain(|(key, _)| !run.environment.iter().any(|(k, _)| k == key));
        environment.extend(run.environment);
        Launch {
            binding: self.binding,
            program: self.program.clone(),
            cwd: run.cwd.to_owned(),
            environment,
            access: run.access,
            model: run
                .model
                .filter(|model| !model.is_empty())
                .map(str::to_owned),
            resume: run.resume.map(str::to_owned),
            instructions: run.instructions,
            mcp: run.mcp,
            tools: run.tools,
            agent: run.agent.map(str::to_owned),
            limits: Self::limits(),
        }
    }
    /// Run one prompt on the default agent; the daemon's stop cancels it.
    pub async fn run(
        &self,
        run: Run<'_>,
        prompt: &str,
        original: &SnapshotContext,
        sink: &mut impl Sink,
    ) -> Result<Outcome, agent::Error> {
        let _slot = self.slot().map_err(|error| match error.kind() {
            io::ErrorKind::Interrupted => agent::Error::Cancelled,
            _ => agent::Error::Agent("the agent is busy with other runs".into()),
        })?;
        let launch = self.launch(run);
        tokio::select! {
            biased;
            () = self.stop.cancelled() => Err(agent::Error::Cancelled),
            result = agent::run(&launch, prompt, original, sink) => result,
        }
    }
    /// The models the agent offers, listed once per daemon.
    pub async fn models(&self, cwd: &Path) -> io::Result<Vec<Model>> {
        if let Some(models) = self
            .models
            .lock()
            .map_err(|_| io::Error::other("lock"))?
            .clone()
        {
            return Ok(models);
        }
        let original = SnapshotContext::new(
            std::time::Instant::now() + Duration::from_secs(30),
            self.stop.clone(),
        );
        let models = agent::models(
            self.binding,
            &self.program,
            cwd,
            &self.environment,
            Self::limits(),
            &original,
        )
        .await?;
        *self.models.lock().map_err(|_| io::Error::other("lock"))? = Some(models.clone());
        Ok(models)
    }
    pub fn stop(&self) {
        self.stop.cancel();
    }
    /// Stop and wait until every running agent has ended.
    pub async fn shutdown(&self) -> io::Result<()> {
        self.stop();
        let _all = self
            .slots
            .acquire_many(SLOTS as u32)
            .await
            .map_err(io::Error::other)?;
        Ok(())
    }
}

/// Graphit's own MCP server for an agent on this machine: `graphit mcp` with the
/// installation directory, so it reaches this daemon.
pub(crate) fn local_mcp(
    installation: &graphit_core::project_paths::InstallationPaths,
) -> McpServer {
    let env = installation
        .brand()
        .environment_variable("GLOBAL_DIR")
        .ok()
        .zip(installation.root().to_str())
        .map(|(key, root)| vec![(key, root.to_owned())])
        .unwrap_or_default();
    McpServer {
        command: std::env::current_exe().unwrap_or_else(|_| "graphit".into()),
        args: vec!["mcp".into()],
        env,
    }
}

/// The read-only catalogue tools a read-only run may call, by bare name.
pub(crate) fn read_only_tools() -> Vec<String> {
    let brand = graphit_core::brand::Brand::default();
    crate::agent_catalog::surface(crate::agent_catalog::Surface::Root)
        .filter(|entry| entry.read_only)
        .map(|entry| entry.tool(&brand).name.to_string())
        .collect()
}

/// Render a feature job's text from Graphit's templates: the CLI wrapper for an agent Graphit
/// starts, or the MCP prompt for an agent already connected. `job` is set from `job`.
pub(crate) fn feature_text(
    transport: graphit_runtime::policy_instructions::FeatureTransport,
    job: graphit_runtime::policy_instructions::FeatureJob,
    variables: &[graphit_runtime::instructions::InstructionVariable<'_>],
) -> io::Result<String> {
    use graphit_runtime::instructions::{
        InstructionLimits, InstructionValue, InstructionVariable, render_instruction,
    };
    use std::num::{NonZeroU64, NonZeroUsize};
    let set = graphit_runtime::policy_instructions::feature_prompt(transport);
    let mut all = vec![InstructionVariable {
        name: "job",
        value: InstructionValue::Text(job.name()),
    }];
    all.extend(variables.iter().map(|v| InstructionVariable {
        name: v.name,
        value: v.value,
    }));
    let positive = |n| NonZeroUsize::new(n).expect("positive");
    let limits = InstructionLimits {
        max_templates: positive(16),
        max_template_bytes: positive(256 * 1024),
        max_values: positive(4096),
        max_variable_bytes: positive(16 * 1024 * 1024),
        max_output_bytes: positive(16 * 1024 * 1024),
        fuel: NonZeroU64::new(1_000_000).expect("positive"),
        recursion: positive(32),
    };
    let original = SnapshotContext::new(
        std::time::Instant::now() + Duration::from_secs(10),
        Cancellation::default(),
    );
    render_instruction(set.entry(), set.candidates(), &all, limits, &original)
        .map(|rendered| rendered.into_body())
        .map_err(io::Error::other)
}
