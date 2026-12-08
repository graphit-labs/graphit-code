//! Remote FILE installation through the existing authenticated Source request owner.
use super::*;
mod content_selection;
pub(super) mod lifecycle;
mod listing;
mod mcp_server;
pub(super) mod power;
pub(super) mod required;
mod templates;
pub(super) mod update;
use crate::remote_file_install::{
    FileSelection, FileTransport,
    client::{
        InstallArguments, InstalledContentArguments, ListArguments, RemoteArguments,
        RemoteContentArguments, Transport,
    },
};
use graphit_auth::{ExternalEffect, Permission, authorize};
use graphit_core::module_settings::Module;
use graphit_core::{
    artifact_store::{
        ArtifactMode, ArtifactStore, CopyPolicy, PayloadOverlay, PayloadPolicy, PayloadSelection,
        PublicationScope, SourceSnapshot, StoreOwner, ValidatedPayloadPlan,
    },
    native_path::NativePath,
    project_identity::ProjectIdentityStore,
};
use graphit_hub::{
    ArtifactType, InstallationTarget, ProjectionRequest, RemoteFileOrigin, SourceRef,
    materialization::DerivedArtifact,
    native::{
        AgentDescriptor, RenderContext, SkillDescriptor, ToolGrants, render_agent, render_skill,
    },
    publication::{PublicationOutcome, ScopedCoordinator},
    registry::{
        ArtifactDisplayMetadata, HubRegistry, Installation, InstalledArtifact, InstalledBackend,
        InstalledPayload, Owner,
    },
    remote_version::VersionSelector,
};
use std::path::{Path, PathBuf};

pub(super) const TOOL: &str = "graphit_hub_install";
const UPDATE: &str = "graphit_hub_update";
const SYNC: &str = "graphit_hub_sync";
const CONTENT: &str = "graphit_hub_content";
const LIST: &str = "graphit_hub_list";
pub(super) fn handles(name: &str) -> bool {
    matches!(name, TOOL | UPDATE | SYNC | CONTENT | LIST)
        || name == crate::sync_entry::TOOL
        || name == crate::local_file_install::TOOL
        || crate::remote_file_install::lifecycle::Operation::from_tool(name).is_some()
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ContentInput {
    installed: Option<InstalledContentArguments>,
    remote: Option<RemoteContentArguments>,
}
enum Operation {
    Install,
    Update,
    InstalledContent {
        path: String,
        source: Box<SourceRef>,
    },
    RemoteContent(String),
}
impl Operation {
    fn writes(&self) -> bool {
        matches!(self, Self::Install | Self::Update)
    }
}

#[derive(Debug)]
pub(crate) struct FileEffectFailure {
    pub outcome: Value,
    cause: io::Error,
}
impl FileEffectFailure {
    pub(crate) fn observed(outcome: Value, cause: io::Error) -> io::Error {
        io::Error::new(cause.kind(), Self { outcome, cause })
    }
}
impl std::fmt::Display for FileEffectFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Hub FILE operation failed")
    }
}
impl std::error::Error for FileEffectFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.cause)
    }
}

fn denied(error: impl std::error::Error + Send + Sync + 'static) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, error)
}
pub(super) fn version<'a>(
    input: &RemoteArguments,
    literal: &'a ConcreteVersion,
) -> VersionSelector<'a> {
    if !input.exact {
        if input.version == "latest" {
            return VersionSelector::Latest;
        }
        let mut parts = input
            .version
            .strip_prefix('v')
            .unwrap_or(&input.version)
            .split('.');
        if let Some(major) = parts.next().and_then(|part| part.parse::<u64>().ok()) {
            let minor = parts.next();
            if parts.next().is_none() {
                match minor {
                    None => return VersionSelector::ReleasePrefix { major, minor: None },
                    Some(value) => {
                        if let Ok(minor) = value.parse() {
                            return VersionSelector::ReleasePrefix {
                                major,
                                minor: Some(minor),
                            };
                        }
                    }
                }
            }
        }
    }
    VersionSelector::Exact(literal)
}
pub(super) fn remote_origin(input: &RemoteArguments) -> RemoteFileOrigin {
    match input.transport {
        Transport::Broker => RemoteFileOrigin::Broker {
            provider: input.provider.clone(),
        },
        Transport::Standalone => RemoteFileOrigin::Standalone {
            provider: input.provider.clone(),
            profile: input.profile.clone(),
        },
    }
}

async fn execute(
    state: &State,
    name: &str,
    input: Value,
    credential: &str,
    request: &RequestContext<'_>,
) -> io::Result<Value> {
    if name == crate::sync_entry::TOOL {
        return super::sync::execute(state, input, credential, request).await;
    }
    if name == crate::local_file_install::TOOL {
        return super::local_file_install::execute(state, input, credential, request);
    }
    if name == LIST {
        let input = serde_json::from_value(input)
            .map_err(|cause| io::Error::new(io::ErrorKind::InvalidInput, cause))?;
        return listing::execute(state, input, credential, request).await;
    }
    if name == SYNC {
        let input = serde_json::from_value(input)
            .map_err(|cause| io::Error::new(io::ErrorKind::InvalidInput, cause))?;
        return update::sync(state, input, credential, request).await;
    }
    if name == UPDATE && input.get("selection").is_none() {
        let input = serde_json::from_value(input)
            .map_err(|cause| io::Error::new(io::ErrorKind::InvalidInput, cause))?;
        return update::execute(state, input, credential, request).await;
    }
    if let Some(operation) = crate::remote_file_install::lifecycle::Operation::from_tool(name) {
        let input = serde_json::from_value(input)
            .map_err(|cause| io::Error::new(io::ErrorKind::InvalidInput, cause))?;
        return lifecycle::execute(state, operation, input, credential, request).await;
    }
    let (mut input, operation) = if name == CONTENT {
        let input: ContentInput = serde_json::from_value(input)
            .map_err(|cause| io::Error::new(io::ErrorKind::InvalidInput, cause))?;
        match (input.installed, input.remote) {
            (Some(input), None) => {
                let (input, path, source) =
                    content_selection::installed(state, input, credential, request)?;
                (
                    input,
                    Operation::InstalledContent {
                        path,
                        source: Box::new(source),
                    },
                )
            }
            (None, Some(input)) => {
                PayloadSelection::new(PathBuf::from(&input.path), graphit_fs::NodeKind::File)?;
                (
                    InstallArguments {
                        selection: input.selection,
                        global: true,
                        project_dir: None,
                        project_version: None,
                        binding: None,
                        alias: None,
                        entry_name: None,
                        mode: None,
                    },
                    Operation::RemoteContent(input.path),
                )
            }
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        }
    } else {
        let input = serde_json::from_value(input)
            .map_err(|cause| io::Error::new(io::ErrorKind::InvalidInput, cause))?;
        (
            input,
            if name == UPDATE {
                Operation::Update
            } else if name == TOOL {
                Operation::Install
            } else {
                return Err(io::ErrorKind::InvalidInput.into());
            },
        )
    };
    let mut outcome = json!({"status":"error","cache":"not_attempted"});
    // Content reads record nothing; an install or update by the engineer owns the artifact.
    let owner = operation.writes().then_some(Owner::Direct);
    let result = install(
        state,
        &mut input,
        &operation,
        credential,
        request,
        &mut outcome,
        (owner, Members::Resolve),
    )
    .await;
    match result {
        Ok(()) => {
            outcome["status"] = "ok".into();
            Ok(outcome)
        }
        Err(cause) => {
            // A failed final authority/binding check must never deliver read content.
            if let Some(fields) = outcome.as_object_mut() {
                fields.remove("content");
            }
            if outcome["cache"] == "in_progress" {
                outcome["cache"] = "not_confirmed".into();
            }
            Err(io::Error::new(
                cause.kind(),
                FileEffectFailure { outcome, cause },
            ))
        }
    }
}
/// What installing a power does with its members.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Members {
    /// Install or update the members its manifest lists and release the ones it dropped.
    Resolve,
    /// Leave them: `hub sync` restores each recorded member on its own.
    Keep,
}

/// A project installation that was published.
pub(super) struct Installed {
    pub source: SourceRef,
    pub paths: graphit_core::project_paths::ProjectPaths,
    pub project_version: String,
    pub binding: graphit_hub::NativeBinding,
}

/// Install one artifact, recording `owner` among its owners (`None` keeps an installation's
/// owners); a power then installs its members.
async fn install(
    state: &State,
    input: &mut InstallArguments,
    operation: &Operation,
    credential: &str,
    request: &RequestContext<'_>,
    outcome: &mut Value,
    (owner, members): (Option<Owner>, Members),
) -> io::Result<()> {
    let installed =
        install_one(state, input, operation, credential, request, outcome, owner).await?;
    if let Some(installed) = installed
        && installed.source.artifact_type() == ArtifactType::Power
        && members == Members::Resolve
    {
        power::install_members(
            state,
            &input.selection,
            &installed,
            credential,
            request,
            outcome,
        )
        .await?;
    }
    Ok(())
}

async fn install_one(
    state: &State,
    input: &mut InstallArguments,
    operation: &Operation,
    credential: &str,
    request: &RequestContext<'_>,
    outcome: &mut Value,
    owner: Option<Owner>,
) -> io::Result<Option<Installed>> {
    let policy = &state.policy.native_install.hub;
    input.selection.validate(policy)?;
    if input
        .project_dir
        .as_ref()
        .is_some_and(|path| !path.is_absolute())
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    if input.global
        && (input.project_dir.is_some()
            || input.project_version.is_some()
            || input.binding.is_some()
            || input.alias.is_some()
            || input.entry_name.is_some()
            || input.mode.is_some())
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    for value in input
        .alias
        .as_deref()
        .into_iter()
        .chain(input.entry_name.as_deref())
    {
        if value.contains('/') {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        ArtifactId::new(value, policy.projection()).map_err(io::Error::other)?;
    }
    let producer = input.selection.producer.parse().map_err(io::Error::other)?;
    let kind = input.selection.kind.artifact_type();
    let id = ArtifactId::new(&input.selection.id, policy.projection()).map_err(io::Error::other)?;
    let literal = ConcreteVersion::new(&input.selection.version, policy.projection())
        .map_err(io::Error::other)?;
    let caller = state
        .auth
        .issuer()
        .authenticate_runtime(credential)
        .map_err(denied)?;
    let service = crate::remote_file_install::origin_service(
        state.auth.issuer(),
        &caller,
        &remote_origin(&input.selection),
    )?;
    let principal = crate::remote_file_install::identity_principal(
        state.auth.issuer(),
        &caller,
        input.selection.identity_provider.as_deref(),
        state.native_verifiers.as_deref(),
        request,
    )
    .await?;
    let transport = FileTransport::open(
        &service,
        &principal,
        request,
        producer,
        &state.native_http,
        state.native_allow_loopback_http,
    )
    .await?;
    if operation.writes() {
        for permission in [
            Permission::Configure,
            Permission::ManageCache,
            Permission::External(ExternalEffect::PublishedFilesystem),
        ] {
            authorize(&caller, permission).map_err(denied)?;
        }
    } else {
        authorize(&caller, Permission::Read(Module::Hub)).map_err(denied)?;
    }
    let before = || -> io::Result<()> {
        request.check()?;
        transport.check()
    };
    before()?;
    let installation = &state.policy.installation;
    let live = state.auth.installation();
    let StoreOwner::Installation { installation_id } = live.owner() else {
        return Err(io::ErrorKind::PermissionDenied.into());
    };
    if live.owner_root() != installation.root() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let cache_scope = PublicationScope::installation(
        installation,
        installation_id.clone(),
        [installation.root().to_owned()],
    )?;
    let cache = ArtifactStore::new(cache_scope.clone(), policy.artifacts());
    let projects = state.live_projects.snapshot()?;
    let project = if input.global {
        None
    } else {
        let index = match input.project_dir.as_deref() {
            Some(root) => super::select_project(
                &projects.projects,
                &std::fs::canonicalize(root)?,
                input.project_version.as_deref(),
            )
            .map_err(io::Error::other)?,
            None if input.project_version.is_none() => {
                projects.current.ok_or(io::ErrorKind::NotFound)?
            }
            None => return Err(io::ErrorKind::InvalidInput.into()),
        };
        Some(
            projects
                .projects
                .get(index)
                .ok_or(io::ErrorKind::NotFound)?,
        )
    };
    let (scope, registry, root) = if let Some((paths, project_id, version)) = project {
        if version.scope() != paths.root() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let identity = ProjectIdentityStore::at(paths)
            .load()?
            .ok_or(io::ErrorKind::NotFound)?;
        if identity.id() != *project_id {
            return Err(io::ErrorKind::InvalidData.into());
        }
        (
            PublicationScope::project(paths, *project_id)?,
            HubRegistry::project(paths, &identity, policy.hub())?,
            NativePath::new(paths.root().to_owned())?,
        )
    } else {
        (
            cache_scope,
            state.policy.registry.clone(),
            NativePath::new(installation.root().to_owned())?,
        )
    };
    if let (Operation::InstalledContent { .. }, Some((_, _, version))) = (operation, project) {
        super::project_principal(&caller, &scope, version, Permission::Read(Module::Hub))
            .map_err(denied)?;
    }
    let consumer = graphit_hub::registry::consumer_for_artifact(scope.publication_slot(), kind);
    let origin = remote_origin(&input.selection);
    let binding = input.binding.unwrap_or(state.policy.binding);
    let target = if input.global {
        InstallationTarget::GlobalCache
    } else {
        InstallationTarget::for_artifact(binding, kind)
    };
    let (source, resolved) = if let Operation::InstalledContent { source, .. } = operation {
        if source.producer() != producer
            || source.artifact_type() != kind
            || source.id() != &id
            || source.version() != &literal
            || source.remote_file_origin() != Some(&origin)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        transport.authorize(policy).await?;
        (source.as_ref().clone(), None)
    } else {
        let resolved = transport
            .resolve(
                FileSelection {
                    producer,
                    kind,
                    id: &id,
                    version: version(&input.selection, &literal),
                },
                policy,
            )
            .await?;
        let source = SourceRef::hub_cache(
            installation,
            producer,
            kind,
            id,
            None,
            resolved.version.clone(),
            policy.projection(),
        )
        .map_err(io::Error::other)?
        .with_remote_file_origin(origin, resolved.archive_sha256, policy.projection())
        .map_err(io::Error::other)?;
        (source, Some(resolved))
    };
    outcome["producer"] = producer.to_string().into();
    outcome["id"] = input.selection.id.clone().into();
    outcome["version"] = source.version().as_str().into();
    outcome["global"] = input.global.into();
    if let Operation::RemoteContent(path) = operation {
        before()?;
        let stage = transport
            .download(
                resolved.as_ref().ok_or(io::ErrorKind::InvalidData)?,
                installation.root(),
                policy,
            )
            .await?;
        outcome["content"] =
            transport.read_text_file(stage.path(), path, state.policy.content.max_output_bytes)?;
        outcome["cache"] = "ephemeral".into();
        before()?;
        return Ok(None);
    }
    let previous = {
        let document = registry.load()?;
        let existing = if input.global {
            document.get_version_for_consumer(
                &consumer,
                kind,
                source.id().as_str(),
                source.version(),
            )
        } else {
            document.get_for_consumer(&consumer, kind, source.id().as_str())
        };
        let exact = existing.and_then(|artifact| {
            artifact
                .installations
                .iter()
                .find(|entry| entry.target == target)
        });
        let old = if exact.is_none() && input.global && matches!(operation, Operation::Update) {
            document
                .entries()
                .filter(|(entry_kind, entry_id, _)| {
                    *entry_kind == kind && *entry_id == source.id().as_str()
                })
                .flat_map(|(_, _, artifact)| artifact.installations.iter())
                .find(|entry| {
                    entry.target == target
                        && entry.original_source.producer() == producer
                        && entry.original_source.remote_file_origin() == source.remote_file_origin()
                })
        } else {
            exact
        };
        if let Some(old) = old {
            if old.original_source.producer() != producer
                || old.original_source.remote_file_origin() != source.remote_file_origin()
            {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            if matches!(operation, Operation::InstalledContent { .. })
                && old.original_source != source
            {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            if matches!(operation, Operation::Update) {
                if input.alias.is_none() {
                    input.alias = old.alias.clone();
                }
                if input.entry_name.is_none() {
                    input.entry_name = old.entry_name.clone();
                }
            }
        } else if matches!(
            operation,
            Operation::Update | Operation::InstalledContent { .. }
        ) {
            return Err(io::ErrorKind::NotFound.into());
        }
        old.cloned()
    };
    if let Operation::InstalledContent { path, .. } = operation {
        before()?;
        if !transport.verify_cache(&source, &cache, source.directory().as_path())? {
            return Err(io::ErrorKind::NotFound.into());
        }
        let content = transport.read_text_file(
            source.directory().as_path(),
            path,
            state.policy.content.max_output_bytes,
        )?;
        if let Some((paths, id, version)) = project
            && !state.live_projects.is_active(paths, *id, version)?
        {
            return Err(io::ErrorKind::NotFound.into());
        }
        let current = registry.load()?;
        let current = if input.global {
            current.get_version_for_consumer(
                &consumer,
                kind,
                source.id().as_str(),
                source.version(),
            )
        } else {
            current.get_for_consumer(&consumer, kind, source.id().as_str())
        };
        if current.and_then(|entry| {
            entry
                .installations
                .iter()
                .find(|entry| entry.target == target)
        }) != previous.as_ref()
        {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        before()?;
        outcome["content"] = content;
        outcome["cache"] = "Verified".into();
        return Ok(None);
    }
    let resolved = resolved.as_ref().ok_or(io::ErrorKind::InvalidData)?;
    before()?;
    std::fs::create_dir_all(
        source
            .directory()
            .as_path()
            .parent()
            .ok_or(io::ErrorKind::InvalidInput)?,
    )?;
    outcome["cache"] = "in_progress".into();
    let change = transport
        .cache(
            resolved,
            &cache,
            &source,
            source
                .directory()
                .as_path()
                .parent()
                .ok_or(io::ErrorKind::InvalidInput)?,
            policy,
        )
        .await?;
    outcome["cache"] = format!("{change:?}").into();
    before()?;
    if let Some((paths, id, version)) = project
        && !state.live_projects.is_active(paths, *id, version)?
    {
        return Err(io::ErrorKind::NotFound.into());
    }
    if input.global {
        // A server MCP's folder is synced before its record, outside the registry lock; a
        // content read only caches it.
        if !matches!(operation, Operation::RemoteContent(_)) {
            mcp_server::install_global(
                state,
                &source,
                previous
                    .as_ref()
                    .map(|old| old.original_source.directory().as_path()),
                request,
                outcome,
            )?;
        }
        before()?;
        let mut writer = registry.writer(
            request
                .snapshot()
                .required_deadline()?
                .saturating_duration_since(Instant::now()),
            request.cancellation(),
        )?;
        if let Some(old) =
            writer
                .snapshot()
                .get_version(kind, source.id().as_str(), source.version())
            && old.installations.iter().any(|entry| {
                entry.original_source.producer() != producer
                    || entry.original_source.remote_file_origin() != source.remote_file_origin()
            })
        {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        if matches!(operation, Operation::Update)
            && let Some(previous) = &previous
            && writer
                .snapshot()
                .get_version(
                    kind,
                    source.id().as_str(),
                    previous.original_source.version(),
                )
                .and_then(|entry| {
                    entry
                        .installations
                        .iter()
                        .find(|entry| entry.target == target)
                })
                .is_none_or(|current| !current.same_source(previous))
        {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        before()?;
        let changed = writer.put_metadata(InstalledArtifact {
            consumer: graphit_core::artifact_store::PublicationSlot::Scope,
            artifact_type: kind,
            id: source.id().clone(),
            installations: vec![Installation {
                target: InstallationTarget::GlobalCache,
                original_source: source,
                display: Some(ArtifactDisplayMetadata::new(
                    resolved.manifest.name(),
                    resolved.manifest.description(),
                    resolved.manifest.tags(),
                    policy.hub(),
                )?),
                alias: None,
                entry_name: None,
                backend: InstalledBackend::GlobalCache,
                payload: InstalledPayload::Original,
                owners: graphit_hub::registry::Owners::direct(),
            }],
        })?;
        outcome["publication"] =
            json!({"change":if changed {"MetadataOnly"} else {"VerifiedUnchanged"}});
        before()?;
        return Ok(None);
    }

    let core = ArtifactStore::new(scope.clone(), policy.artifacts());
    let coordinator = ScopedCoordinator::new(registry, core, root)?;
    let display = ArtifactDisplayMetadata::new(
        resolved.manifest.name(),
        resolved.manifest.description(),
        resolved.manifest.tags(),
        policy.hub(),
    )?;
    let expected = if matches!(operation, Operation::Update) {
        previous.as_ref()
    } else {
        None
    };
    let result = publish(
        state,
        ProjectionOptions {
            binding: input.binding,
            alias: input.alias.as_deref(),
            entry_name: input.entry_name.as_deref(),
            mode: input.mode,
        },
        &source,
        &coordinator,
        (Some(&display), expected),
        owner,
        request,
        &before,
        outcome,
    );
    match result {
        Ok(publication) => {
            outcome["publication"] = json!({"change": format!("{:?}", publication.change)});
            if publication.change == graphit_hub::publication::PublicationChange::Unsupported {
                return Err(io::ErrorKind::Unsupported.into());
            }
        }
        Err(error) => {
            if let Some(publication) = error.get_ref().and_then(|error| {
                error.downcast_ref::<graphit_hub::publication::PublicationError>()
            }) {
                outcome["publication"] = json!({"effect":format!("{:?}",publication.effect)});
            }
            return Err(error);
        }
    }
    before()?;
    let (paths, _, version) = project.ok_or(io::ErrorKind::InvalidInput)?;
    Ok(Some(Installed {
        source,
        paths: paths.clone(),
        project_version: version.version().to_owned(),
        binding,
    }))
}

/// Projection fields shared by the local and remote source consumers.
pub(super) struct ProjectionOptions<'a> {
    pub binding: Option<graphit_hub::NativeBinding>,
    pub alias: Option<&'a str>,
    pub entry_name: Option<&'a str>,
    pub mode: Option<crate::remote_file_install::client::PhysicalMode>,
}

/// Keeps the failure's kind (an occupied target is a conflict, not an unknown failure) and the
/// publication error itself, whose effect the HTTP outcome reports.
fn publication_failure(error: graphit_hub::publication::PublicationError) -> io::Error {
    use graphit_hub::publication::PublicationFailure;
    let kind = match &error.failure {
        PublicationFailure::Local(cause) => cause.kind(),
        PublicationFailure::Physical(cause) => cause.kind(),
        PublicationFailure::Projection(cause) => cause.kind(),
    };
    io::Error::new(kind, error)
}

pub(super) fn publish(
    state: &State,
    input: ProjectionOptions<'_>,
    source: &SourceRef,
    coordinator: &ScopedCoordinator,
    metadata: (Option<&ArtifactDisplayMetadata>, Option<&Installation>),
    owner: Option<Owner>,
    request: &RequestContext<'_>,
    check: &dyn Fn() -> io::Result<()>,
    effects: &mut Value,
) -> io::Result<PublicationOutcome> {
    let (display, expected) = metadata;
    check()?;
    let policy = &state.policy.native_install.hub;
    let binding = input.binding.unwrap_or(state.policy.binding);
    let projection = || ProjectionRequest {
        binding,
        source,
        alias: input.alias,
        entry_name: input.entry_name,
    };
    let copy = ArtifactMode::Copy(CopyPolicy::FollowLinks);
    let mode = input
        .mode
        .map(|_| copy)
        .or_else(|| {
            expected.and_then(|installation| match &installation.backend {
                InstalledBackend::Physical { mode, .. } => Some(*mode),
                _ => None,
            })
        })
        .unwrap_or(copy);
    if mode == ArtifactMode::Link {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let writer = || -> io::Result<graphit_hub::publication::PublicationWriter> {
        check()?;
        let mut writer = coordinator.writer(request).map_err(io::Error::other)?;
        writer.set_owner(owner.clone());
        check()?;
        let target = InstallationTarget::for_artifact(binding, source.artifact_type());
        if let Some(old) = writer
            .snapshot()
            .get_for_consumer(
                &graphit_hub::registry::consumer_for_artifact(
                    writer.consumer().clone(),
                    source.artifact_type(),
                ),
                source.artifact_type(),
                source.id().as_str(),
            )
            .and_then(|artifact| {
                artifact
                    .installations
                    .iter()
                    .find(|entry| entry.target == target)
            })
            && (old.original_source.producer() != source.producer()
                || old.original_source.remote_file_origin() != source.remote_file_origin()
                || (source.origin() == graphit_hub::SourceOrigin::LocalLink
                    && (old.original_source.origin() != source.origin()
                        || old.original_source.directory() != source.directory())))
        {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        if let Some(expected) = expected
            && writer
                .snapshot()
                .get_for_consumer(
                    &graphit_hub::registry::consumer_for_artifact(
                        writer.consumer().clone(),
                        source.artifact_type(),
                    ),
                    source.artifact_type(),
                    source.id().as_str(),
                )
                .and_then(|artifact| {
                    artifact
                        .installations
                        .iter()
                        .find(|entry| entry.target == target)
                })
                .is_none_or(|current| !current.same_source(expected))
        {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        if input.mode.is_some()
            && !matches!(
                writer
                    .preview(projection(), mode)
                    .map_err(|error| publication_failure(*error))?,
                graphit_hub::Projection::Physical(_)
            )
        {
            return Err(io::ErrorKind::Unsupported.into());
        }
        Ok(writer)
    };

    if source.artifact_type() == ArtifactType::Mcp {
        // The record's conflicts are checked before the folder is touched.
        let previous = {
            let writer = writer()?;
            let target = InstallationTarget::for_artifact(binding, source.artifact_type());
            writer
                .snapshot()
                .get_for_consumer(
                    &graphit_hub::registry::consumer_for_artifact(
                        writer.consumer().clone(),
                        source.artifact_type(),
                    ),
                    source.artifact_type(),
                    source.id().as_str(),
                )
                .and_then(|artifact| {
                    artifact
                        .installations
                        .iter()
                        .find(|entry| entry.target == target)
                })
                .map(|old| old.original_source.directory().as_path().to_owned())
        };
        let record = || -> io::Result<PublicationOutcome> {
            let mut writer = writer()?;
            check()?;
            writer
                .publish_mcp_server(projection(), display)
                .map_err(|error| publication_failure(*error))
        };
        return mcp_server::install(
            state,
            &input,
            source,
            coordinator,
            previous.as_deref(),
            (request, check),
            &record,
            effects,
        );
    }
    if matches!(
        source.artifact_type(),
        ArtifactType::Command | ArtifactType::Workflow
    ) {
        let mut writer = writer()?;
        let preview = writer
            .preview(projection(), mode)
            .map_err(|error| publication_failure(*error))?;
        let graphit_hub::Projection::Physical(selected) = preview else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let entry = selected
            .selected()
            .strip_prefix(source.directory().as_path())
            .map_err(io::Error::other)?;
        let snapshot = SourceSnapshot::capture(
            source.directory().as_path(),
            graphit_fs::NodeKind::Directory,
            &policy.snapshot_policy(CopyPolicy::FollowLinks, [entry.to_owned()])?,
            request.snapshot(),
        )?;
        let bytes = snapshot.retained(entry).ok_or(io::ErrorKind::NotFound)?;
        let rendered = templates::render(
            state,
            source,
            binding,
            entry.to_str().ok_or(io::ErrorKind::InvalidData)?,
            bytes,
            request,
        )?;
        let file_mode = snapshot
            .nodes()
            .find(|node| node.relative() == entry)
            .ok_or(io::ErrorKind::NotFound)?
            .mode();
        let root_mode = snapshot
            .nodes()
            .next()
            .ok_or(io::ErrorKind::InvalidData)?
            .mode();
        let selection = PayloadSelection::new(entry.to_owned(), graphit_fs::NodeKind::File)?;
        let plan = ValidatedPayloadPlan::new(
            snapshot,
            [PayloadOverlay::new(
                entry.to_owned(),
                entry.to_owned(),
                rendered.into_bytes(),
                file_mode,
            )?],
            &PayloadPolicy::new(
                graphit_fs::NodeKind::Directory,
                root_mode,
                policy.materialization().snapshots,
            ),
            request.snapshot(),
        )?;
        let derived = DerivedArtifact::new(
            source.clone(),
            plan,
            binding.schema(),
            selected.name(),
            (selection.clone(), selection),
            policy.materialization().lineage,
        )?;
        check()?;
        return writer
            .publish_derived(projection(), mode, derived, display)
            .map_err(|error| publication_failure(*error));
    }
    if source.artifact_type() == ArtifactType::Hook {
        let project = coordinator
            .project_paths()
            .ok_or(io::ErrorKind::Unsupported)?;
        let mut writer = writer()?;
        let graphit_hub::Projection::Physical(plan) = writer
            .preview(projection(), mode)
            .map_err(|error| publication_failure(*error))?
        else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        check()?;
        let outcome = writer
            .publish(projection(), mode, display)
            .map_err(|error| publication_failure(*error))?;
        drop(writer);
        #[cfg(unix)]
        if graphit_hub::hook::parse(plan.name())
            .is_ok_and(|hook| hook.runner == graphit_hub::hook::Runner::Shell)
        {
            // Shell hooks are executables; whoever may read the file may run it.
            use std::os::unix::fs::PermissionsExt;
            let path = plan.destination().as_path();
            let mut permissions = std::fs::metadata(path)?.permissions();
            let mode = permissions.mode();
            let executable = mode | ((mode & 0o444) >> 2);
            if executable != mode {
                permissions.set_mode(executable);
                std::fs::set_permissions(path, permissions)?;
            }
        }
        // A failure here leaves the file installed; the next sync registers it again.
        register_hook(state, project, plan.name(), request)?;
        return Ok(outcome);
    }
    if !matches!(
        source.artifact_type(),
        ArtifactType::Agent | ArtifactType::Skill
    ) {
        let mut writer = writer()?;
        check()?;
        return writer
            .publish(projection(), mode, display)
            .map_err(|error| publication_failure(*error));
    }
    let mut writer = writer()?;
    let preview = writer
        .preview(projection(), mode)
        .map_err(|error| publication_failure(*error))?;
    let graphit_hub::Projection::Physical(selected) = preview else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let entry_path = if source.artifact_type() == ArtifactType::Agent {
        selected
            .selected()
            .strip_prefix(source.directory().as_path())
            .map_err(io::Error::other)?
            .to_owned()
    } else {
        PathBuf::from("SKILL.md")
    };
    let entry = entry_path.to_str().ok_or(io::ErrorKind::InvalidData)?;
    let snapshot = SourceSnapshot::capture(
        source.directory().as_path(),
        graphit_fs::NodeKind::Directory,
        &policy.snapshot_policy(CopyPolicy::FollowLinks, [PathBuf::from(entry)])?,
        request.snapshot(),
    )?;
    let mut renderer = RenderContext::new(
        policy.content(),
        request.cancellation(),
        request.snapshot().required_deadline()?,
    )
    .map_err(io::Error::other)?;
    let bytes = snapshot
        .retained(Path::new(entry))
        .ok_or(io::ErrorKind::NotFound)?;
    let instruction = templates::render(state, source, binding, entry, bytes, request)?;
    let bytes = instruction.as_bytes();
    let rendered = if source.artifact_type() == ArtifactType::Agent {
        let descriptor = AgentDescriptor::parse(bytes, &mut renderer).map_err(io::Error::other)?;
        let grants = ToolGrants::native(binding, descriptor.read_only(), descriptor.allows_shell());
        render_agent(
            binding,
            &descriptor,
            Some(selected.name()),
            &grants,
            &mut renderer,
        )
        .map_err(io::Error::other)?
    } else {
        let descriptor = SkillDescriptor::parse(bytes, &mut renderer).map_err(io::Error::other)?;
        render_skill(binding, &descriptor, Some(selected.name()), &mut renderer)
            .map_err(io::Error::other)?
    };
    let root_mode = snapshot
        .nodes()
        .next()
        .ok_or(io::ErrorKind::InvalidData)?
        .mode();
    let file_mode = snapshot
        .nodes()
        .find(|node| node.relative() == Path::new(entry))
        .ok_or(io::ErrorKind::NotFound)?
        .mode();
    let output = if source.artifact_type() == ArtifactType::Agent {
        "rendered-agent"
    } else {
        "SKILL.md"
    };
    let selection = if source.artifact_type() == ArtifactType::Agent {
        (
            PayloadSelection::new(entry.into(), graphit_fs::NodeKind::File)?,
            PayloadSelection::new(output.into(), graphit_fs::NodeKind::File)?,
        )
    } else {
        (
            PayloadSelection::new(PathBuf::new(), graphit_fs::NodeKind::Directory)?,
            PayloadSelection::new(PathBuf::new(), graphit_fs::NodeKind::Directory)?,
        )
    };
    let plan = ValidatedPayloadPlan::new(
        snapshot,
        [PayloadOverlay::new(
            entry.into(),
            output.into(),
            rendered.bytes,
            file_mode,
        )?],
        &PayloadPolicy::new(
            graphit_fs::NodeKind::Directory,
            root_mode,
            policy.materialization().snapshots,
        ),
        request.snapshot(),
    )?;
    let derived = DerivedArtifact::new(
        source.clone(),
        plan,
        binding.schema(),
        &rendered.provenance.effective_name,
        selection,
        policy.materialization().lineage,
    )?;
    check()?;
    writer
        .publish_derived(projection(), mode, derived, display)
        .map_err(|error| publication_failure(*error))
}

/// Run an installed hook file from the project's `githooks` and register its Git event.
fn register_hook(
    state: &State,
    project: &graphit_core::project_paths::ProjectPaths,
    file: &str,
    request: &RequestContext<'_>,
) -> io::Result<()> {
    let timeout = request
        .snapshot()
        .required_deadline()?
        .saturating_duration_since(Instant::now());
    graphit_hub::hook::register(project, file, timeout, request.cancellation())?;
    state.roles.reconcile_git_hooks(project.root(), request)?;
    Ok(())
}
/// Drop a removed hook file's `githooks` entry and its Git event when nothing else uses it.
pub(super) fn unregister_hook(
    state: &State,
    project: &graphit_core::project_paths::ProjectPaths,
    file: &str,
    request: &RequestContext<'_>,
) -> io::Result<()> {
    let timeout = request
        .snapshot()
        .required_deadline()?
        .saturating_duration_since(Instant::now());
    graphit_hub::hook::unregister(project, file, timeout, request.cancellation())?;
    state.roles.reconcile_git_hooks(project.root(), request)?;
    Ok(())
}

/// `required_by_broker` or `required_by_power` when an owner refused a removal.
pub(crate) fn refusal_code(error: &io::Error) -> Option<&'static str> {
    let cause = error
        .get_ref()
        .and_then(|cause| cause.downcast_ref::<FileEffectFailure>())
        .and_then(|effect| effect.cause.get_ref())?;
    if cause.is::<crate::required_artifacts::RequiredByBroker>() {
        Some("required_by_broker")
    } else if cause.is::<power::RequiredByPower>() {
        Some("required_by_power")
    } else {
        None
    }
}
fn failure(code: &str) -> CallToolResult {
    crate::mcp_output::typed_error(json!({"status":"error","code":code}))
}
fn operation_failure(error: io::Error) -> CallToolResult {
    let mut result = coded_failure(&error);
    crate::mcp_server::annotate(&mut result, &error);
    result
}
fn coded_failure(error: &io::Error) -> CallToolResult {
    let local = error
        .get_ref()
        .and_then(|cause| cause.downcast_ref::<FileEffectFailure>())
        .is_some_and(|effect| effect.outcome["source"] == "local");
    let refusal = refusal_code(error);
    let unknown = crate::remote_file_install::find_unknown_provider(error);
    let code = match error.kind() {
        _ if unknown.is_some() => "unknown_provider",
        io::ErrorKind::PermissionDenied if refusal.is_some() => refusal.unwrap_or_default(),
        io::ErrorKind::PermissionDenied => "authentication_or_permission_denied",
        io::ErrorKind::Interrupted | io::ErrorKind::TimedOut => "request_cancelled_or_expired",
        io::ErrorKind::InvalidInput => "invalid_arguments",
        io::ErrorKind::AlreadyExists => "installation_conflict",
        io::ErrorKind::InvalidData if local => "invalid_local_artifact",
        io::ErrorKind::InvalidData => "invalid_remote_file",
        io::ErrorKind::FileTooLarge if local => "local_artifact_too_large",
        io::ErrorKind::FileTooLarge => "remote_file_too_large",
        io::ErrorKind::NotFound => "artifact_not_found",
        _ => "file_installation_failed",
    };
    if let Some(effect) = error
        .get_ref()
        .and_then(|cause| cause.downcast_ref::<FileEffectFailure>())
    {
        let mut body = json!({"status":"error","code":code,"outcome":effect.outcome});
        if let Some(unknown) = unknown {
            body["provider"] = unknown.provider.clone().into();
            body["configured_providers"] = json!(unknown.configured);
            body["message"] = unknown.to_string().into();
        }
        return crate::mcp_output::typed_error(body);
    }
    if let Some(unknown) = unknown {
        return crate::mcp_output::typed_error(json!({"status":"error","code":code,
            "provider":unknown.provider,"configured_providers":unknown.configured,
            "message":unknown.to_string()}));
    }
    failure(code)
}
pub(super) async fn call(
    server: &SourceServer,
    call: CallToolRequestParams,
    context: McpRequestContext<RoleServer>,
) -> CallToolResult {
    let name = call.name;
    let input = Value::Object(call.arguments.unwrap_or_default());
    if serde_json::to_vec(&input).map_or(true, |bytes| {
        bytes.len() > server.0.policy.content.max_input_bytes
    }) {
        return failure("invalid_arguments");
    }
    let Some(parts) = context.extensions.get::<Parts>() else {
        return failure("incoming_credentials_required");
    };
    if parts.headers.contains_key(axum::http::header::ORIGIN) {
        return failure("browser_origin_not_allowed");
    }
    if parts
        .headers
        .get_all(axum::http::header::AUTHORIZATION)
        .iter()
        .count()
        != 1
        || parts
            .headers
            .get_all("x-graphit-auth-origin")
            .iter()
            .count()
            != 1
    {
        return failure("ambiguous_or_missing_credentials");
    }
    if parts
        .headers
        .get("x-graphit-auth-origin")
        .and_then(|value| value.to_str().ok())
        != Some("runtime")
    {
        return failure("runtime_management_required");
    }
    let Some(raw) = parts
        .headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|value| !value.is_empty())
    else {
        return failure("credential_required");
    };
    let credential = Zeroizing::new(raw.to_owned());
    let cancel = Cancellation::default();
    let _guard = CancelOnDrop(cancel.clone());
    let original_cancel = cancel.clone();
    let state = Arc::clone(&server.0);
    let deadline = Instant::now() + state.policy.timeout;
    let handle = Handle::current();
    let (send, receive) = oneshot::channel();
    {
        let mut jobs = tokio::select! { jobs=state.jobs.lock()=>jobs, ()=context.ct.cancelled()=>return failure("request_cancelled_or_expired"), ()=state.stop.cancelled()=>return failure("stopped"), ()=tokio::time::sleep_until(deadline.into())=>return failure("request_cancelled_or_expired") };
        jobs.reap();
        if state.stop.is_cancelled() {
            return failure("stopped");
        }
        let owner = Arc::clone(&state);
        jobs.tasks.spawn_blocking(move || {
            let result = handle.block_on(async {
                let request = RequestContext::new(owner.policy.content, &original_cancel, deadline)
                    .map_err(io::Error::other)?;
                execute(&owner, &name, input, &credential, &request).await
            });
            let _ = send.send(result);
        });
    }
    tokio::select! { result=receive=>match result {Ok(Ok(payload))=>crate::mcp_output::typed(payload),Ok(Err(error))=>operation_failure(error),Err(_)=>failure("file_job_failed")}, ()=context.ct.cancelled()=>failure("request_cancelled_or_expired"), ()=state.stop.cancelled()=>failure("stopped"), ()=tokio::time::sleep_until(deadline.into())=>failure("request_cancelled_or_expired") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use graphit_core::artifact_store::ArtifactEffect;
    use graphit_hub::publication::{PublicationError, PublicationFailure};

    #[test]
    fn publication_failure_keeps_the_conflict_kind_and_the_publication_error() {
        let error = publication_failure(PublicationError {
            failure: PublicationFailure::Local(io::ErrorKind::AlreadyExists.into()),
            effect: ArtifactEffect::NotApplied,
        });
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        let publication = error
            .get_ref()
            .and_then(|cause| cause.downcast_ref::<PublicationError>())
            .expect("the HTTP outcome reads the publication effect");
        assert!(matches!(publication.effect, ArtifactEffect::NotApplied));
    }
}
