//! Published AST and Knowledge releases read straight from their provider for one request.
//!
//! Nothing is registered: the release is resolved from the provider's catalog with the caller's
//! own HubRead service, and the readers keep their usual root and manifest digest checks.
use super::*;
use graphit_core::{native_path::NativePath, project_identity::ProjectId};
use graphit_hub::{
    SourceRecord, SourceRef, remote_metadata::RemoteArtifactManifest, remote_storage::registry_key,
};
use serde::{Deserialize, Serialize};

/// Where a release is published: the Broker provider and the producing project.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Published {
    pub(crate) provider: String,
    pub(crate) producer: ProjectId,
}
impl Published {
    /// A provider name as configured: non-empty, trimmed, printable and bounded.
    pub(crate) fn is_valid(&self, max_bytes: usize) -> bool {
        !self.provider.is_empty()
            && self.provider.trim() == self.provider
            && !self.provider.chars().any(char::is_control)
            && self.provider.len() <= max_bytes
    }
}

impl Published {
    /// A Live selection of a published release: `instance_id` names the provider and
    /// `project_id` the producing project.
    pub(crate) fn from_selection(
        selection: &crate::knowledge_live::ArtifactSelection,
    ) -> Option<Self> {
        if selection.source != "published" || selection.project_kind.is_some() {
            return None;
        }
        let published = Self {
            provider: selection.instance_id.clone()?,
            producer: selection.project_id.as_deref()?.parse().ok()?,
        };
        published.is_valid(512).then_some(published)
    }
}

impl<'a> Selection<'a> {
    /// A request-scoped selection of a release that is not installed. `installed` describes it
    /// in memory only; rechecks never consult the registry for it.
    pub(crate) fn published(
        principal: &'a Principal,
        request: &'a RequestContext<'a>,
        registry: &'a HubRegistry,
        installed: Installation,
    ) -> Result<Self, ErrorKind> {
        let module = match installed.original_source.artifact_type() {
            ArtifactType::Ast => graphit_core::module_settings::Module::Ast,
            ArtifactType::Knowledge => graphit_core::module_settings::Module::Knowledge,
            _ => return Err(ErrorKind::InvalidInstallation),
        };
        principal
            .authorize_imported(module)
            .map_err(ErrorKind::Auth)?;
        request.snapshot().check()?;
        let installation = principal.installation();
        validate_registry(installation, registry)?;
        if installed.target != InstallationTarget::GlobalNative
            || !matches!(installed.backend, InstalledBackend::RemoteNative(_))
            || installed.original_source.origin() != SourceOrigin::HubCache
        {
            return Err(ErrorKind::InvalidInstallation);
        }
        Ok(Self {
            installation,
            request,
            registry,
            installed,
            published: true,
        })
    }

    /// The installed remote context, or with `published` the release resolved from its
    /// provider with the caller's own HubRead. A published selection never falls back.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn select(
        principal: &'a Principal,
        kind: ArtifactType,
        request: &'a RequestContext<'a>,
        registry: &'a HubRegistry,
        id: &ArtifactId,
        version: &ConcreteVersion,
        published: Option<&Published>,
        issuer: &graphit_auth::RoleIssuer,
        client: &reqwest::Client,
        allow_loopback_http: bool,
        limits: MetadataLimits,
    ) -> Result<Option<Self>, ErrorKind> {
        let Some(published) = published else {
            return Self::capture(principal, kind, request, registry, id, version);
        };
        let service = issuer
            .provider_service(principal, ServicePurpose::HubRead, &published.provider)
            .map_err(ErrorKind::Service)?;
        Self::resolve_published(
            principal,
            kind,
            request,
            registry,
            published,
            id,
            version,
            &service,
            client,
            allow_loopback_http,
            limits,
        )
        .await
        .map(Some)
    }

    /// Resolve `id@version` from the provider's catalog with the caller's HubRead `service`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn resolve_published(
        principal: &'a Principal,
        kind: ArtifactType,
        request: &'a RequestContext<'a>,
        registry: &'a HubRegistry,
        published: &Published,
        id: &ArtifactId,
        version: &ConcreteVersion,
        service: &Service,
        client: &reqwest::Client,
        allow_loopback_http: bool,
        limits: MetadataLimits,
    ) -> Result<Self, ErrorKind> {
        if !matches!(kind, ArtifactType::Ast | ArtifactType::Knowledge) {
            return Err(ErrorKind::InvalidInstallation);
        }
        service.check()?;
        match service.binding() {
            ServiceBinding::Broker {
                provider,
                purpose: ServicePurpose::HubRead,
                ..
            } if provider == &published.provider => {}
            _ => return Err(ErrorKind::InvalidBinding),
        }
        let storage = crate::native_storage_credentials::broker_credentials(
            service,
            request,
            published.producer,
            client,
            allow_loopback_http,
        )
        .await
        .map_err(ErrorKind::Credentials)?;
        let key = |relative: &str| {
            Path::parse(if storage.prefix.is_empty() {
                relative.to_owned()
            } else {
                format!("{}/{relative}", storage.prefix)
            })
            .map_err(|_| ErrorKind::InvalidBinding)
        };
        let store: Arc<dyn ObjectStore> = storage.store.clone();
        let catalog = key(&registry_key(published.producer, kind, id)?)?;
        let bytes = read_small(&store, &catalog, limits.bytes, request.snapshot()).await?;
        let manifest =
            RemoteArtifactManifest::decode(&bytes, limits, request).map_err(ErrorKind::Metadata)?;
        if manifest.producer() != published.producer
            || manifest.artifact_type() != kind
            || manifest.id() != id
        {
            return Err(ErrorKind::InvalidInstallation);
        }
        let release = manifest
            .versions()
            .iter()
            .find(|entry| entry.version() == version)
            .ok_or_else(|| ErrorKind::Operation(io::ErrorKind::NotFound.into()))?;
        let projection = registry.limits().projection();
        let record = RemoteNativeRecord::new(
            &published.provider,
            &storage.bucket,
            &storage.region,
            storage.endpoint.as_deref(),
            &storage.prefix,
            *release.hash(),
            projection,
        )?;
        let source = published_source(registry, published.producer, kind, id, version)?;
        Self::published(
            principal,
            request,
            registry,
            Installation {
                target: InstallationTarget::GlobalNative,
                original_source: source,
                display: None,
                alias: None,
                entry_name: None,
                backend: InstalledBackend::RemoteNative(record),
                payload: InstalledPayload::Original,
                owners: graphit_hub::registry::Owners::direct(),
            },
        )
    }
}

/// The logical Hub source of a published release, rooted where installed ones are.
pub(crate) fn published_source(
    registry: &HubRegistry,
    producer: ProjectId,
    kind: ArtifactType,
    id: &ArtifactId,
    version: &ConcreteVersion,
) -> Result<SourceRef, ErrorKind> {
    let root = registry
        .path()
        .parent()
        .map(std::path::Path::to_owned)
        .ok_or(ErrorKind::InvalidInstallation)?;
    SourceRef::restore(
        SourceRecord {
            origin: SourceOrigin::HubCache,
            producer,
            artifact_type: kind,
            id: id.as_str().to_owned(),
            physical_id: None,
            version: version.as_str().to_owned(),
            root: NativePath::new(root)?,
            remote_file_origin: None,
            archive_sha256: None,
        },
        registry.limits().projection(),
    )
    .map_err(|_| ErrorKind::InvalidInstallation)
}

#[cfg(test)]
mod catalogue_tests;
