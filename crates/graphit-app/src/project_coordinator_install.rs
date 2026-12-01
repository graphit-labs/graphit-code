//! Publish the product's authorial Coordinator through the real PROJECT SDKs.
use crate::{managed_roles::InstallResources, project_hook_install};
use graphit_auth::{ExternalEffect, Permission, ProjectSelection, authorize};
use graphit_core::{
    artifact_store::{
        ArtifactChange, ArtifactKey, ArtifactMode, ArtifactStore, CopyPolicy, GeneratedNode,
        PayloadMode, PayloadPolicy, PublicationScope, ValidatedPayloadPlan,
    },
    native_path::NativePath,
    project_identity::{ProjectId, ProjectIdentityStore},
};
use graphit_hub::{
    ArtifactType, NativeBinding,
    native::{
        AgentDescriptor, NativeAgentRuntime, RenderContext, ToolGrants,
        mcp_config::{NativeServerSpec, NativeServerTransport},
        render_agent_with_native_mcp,
        shared_document::SharedDocumentStore,
    },
    policy::RequestContext,
    publication::{PublicationFailure, ScopedCoordinator},
    registry::{HubLimits, HubRegistry, consumer_for_artifact},
};
use graphit_runtime::instructions::{
    CapturedInstruction, InstructionLimits, InstructionOrigin, InstructionValue,
    InstructionVariable,
};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    num::{NonZeroU64, NonZeroUsize},
    path::PathBuf,
};

pub mod client;
pub const ROUTE: &str = "/admin/coordinator";
pub const ARTIFACT_ID: &str = "graphit/coordinator";
/// Producer of the Hub records earlier versions wrote for the Coordinator.
pub(crate) const PRODUCER: &str = "01KSH1CRFFG8Z74B5ZS78WW808";
const DESCRIPTOR: &str = include_str!("../../../templates/agent-instructions/coordinator/AGENT.md");
const PROMPT: &str = include_str!("../../../templates/agent-instructions/coordinator/prompt.md");
const PERSISTENCE: &str =
    include_str!("../../../templates/agent-instructions/shared/persistence-boundary.md");

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CoordinatorRequest {
    pub operation: project_hook_install::HookOperation,
    pub binding: NativeBinding,
    pub kimi_config_dir: Option<PathBuf>,
    pub project_dir: PathBuf,
    pub project_version: Option<String>,
}
#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CoordinatorOutcome {
    pub profile: Option<String>,
    pub publication: Option<String>,
    pub mcp: Option<String>,
    pub hooks: Vec<project_hook_install::HookEffect>,
    pub failure: Option<String>,
}
pub struct CoordinatorExecution {
    pub outcome: CoordinatorOutcome,
    pub cause: Option<io::Error>,
}

pub fn execute(
    resources: InstallResources<'_>,
    credential: &str,
    input: &CoordinatorRequest,
    original: &RequestContext<'_>,
) -> CoordinatorExecution {
    let mut outcome = CoordinatorOutcome::default();
    let result = (|| -> io::Result<()> {
        original.check()?;
        let caller = resources
            .auth
            .issuer()
            .authenticate_runtime(credential)
            .map_err(denied)?;
        authorize(&caller, Permission::Configure).map_err(denied)?;
        authorize(
            &caller,
            Permission::External(ExternalEffect::PublishedFilesystem),
        )
        .map_err(denied)?;
        let selection = crate::managed_roles::InstallRequest {
            project_dir: Some(input.project_dir.clone()),
            project_version: input.project_version.clone(),
            binding: None,
            roles: Vec::new(),
            skills_only: false,
            rules: Vec::new(),
            skill_aliases: Default::default(),
            skill_bundles: Default::default(),
            module_skill: None,
        };
        let (paths, id, version) = crate::managed_roles::select_project(
            resources.projects,
            resources.current,
            &selection,
        )?;
        let scope = PublicationScope::project(paths, *id)?;
        if version.scope() != scope.owner_root() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        caller
            .with_project(ProjectSelection {
                scope: &scope,
                version,
            })
            .map_err(denied)?;
        let before = || -> io::Result<()> { original.check() };
        before()?;
        let hub = &resources.policy.native_install.hub;
        let binding = input.binding;
        let name = format!("{}-coordinator", paths.brand().key());
        let server_name = paths.brand().key();
        let hook_request = project_hook_install::HookRequest {
            operation: input.operation,
            binding,
            kimi_config_dir: input.kimi_config_dir.clone(),
            profile: (binding == NativeBinding::KiroV3).then(|| format!("{name}.md")),
            project_dir: input.project_dir.clone(),
            project_version: input.project_version.clone(),
        };
        hook_request.validate()?;
        let host = crate::host_install::Target {
            installation: &resources.policy.installation,
            project: paths,
            binding,
            timeout: resources.policy.timeout,
            kimi_home: input.kimi_config_dir.clone(),
        };
        let mcp = NativeServerSpec {
            name: server_name.into(),
            transport: NativeServerTransport::Stdio {
                command: paths.brand().binary_name().into(),
                args: vec!["mcp".into(), "--stdio".into()],
                env: Default::default(),
                env_vars: project_hook_install::client::mcp_environment_variables(
                    paths.brand(),
                    binding,
                )?,
                cwd: None,
            },
        }
        .plan(binding)
        .map_err(io::Error::other)?;
        // Earlier versions published a coordinator profile for these agents; AGENTS.md
        // now carries the mandates, so only Kiro keeps one.
        let legacy_profile = matches!(
            binding,
            NativeBinding::Claude
                | NativeBinding::Codex
                | NativeBinding::Cursor
                | NativeBinding::KiroV3
                | NativeBinding::OpenCode
                | NativeBinding::Qwen
                | NativeBinding::Kimi
        );
        let remove_profile = |outcome: &mut CoordinatorOutcome| -> io::Result<()> {
            if !legacy_profile {
                return Ok(());
            }
            let core = ArtifactStore::new(scope.clone(), hub.artifacts());
            let identity = ProjectIdentityStore::at(paths)
                .load()?
                .ok_or(io::ErrorKind::NotFound)?;
            if identity.id() != *id {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let registry = HubRegistry::project(paths, &identity, hub.hub())?;
            let coordinator =
                ScopedCoordinator::new(registry, core, NativePath::new(paths.root().into())?)?;
            let key = profile_key(binding)?;
            before()?;
            let mut writer = coordinator.writer(original).map_err(publication_error)?;
            match writer.remove(&key) {
                Ok(result) => outcome.publication = Some(format!("{:?}", result.change)),
                Err(error) => {
                    outcome.publication = Some(format!("{:?}", error.effect));
                    return Err(publication_error(error));
                }
            }
            Ok(())
        };
        if input.operation == project_hook_install::HookOperation::Remove {
            let core = ArtifactStore::new(scope.clone(), hub.artifacts());
            remove_profile(&mut outcome)?;
            if binding == NativeBinding::KiroV3 {
                // The complete Hub profile was removed above. Other owned hook
                // tuples belong to independently installed profile integrations.
                let target = paths.root().join(".kiro/agents");
                let state = paths.root().join(".kiro/.graphit-shared-documents");
                if state.try_exists()? {
                    let shared = SharedDocumentStore::open(&state)?;
                    for profile in
                        shared.owned_kiro_profiles(&target, &core, hub.shared(), original)?
                    {
                        before()?;
                        let request = project_hook_install::HookRequest {
                            profile: Some(profile.clone()),
                            ..hook_request.clone()
                        };
                        request.validate()?;
                        let plans = project_hook_install::kiro_plans(
                            &resources, &request, paths, original,
                        )?;
                        let mut writer =
                            shared.writer(&target, &profile, &core, hub.shared(), original)?;
                        for plan in &plans {
                            before()?;
                            let change = writer.remove_kiro_profile_hook(plan, hub.content())?;
                            outcome.hooks.push(project_hook_install::HookEffect {
                                event: plan.native_trigger().into(),
                                change: format!("{change:?}"),
                            });
                        }
                    }
                }
                outcome.mcp = project_hook_install::native_publication::publish_mcp(
                    &resources,
                    &hook_request,
                    paths.root(),
                    &core,
                    Some(&mcp),
                    original,
                    &before,
                )?;
            }
            let report = crate::host_install::remove(&host)?;
            outcome.hooks.extend(host_effects(&report));
            return before();
        }
        if binding != NativeBinding::KiroV3 {
            // Other agents read the mandates from AGENTS.md; no coordinator profile.
            remove_profile(&mut outcome)?;
            let report = crate::host_install::sync(&host, original.snapshot())?;
            outcome.hooks = host_effects(&report);
            return before();
        }
        before()?;
        let variables = [
            InstructionVariable {
                name: "brand",
                value: InstructionValue::Text(server_name),
            },
            InstructionVariable {
                name: "agent_name",
                value: InstructionValue::Text(&name),
            },
            InstructionVariable {
                name: "mcp_server_name",
                value: InstructionValue::Text(server_name),
            },
        ];
        let defaults = [
            CapturedInstruction {
                name: "coordinator/AGENT.md",
                origin: InstructionOrigin::CompiledDefault,
                markdown: DESCRIPTOR,
            },
            CapturedInstruction {
                name: "coordinator/prompt.md",
                origin: InstructionOrigin::CompiledDefault,
                markdown: PROMPT,
            },
            CapturedInstruction {
                name: "shared/persistence-boundary.md",
                origin: InstructionOrigin::CompiledDefault,
                markdown: PERSISTENCE,
            },
            CapturedInstruction {
                name: "shared/agent-workflow.md",
                origin: InstructionOrigin::CompiledDefault,
                markdown: include_str!(
                    "../../../templates/agent-instructions/shared/agent-workflow.md"
                ),
            },
        ];
        let sources = crate::instruction_overrides::InstructionSources::capture(
            resources.auth.issuer(),
            resources.policy,
            Some(paths),
            original,
        )?;
        let content = hub.content();
        let nz = |n| NonZeroUsize::new(n).ok_or(io::ErrorKind::InvalidInput);
        let limits = InstructionLimits {
            max_templates: nz(content.max_collection_entries)?,
            max_template_bytes: nz(content.max_input_bytes)?,
            max_values: nz(content.max_nodes)?,
            max_variable_bytes: nz(content.max_input_bytes)?,
            max_output_bytes: nz(content.max_output_bytes)?,
            fuel: NonZeroU64::new(
                u64::try_from(content.max_nodes)
                    .map_err(io::Error::other)?
                    .checked_mul(16)
                    .ok_or(io::ErrorKind::InvalidInput)?,
            )
            .ok_or(io::ErrorKind::InvalidInput)?,
            recursion: nz(content.max_depth.min(500))?,
        };
        let instruction = sources
            .render(
                "coordinator/AGENT.md",
                &defaults,
                &variables,
                limits,
                original,
            )
            .map_err(io::Error::other)?;
        let instruction = graphit_runtime::policy_instructions::append_coordinator_mandates(
            instruction.into_body(),
            paths.brand(),
            limits,
            original.snapshot(),
        )
        .map_err(io::Error::other)?;
        let mut renderer = RenderContext::new(
            content,
            original.cancellation(),
            original.snapshot().required_deadline()?,
        )
        .map_err(io::Error::other)?;
        let descriptor = AgentDescriptor::parse(instruction.as_bytes(), &mut renderer)
            .map_err(io::Error::other)?;
        let grants = ToolGrants::native(binding, descriptor.read_only(), descriptor.allows_shell());
        let hooks = project_hook_install::kiro_plans(&resources, &hook_request, paths, original)?;
        let rendered = render_agent_with_native_mcp(
            binding,
            &descriptor,
            Some(&name),
            &grants,
            NativeAgentRuntime {
                mcp: &mcp,
                kiro_hooks: &hooks,
            },
            &mut renderer,
        )
        .map_err(io::Error::other)?;
        let core = ArtifactStore::new(scope.clone(), hub.artifacts());
        let key = profile_key(binding)?;
        forget_hub_record(paths, *id, &core, &key, hub.hub(), original)?;
        let destination = paths.root().join(&rendered.relative_entry);
        fs::create_dir_all(destination.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        let mode = PayloadMode::private_file();
        let plan = ValidatedPayloadPlan::generated(
            [GeneratedNode::file(PathBuf::new(), rendered.bytes, mode)?],
            &PayloadPolicy::new(
                graphit_fs::NodeKind::File,
                mode,
                core.limits().copy_limits(),
            ),
            original.snapshot(),
        )?;
        before()?;
        let mut writer = core
            .writer_with_context(original.snapshot())
            .map_err(io::Error::other)?;
        let change = match writer.publish_generated(
            &key,
            &plan,
            &destination,
            graphit_fs::NodeKind::File,
            ArtifactMode::Copy(CopyPolicy::RejectEntryLinks),
        ) {
            // An identical profile someone else placed is used in place, not adopted.
            Err(error)
                if error.kind() == io::ErrorKind::AlreadyExists
                    && writer
                        .matches_unowned_generated(&key, &plan, &destination)
                        .map_err(io::Error::other)? =>
            {
                ArtifactChange::Unchanged
            }
            result => result.map_err(|error| {
                outcome.publication = Some(format!("{:?}", error.effect()));
                io::Error::new(error.kind(), error)
            })?,
        };
        outcome.profile = Some(rendered.relative_entry);
        outcome.hooks = hooks
            .iter()
            .map(|hook| project_hook_install::HookEffect {
                event: hook.native_trigger().into(),
                change: "PublishedInProfile".into(),
            })
            .collect();
        outcome.publication = Some(format!("{change:?}"));
        before()?;
        outcome.mcp = project_hook_install::native_publication::publish_mcp(
            &resources,
            &hook_request,
            paths.root(),
            &core,
            Some(&mcp),
            original,
            &before,
        )?;
        let report = crate::host_install::sync(&host, original.snapshot())?;
        outcome.hooks.extend(host_effects(&report));
        before()?;
        before()
    })();
    let cause = result.err();
    if let Some(error) = &cause {
        if let Some(applied) = error.get_ref().and_then(|cause| {
            cause.downcast_ref::<
                graphit_hub::native::shared_document::SharedDocumentPublicationError,
            >()
        }) {
            outcome.publication = Some(format!("{:?}", applied.effect()));
        }
        eprintln!(
            "Coordinator installation failure: publication={:?}, io_kind={:?}, os_code={:?}",
            outcome.publication,
            error.kind(),
            error.raw_os_error(),
        );
        outcome.failure = Some(
            match error.kind() {
                io::ErrorKind::PermissionDenied => "Coordinator authority denied",
                io::ErrorKind::Interrupted => "Coordinator installation cancelled",
                io::ErrorKind::TimedOut => "Coordinator installation deadline",
                _ => "Coordinator installation failed",
            }
            .into(),
        );
    }
    CoordinatorExecution { outcome, cause }
}
/// The owned key of a binding's coordinator profile.
fn profile_key(binding: NativeBinding) -> io::Result<ArtifactKey> {
    graphit_hub::InstallationTarget::for_artifact(binding, ArtifactType::Agent)
        .key(ArtifactType::Agent, ARTIFACT_ID)
}

/// Earlier versions also listed Kiro's profile in the Hub, sourced from a copy of the
/// compiled-in text beside the executable. Drop that record; the owned file stays and
/// is updated in place.
fn forget_hub_record(
    paths: &graphit_core::project_paths::ProjectPaths,
    id: ProjectId,
    core: &ArtifactStore,
    key: &ArtifactKey,
    limits: HubLimits,
    original: &RequestContext<'_>,
) -> io::Result<()> {
    let identity = ProjectIdentityStore::at(paths)
        .load()?
        .ok_or(io::ErrorKind::NotFound)?;
    if identity.id() != id {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let registry = HubRegistry::project(paths, &identity, limits)?;
    let consumer = consumer_for_artifact(core.publication_slot(), ArtifactType::Agent);
    if registry
        .load()?
        .get_for_consumer(&consumer, ArtifactType::Agent, ARTIFACT_ID)
        .is_none()
    {
        return Ok(());
    }
    let remaining = original
        .snapshot()
        .required_deadline()?
        .saturating_duration_since(std::time::Instant::now());
    registry
        .writer(remaining, original.cancellation())?
        .remove_target(&consumer, key)?;
    Ok(())
}

fn host_effects(
    report: &graphit_hub::agents::apply::Report,
) -> Vec<project_hook_install::HookEffect> {
    let effect = |change: &'static str| {
        move |path: &PathBuf| project_hook_install::HookEffect {
            event: path.display().to_string(),
            change: change.into(),
        }
    };
    report
        .changed
        .iter()
        .map(effect("Applied"))
        .chain(report.conflicts.iter().map(effect("Conflict")))
        .collect()
}

fn denied(error: impl std::error::Error + Send + Sync + 'static) -> io::Error {
    project_hook_install::private_error(
        io::ErrorKind::PermissionDenied,
        "Coordinator authority denied",
        error,
    )
}

fn publication_error(error: Box<graphit_hub::publication::PublicationError>) -> io::Error {
    let kind = match &error.failure {
        PublicationFailure::Local(error) => error.kind(),
        PublicationFailure::Projection(error) => error.kind(),
        PublicationFailure::Physical(error) => error.kind(),
    };
    project_hook_install::private_error(kind, "Coordinator publication failed", error)
}
