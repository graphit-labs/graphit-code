//! Opt-in PROJECT Dream: the default agent proposes a Memory consolidation, read-only, and
//! the automatic Records SDK validates and applies it.
use crate::{managed_roles, role_tool_server::RoleToolPolicy, source_server::SourcePolicy};
use graphit_ai::agent;
use graphit_auth::{
    AuthError, Permission, Principal, ProjectSelection, RoleDefinition, RunId, authorize,
};
use graphit_core::{
    artifact_store::PublicationScope,
    config::{ConfigKey, ConfigSnapshot},
    file_lock::Cancellation,
    module_settings::Module,
    project_identity::ProjectId,
    project_paths::ProjectPaths,
    version_context::VersionContext,
};
use graphit_daemon::{
    auth_startup::DaemonAuth,
    dream::{self, Application},
    supervisor::ProjectContext,
};
use graphit_hub::{
    ArtifactType, ConcreteVersion, NativeBinding, SourceRef, native::Role, policy::RequestContext,
};
use graphit_records::memory_store::{Memory, MemoryListFilter, MemoryListRead, NativeMemoryStore};
use graphit_runtime::{
    instructions::{InstructionOrigin, InstructionValue, InstructionVariable},
    policy_instructions::{FeatureJob, FeatureTransport, feature_prompt},
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    ffi::{OsStr, OsString},
    fmt, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{sync::watch, task::JoinHandle};
use zeroize::Zeroizing;

mod user;
pub(super) use user::ForegroundUserDream;

type Projects = Vec<(ProjectPaths, ProjectId, VersionContext)>;
const PERMISSIONS: [Permission; 2] = [
    Permission::Read(Module::Memory),
    Permission::WriteFencedMemory,
];

pub(super) fn enabled(config: &ConfigSnapshot) -> io::Result<bool> {
    config
        .get::<bool>(&ConfigKey::new("dream.enabled")?)
        .map(|v| v.unwrap_or(false))
}
struct Settings {
    /// Empty keeps the agent's own default model.
    model: String,
    /// An executable for the default agent; empty finds it on PATH.
    program: String,
    idle: Duration,
    duration: Duration,
    retries: u32,
    backoff: Duration,
}
impl Settings {
    fn text(config: &ConfigSnapshot, key: &str) -> io::Result<String> {
        config
            .get::<String>(&ConfigKey::new(key)?)?
            .filter(|value| !value.trim().is_empty() && !value.contains('\0'))
            .ok_or_else(|| io::ErrorKind::InvalidInput.into())
    }
    fn capture(config: &ConfigSnapshot) -> io::Result<Self> {
        let seconds = |key: &str, default| -> io::Result<Duration> {
            let n = config.get::<u64>(&ConfigKey::new(key)?)?.unwrap_or(default);
            let d = Duration::from_secs(n);
            if n == 0 || Instant::now().checked_add(d).is_none() {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            Ok(d)
        };
        let optional = |key: &str| -> io::Result<String> {
            Ok(config
                .get::<String>(&ConfigKey::new(key)?)?
                .filter(|value| !value.contains('\0'))
                .unwrap_or_default())
        };
        Ok(Self {
            model: optional("dream.model")?,
            program: optional("dream.program")?,
            idle: seconds("dream.idle_timeout", 7200)?,
            duration: seconds("dream.max_duration", 600)?,
            retries: config.get(&ConfigKey::new("dream.retries")?)?.unwrap_or(2),
            backoff: seconds("dream.backoff", 30)?,
        })
    }
}
struct Plan {
    #[cfg(test)]
    iteration_completed: Arc<tokio::sync::Notify>,
    auth: Arc<DaemonAuth>,
    projects: Arc<Projects>,
    selected: usize,
    policy: RoleToolPolicy,
    settings: Settings,
    binding: NativeBinding,
    source: SourceRef,
    policy_hash: [u8; 32],
    definition: RoleDefinition,
}
/// One Dream run: its role principal keeps the same Actor across attempts.
struct RunResidual {
    run: RunId,
    principal: Principal,
}
#[derive(Default)]
struct AttemptOwner {
    run: Option<RunResidual>,
    application: Option<Application>,
    cwd: Option<tempfile::TempDir>,
    cleanup_error: Option<io::Error>,
}
struct JobExit {
    owner: AttemptOwner,
    error: Option<io::Error>,
}
struct Job {
    context: ProjectContext,
    activity: watch::Sender<Instant>,
    receiver: Option<watch::Receiver<Instant>>,
    join: Option<JoinHandle<JobExit>>,
    exit: Option<JobExit>,
}
pub(super) struct ForegroundDream {
    plan: Arc<Plan>,
    stop: Cancellation,
    started: bool,
    jobs: Vec<Job>,
}
impl ForegroundDream {
    pub fn new(
        auth: Arc<DaemonAuth>,
        projects: Arc<Projects>,
        selected: usize,
        source_policy: SourcePolicy,
        config: ConfigSnapshot,
        original: &RequestContext<'_>,
    ) -> io::Result<Option<Self>> {
        if !enabled(&config)? {
            return Ok(None);
        }
        // Dream runs on the default agent; one without a headless driver cannot dream.
        let binding = source_policy.binding;
        if !binding.has_driver() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                crate::agent_service::Unavailable::NoDriver(binding).message(),
            ));
        }
        let settings = Settings::capture(&config)?;
        let agent = Settings::text(&config, "dream.agent")?;
        let agent_version: Option<String> = config.get(&ConfigKey::new("dream.agent_version")?)?;
        let policy = RoleToolPolicy::capture(source_policy, config)?;
        let (_, id, version) = projects.get(selected).ok_or(io::ErrorKind::InvalidInput)?;
        let caller = auth.issuer().installation_principal();
        authorize(&caller, Permission::Read(Module::Hub)).map_err(io::Error::other)?;
        let document = policy.source.registry.load()?;
        original.check()?;
        let artifact = if let Some(version) = &agent_version {
            let version =
                ConcreteVersion::new(version, policy.source.native_install.hub.projection())
                    .map_err(io::Error::other)?;
            document.get_version(ArtifactType::Agent, &agent, &version)
        } else {
            document.get(ArtifactType::Agent, &agent)
        }
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "selected Dream Hub Agent unavailable or ambiguous",
            )
        })?;
        let mut installations = artifact
            .installations
            .iter()
            .filter(|i| i.target.includes(binding));
        let installed = installations.next().ok_or(io::ErrorKind::NotFound)?;
        if installations.next().is_some() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let source = installed.original_source.clone();
        let observed = capture_agent(&source, original)?;
        let body = observed.body.as_deref().ok_or(io::ErrorKind::NotFound)?;
        let mut renderer = graphit_hub::native::RenderContext::new(
            policy.source.content,
            original.cancellation(),
            original.snapshot().required_deadline()?,
        )
        .map_err(io::Error::other)?;
        graphit_hub::native::AgentDescriptor::parse(body.as_bytes(), &mut renderer)
            .map_err(io::Error::other)?;
        let policy_hash: [u8; 32] = Sha256::digest(body.as_bytes()).into();
        let definition =
            RoleDefinition::new(Role::Dream, &source, binding, &PERMISSIONS, policy_hash)
                .map_err(io::Error::other)?;
        let context = ProjectContext {
            id: *id,
            version: version.clone(),
        };
        let (activity, receiver) = watch::channel(Instant::now());
        Ok(Some(Self {
            plan: Arc::new(Plan {
                #[cfg(test)]
                iteration_completed: Arc::new(tokio::sync::Notify::new()),
                auth,
                projects,
                selected,
                policy,
                settings,
                binding,
                source,
                policy_hash,
                definition,
            }),
            stop: Cancellation::default(),
            started: false,
            jobs: vec![Job {
                context,
                activity,
                receiver: Some(receiver),
                join: None,
                exit: None,
            }],
        }))
    }
    pub fn activity_sender(&self, selected: &ProjectContext) -> Option<watch::Sender<Instant>> {
        self.jobs
            .iter()
            .find(|job| {
                job.context.id == selected.id
                    && job.context.version == selected.version
                    && job.context.root() == selected.root()
            })
            .map(|job| job.activity.clone())
    }
    pub async fn start(
        &mut self,
        environment: Vec<(OsString, OsString)>,
        original: &RequestContext<'_>,
    ) -> io::Result<()> {
        if self.started || self.stop.is_cancelled() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let root = self.plan.policy.source.installation.root();
        let program = if self.plan.settings.program.is_empty() {
            agent::resolve(self.plan.binding, &environment, root).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    crate::agent_service::Unavailable::NotInstalled(self.plan.binding).message(),
                )
            })?
        } else {
            resolve_program(&self.plan.settings.program, &environment, root)?
        };
        original.snapshot().required_deadline()?;
        self.started = true;
        for job in &mut self.jobs {
            let activity = job.receiver.take().ok_or(io::ErrorKind::AlreadyExists)?;
            let plan = Arc::clone(&self.plan);
            let stop = self.stop.clone();
            let program = program.clone();
            let environment = environment.clone();
            job.join = Some(tokio::spawn(async move {
                run(plan, activity, stop, program, environment).await
            }));
        }
        Ok(())
    }
    pub(crate) fn is_stopping(&self) -> bool {
        self.stop.is_cancelled()
    }
    pub fn cancel(&self) {
        self.stop.cancel();
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn iteration_completion(&self) -> Arc<tokio::sync::Notify> {
        Arc::clone(&self.plan.iteration_completed)
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn retained_application(
        &self,
    ) -> Option<(
        &Application,
        RunId,
        &Principal,
        &graphit_hub::native::RoleCredentialReference,
    )> {
        let owner = &self.jobs.first()?.exit.as_ref()?.owner;
        let run = owner.run.as_ref()?;
        Some((
            owner.application.as_ref()?,
            run.run,
            &run.principal,
            self.plan.definition.reference(),
        ))
    }
    pub async fn next(&mut self) -> io::Result<()> {
        let job = self.jobs.first_mut().ok_or(io::ErrorKind::InvalidInput)?;
        if let Some(join) = job.join.as_mut() {
            let exit = match join.await {
                Ok(exit) => exit,
                Err(error) => JobExit {
                    owner: AttemptOwner::default(),
                    error: Some(io::Error::other(DreamCause::Join(Arc::new(error)))),
                },
            };
            job.join = None;
            job.exit = Some(exit);
        }
        match job.exit.as_mut().and_then(|exit| exit.error.take()) {
            Some(error) => Err(error),
            None if self.stop.is_cancelled() => Ok(()),
            None => Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "Dream job ended",
            )),
        }
    }
    /// Joins remain borrowed until observed; interrupted cleanup retains each owner.
    pub async fn shutdown(&mut self) -> io::Result<()> {
        self.cancel();
        for job in &mut self.jobs {
            if let Some(join) = job.join.as_mut() {
                let exit = match join.await {
                    Ok(exit) => exit,
                    Err(error) => JobExit {
                        owner: AttemptOwner::default(),
                        error: Some(io::Error::other(DreamCause::Join(Arc::new(error)))),
                    },
                };
                job.join = None;
                job.exit = Some(exit);
            }
        }
        for job in &mut self.jobs {
            if let Some(exit) = &mut job.exit {
                // Each attempt's run reaped its process tree before returning.
                exit.owner.cwd = None;
                if let Some(run) = exit.owner.run.as_ref() {
                    let closed = close_run(&self.plan, run);
                    // Physical ownership has drained; release inert proposal data
                    // independently of whether Auth can formally close this old handle.
                    exit.owner.application = None;
                    match closed {
                        Ok(()) => {
                            exit.owner.run = None;
                        }
                        Err(error)
                            if error
                                .get_ref()
                                .and_then(|e| e.downcast_ref::<AuthError>())
                                .is_some_and(|e| {
                                    matches!(e, AuthError::Denied | AuthError::Expired)
                                }) =>
                        {
                            exit.owner.run = None;
                            exit.owner.cleanup_error.get_or_insert(error);
                        }
                        Err(error) => {
                            exit.owner.cleanup_error.get_or_insert(error);
                        }
                    }
                }
            }
        }
        // Consume diagnostics only after the last await, so interrupted shutdown
        // cannot lose the original job failure.
        for job in &mut self.jobs {
            if let Some(error) = job.exit.as_mut().and_then(|exit| exit.error.take()) {
                return Err(error);
            }
        }
        for job in &mut self.jobs {
            if let Some(error) = job
                .exit
                .as_mut()
                .and_then(|exit| exit.owner.cleanup_error.take())
            {
                return Err(error);
            }
        }
        if self.jobs.iter().any(|job| {
            job.exit
                .as_ref()
                .is_some_and(|exit| exit.owner.cwd.is_some() || exit.owner.run.is_some())
        }) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(())
    }
}

impl Drop for ForegroundDream {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn close_run(plan: &Plan, run: &RunResidual) -> io::Result<()> {
    plan.auth
        .issuer()
        .close_run(run.run)
        .map_err(io::Error::other)
}
fn capture_agent(
    source: &SourceRef,
    original: &RequestContext<'_>,
) -> io::Result<managed_roles::TemplateObservation> {
    let root = source.directory().as_path();
    managed_roles::capture_template(
        root,
        Path::new("AGENT.md"),
        InstructionOrigin::Hub,
        original,
    )
}
fn resolve_program(
    program: &str,
    environment: &[(OsString, OsString)],
    cwd: &Path,
) -> io::Result<PathBuf> {
    let path = Path::new(program);
    if path.is_absolute() {
        return Ok(path.to_owned());
    }
    if path.components().count() != 1 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let paths = environment
        .iter()
        .find(|(key, _)| key == OsStr::new("PATH"))
        .map(|(_, value)| value)
        .ok_or(io::ErrorKind::NotFound)?;
    which::which_in(program, Some(paths), cwd).map_err(io::Error::other)
}
/// How a bounded run of Dream attempts ended.
enum Attempts {
    Done,
    /// Stopped, unretryable for this owner, or its between-attempt cleanup failed.
    Fatal(io::Error),
    /// Every configured retry failed; the last error.
    Exhausted(io::Error),
}
/// Run `attempt` at most `1 + retries` times; it owns `owner` while running and
/// hands it back. After a retryable failure, `between` releases attempt state,
/// then the backoff waits unless `stop` fires.
async fn retry<O, F: Future<Output = (O, io::Result<()>)>>(
    settings: &Settings,
    stop: &Cancellation,
    owner: &mut O,
    mut attempt: impl FnMut(O) -> F,
    fatal: impl Fn(&O) -> bool,
    mut between: impl FnMut(&mut O) -> io::Result<()>,
) -> Attempts
where
    O: Default,
{
    let mut retries = settings.retries;
    loop {
        let (returned, result) = attempt(std::mem::take(owner)).await;
        *owner = returned;
        let Err(error) = result else {
            return Attempts::Done;
        };
        if stop.is_cancelled() || fatal(owner) {
            return Attempts::Fatal(error);
        }
        if retries == 0 {
            return Attempts::Exhausted(error);
        }
        retries -= 1;
        if let Err(error) = between(owner) {
            return Attempts::Fatal(error);
        }
        tokio::select! {
            biased;
            () = stop.cancelled() => return Attempts::Fatal(io::ErrorKind::Interrupted.into()),
            () = tokio::time::sleep(settings.backoff) => (),
        }
    }
}
async fn run(
    plan: Arc<Plan>,
    mut activity: watch::Receiver<Instant>,
    stop: Cancellation,
    program: PathBuf,
    environment: Vec<(OsString, OsString)>,
) -> JobExit {
    let mut owner = AttemptOwner::default();
    'activity: loop {
        let generation = *activity.borrow_and_update();
        let Some(due) = generation.checked_add(plan.settings.idle) else {
            return JobExit {
                owner,
                error: Some(io::ErrorKind::InvalidInput.into()),
            };
        };
        tokio::select! {
            biased;
            () = stop.cancelled() => return JobExit { owner, error: None },
            changed = activity.changed() => {
                if changed.is_err() { return JobExit { owner, error: Some(io::ErrorKind::BrokenPipe.into()) }; }
                continue;
            },
            () = tokio::time::sleep_until(due.into()) => (),
        }
        let (plan_ref, stop_ref) = (&*plan, &stop);
        let (program_ref, environment_ref) = (program.as_path(), environment.as_slice());
        let attempts = retry(
            &plan.settings,
            &stop,
            &mut owner,
            |mut owner| async move {
                let result =
                    perform(plan_ref, stop_ref, program_ref, environment_ref, &mut owner).await;
                (owner, result)
            },
            |owner| owner.cwd.is_some(),
            |owner| {
                // A prepared application keeps this same Run/Actor. Native-only
                // failures close their run before a fresh proposal can be admitted.
                if owner.application.is_none() {
                    if let Some(run) = owner.run.as_ref() {
                        close_run(&plan, run)?;
                    }
                    owner.run = None;
                }
                Ok(())
            },
        )
        .await;
        match attempts {
            Attempts::Done => (),
            Attempts::Fatal(error) => {
                return JobExit {
                    owner,
                    error: Some(error),
                };
            }
            Attempts::Exhausted(error) => {
                if owner.application.is_none() && activity.has_changed().unwrap_or(false) {
                    if let Some(run) = owner.run.as_ref()
                        && let Err(error) = close_run(&plan, run)
                    {
                        return JobExit {
                            owner,
                            error: Some(error),
                        };
                    }
                    owner = AttemptOwner::default();
                    continue 'activity;
                }
                return JobExit {
                    owner,
                    error: Some(error),
                };
            }
        }
        if let Some(run) = owner.run.as_ref()
            && let Err(error) = close_run(&plan, run)
        {
            return JobExit {
                owner,
                error: Some(error),
            };
        }
        owner = AttemptOwner::default();
        #[cfg(test)]
        plan.iteration_completed.notify_one();
        // Only consume the generation that produced this result. A receipt-time
        // activity arriving during the operation remains due for its own idle wait.
        if activity.has_changed().unwrap_or(false) {
            continue;
        }
        tokio::select! {
            biased;
            () = stop.cancelled() => return JobExit { owner, error: None },
            changed = activity.changed() => {
                if changed.is_err() { return JobExit { owner, error: Some(io::ErrorKind::BrokenPipe.into()) }; }
            },
        }
    }
}

async fn perform(
    plan: &Plan,
    stop: &Cancellation,
    program: &Path,
    environment: &[(OsString, OsString)],
    owner: &mut AttemptOwner,
) -> io::Result<()> {
    let original = RequestContext::new(
        plan.policy.source.content,
        stop,
        Instant::now()
            .checked_add(plan.settings.duration)
            .ok_or(io::ErrorKind::InvalidInput)?,
    )
    .map_err(io::Error::other)?;
    let (paths, id, version) = &plan.projects[plan.selected];
    let captured = PublicationScope::project(paths, *id)?;
    let issuer = plan.auth.issuer();
    let caller = issuer.installation_principal();
    if owner.run.is_none() {
        let issued = issuer
            .issue_role(
                &caller,
                &plan.definition,
                ProjectSelection {
                    scope: &captured,
                    version,
                },
                &PERMISSIONS,
                plan.settings.duration,
            )
            .map_err(io::Error::other)?;
        let principal = issuer
            .verify_role(issued.bearer.expose_for_transport())
            .map_err(io::Error::other)?;
        owner.run = Some(RunResidual {
            run: issued.run,
            principal,
        });
    }
    let principal = &owner
        .run
        .as_ref()
        .ok_or(io::ErrorKind::InvalidInput)?
        .principal
        .clone();
    let agent = capture_agent(&plan.source, &original)?;
    let authored = agent.body.as_deref().ok_or(io::ErrorKind::NotFound)?;
    if <[u8; 32]>::from(Sha256::digest(authored.as_bytes())) != plan.policy_hash {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Dream Agent changed after definition capture",
        ));
    }
    if owner.application.is_none() {
        let memories = match NativeMemoryStore::list(
            original.snapshot(),
            principal,
            MemoryListFilter::default(),
            plan.policy.memory_read,
        )
        .await
        .map_err(|e| io::Error::other(DreamCause::Memory(e)))?
        {
            MemoryListRead::NoCorpus => return Ok(()),
            MemoryListRead::Published { memories, .. } => memories,
        };
        if memories.is_empty() {
            return Ok(());
        }
        let corpus = Zeroizing::new(
            serde_json::to_string(&memories.iter().map(CorpusMemory::from).collect::<Vec<_>>())
                .map_err(io::Error::other)?,
        );
        let attempt_id = operation_id()?;
        let project_id = id.to_string();
        let set = feature_prompt(FeatureTransport::Cli);
        let sources = crate::instruction_overrides::InstructionSources::capture(
            plan.auth.issuer(),
            &plan.policy.source,
            Some(paths),
            &original,
        )?;
        // The `dream` job text, shared with the MCP prompt of that name, plus the corpus.
        let prompt = sources
            .render(
                set.entry(),
                set.candidates(),
                &[
                    InstructionVariable {
                        name: "job",
                        value: InstructionValue::Text(FeatureJob::Dream.name()),
                    },
                    InstructionVariable {
                        name: "project_id",
                        value: InstructionValue::Text(&project_id),
                    },
                    InstructionVariable {
                        name: "project_version",
                        value: InstructionValue::Text(version.version()),
                    },
                    InstructionVariable {
                        name: "memories_json",
                        value: InstructionValue::Text(&corpus),
                    },
                ],
                plan.policy.instructions,
                &original,
            )
            .map_err(io::Error::other)?;
        authorize(
            &caller,
            Permission::External(graphit_auth::ExternalEffect::NativeLaunch),
        )
        .map_err(io::Error::other)?;
        // A private empty directory: the agent reads nothing but the corpus it is given.
        let cwd = tempfile::Builder::new()
            .prefix("graphit-dream-")
            .tempdir()?;
        if cwd.path().starts_with(paths.root()) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let launch = agent::Launch {
            binding: plan.binding,
            program: program.to_owned(),
            cwd: cwd.path().to_owned(),
            environment: environment.to_vec(),
            access: agent::Access::ReadOnly,
            model: Some(plan.settings.model.clone()).filter(|model| !model.is_empty()),
            resume: None,
            instructions: None,
            mcp: None,
            tools: Some(Vec::new()),
            agent: None,
            isolated: false,
            limits: graphit_process::Limits {
                stdout_bytes: plan.policy.source.content.max_output_bytes,
                ..crate::agent_service::AgentService::limits()
            },
        };
        owner.cwd = Some(cwd);
        let proposal = agent::run(
            &launch,
            &prompt.into_body(),
            original.snapshot(),
            &mut |_| Ok(()),
        )
        .await;
        // A returned run has ended its process tree, so its cwd can go.
        owner.cwd = None;
        let outcome = proposal.map_err(|error| io::Error::other(DreamCause::Native(error)))?;
        let answer = Zeroizing::new(json_document(&outcome.answer).to_owned());
        original.check()?;

        let recipe = dream::recipe::prepare(
            &answer,
            &memories,
            &attempt_id,
            plan.policy.memory_write.max_input_bytes,
            original.snapshot(),
        )
        .map_err(|e| io::Error::other(DreamCause::Recipe(e)))?;
        owner.application = Some(Application::new(recipe));
    }

    owner
        .application
        .as_mut()
        .ok_or(io::ErrorKind::InvalidInput)?
        .apply(original.snapshot(), principal, plan.policy.memory_write)
        .await
        .map_err(|e| io::Error::other(DreamCause::Memory(e)))
}
fn operation_id() -> io::Result<String> {
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(io::Error::other)?;
    Ok(format!("dream-{}", hex::encode(random)))
}
#[derive(Serialize)]
struct CorpusMemory<'a> {
    id: graphit_records::memory_store::MemoryId,
    revision: u64,
    title: &'a str,
    body: &'a str,
    classification: &'static str,
    mandatory: bool,
    important: bool,
}
impl<'a> From<&'a Memory> for CorpusMemory<'a> {
    fn from(memory: &'a Memory) -> Self {
        use graphit_records::memory_attributes::MemoryClass;
        Self {
            id: memory.id,
            revision: memory.revision,
            title: &memory.title,
            body: &memory.body,
            classification: match memory.attributes.classification {
                MemoryClass::Fact => "fact",
                MemoryClass::Skill => "skill",
                MemoryClass::Tension => "tension",
                MemoryClass::Decision => "decision",
                MemoryClass::Convention => "convention",
                MemoryClass::Correction => "correction",
            },
            mandatory: memory.attributes.mandatory,
            important: memory.attributes.important,
        }
    }
}
/// The JSON document in an agent's answer, without any fences or prose around it.
fn json_document(answer: &str) -> &str {
    match (answer.find('{'), answer.rfind('}')) {
        (Some(start), Some(end)) if start < end => &answer[start..=end],
        _ => answer.trim(),
    }
}
enum DreamCause {
    Join(Arc<tokio::task::JoinError>),
    Native(agent::Error),
    Recipe(dream::recipe::RecipeError),
    Memory(graphit_records::memory_store::MemoryStoreError),
}
impl fmt::Debug for DreamCause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Native(error) => f.debug_tuple("DreamNativeFailure").field(error).finish(),
            Self::Memory(error) => {
                use graphit_records::memory_store::MemoryStoreError;
                match error {
                    MemoryStoreError::Auth(cause) => {
                        f.debug_tuple("DreamMemoryAuth").field(cause).finish()
                    }
                    MemoryStoreError::Invalid(label) | MemoryStoreError::Limit(label) => {
                        f.debug_tuple("DreamMemoryPolicy").field(label).finish()
                    }
                    MemoryStoreError::RevisionConflict { expected, actual } => f
                        .debug_struct("DreamMemoryRevisionConflict")
                        .field("expected", expected)
                        .field("actual", actual)
                        .finish(),
                    _ => f
                        .debug_tuple("DreamMemoryFailure")
                        .field(&std::mem::discriminant(error))
                        .finish(),
                }
            }
            _ => fmt::Display::fmt(self, f),
        }
    }
}
impl fmt::Display for DreamCause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Join(_) => "Dream job join failed",
            Self::Native(_) => "Dream native proposal failed",
            Self::Recipe(_) => "Dream recipe rejected",
            Self::Memory(_) => "Dream Memory operation failed",
        })
    }
}
impl std::error::Error for DreamCause {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Join(error) => Some(error.as_ref()),
            Self::Native(error) => Some(error),
            Self::Recipe(error) => Some(error),
            Self::Memory(error) => Some(error),
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod shutdown_tests {
    use super::*;

    #[tokio::test]
    async fn original_job_failure_precedes_cleanup_failure() {
        let (_temp, source, mut dream) =
            crate::foreground_source::foreground_memory_jobs_tests::dream_shutdown_fixture()
                .await
                .unwrap();
        let joined: JoinHandle<JobExit> = tokio::spawn(async {
            panic!("original Dream job failed");
        });
        let joined = match joined.await {
            Err(error) => error,
            Ok(_) => panic!("job must fail with a real join error"),
        };
        let original_id = joined.id();
        dream.jobs[0].exit = Some(JobExit {
            owner: AttemptOwner {
                cleanup_error: Some(io::Error::other("later Dream cleanup failure")),
                ..AttemptOwner::default()
            },
            error: Some(io::Error::other(DreamCause::Join(Arc::new(joined)))),
        });
        let error = dream.shutdown().await.unwrap_err();
        assert!(
            matches!(error.get_ref().and_then(|error| error.downcast_ref::<DreamCause>()), Some(DreamCause::Join(join)) if join.is_panic() && join.id() == original_id)
        );
        assert!(dream.jobs[0].exit.as_ref().unwrap().error.is_none());
        let cleanup = dream.shutdown().await.unwrap_err();
        assert_eq!(cleanup.to_string(), "later Dream cleanup failure");
        dream.shutdown().await.unwrap();
        drop(dream);
        source.shutdown().await.unwrap();
    }
}
