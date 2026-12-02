//! Pinned model provisioning with content integrity and original context.
use graphit_ai::{
    model_bindings::bind_captured_model,
    model_manifest::{ManifestLimits, ModelBindingError, ModelSelection, ModelTask},
};
use graphit_core::{
    artifact_store::{
        ArtifactError, ArtifactKey, ArtifactLimits, ArtifactMode, ArtifactStore,
        CapturedSourceReader, CopyLimits, CopyPolicy, PublicationScope, RetainedBytesLimits,
        RetainedFileSet, SnapshotContext, SnapshotPolicy, SourceReadLimits,
    },
    config::ConfigStore,
    installation_identity::InstallationIdentityStore,
    project_paths::InstallationPaths,
};
use graphit_http::client::{
    BoundedClient, ClientPolicy, Limits, NetworkRequest, NetworkRequestContext,
    NetworkResponseSink, NetworkStreamError,
};
use reqwest::{
    Method, StatusCode, Url,
    header::{HeaderMap, LOCATION},
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fmt,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

pub const MODEL_ID: &str = "embeddinggemma2";
pub const MODEL_REVISION: &str = "bfcd298762cc34d0357ece5ebdd31791a3a374d8";
pub const MODEL_FILE: &str = "embeddinggemma-2-BF16.gguf";
pub const MODEL_BYTES: u64 = 557950176;
pub const MODEL_SHA256: [u8; 32] = [
    104, 186, 226, 157, 98, 251, 140, 125, 35, 233, 141, 33, 253, 70, 98, 117, 61, 221, 99, 110,
    107, 98, 184, 167, 13, 254, 5, 154, 152, 68, 242, 22,
];
pub const MODEL_URL: &str = "https://huggingface.co/ggml-org/embeddinggemma-2-GGUF/resolve/bfcd298762cc34d0357ece5ebdd31791a3a374d8/embeddinggemma-2-BF16.gguf";

/// Official upstream weights in the pinned F16 GGUF. The revision names the
/// upstream BAAI weights the runtime recipe was validated against; the GGUF
/// distribution revision is the one in [`RERANK_MODEL_URL`].
pub const RERANK_MODEL_ID: &str = "bge-reranker-v2-m3";
pub const RERANK_MODEL_REVISION: &str =
    graphit_ai::model_manifest::BgeRerankRecipe::UPSTREAM_REVISION;
pub const RERANK_MODEL_FILE: &str = "bge-reranker-v2-m3-F16.gguf";
pub const RERANK_MODEL_BYTES: u64 = 1_159_774_912;
pub const RERANK_MODEL_SHA256: [u8; 32] = [
    60, 45, 228, 8, 210, 192, 168, 90, 148, 114, 220, 9, 249, 213, 162, 44, 155, 115, 116, 60, 99,
    67, 149, 44, 21, 5, 50, 153, 199, 119, 194, 152,
];

pub const RERANK_MODEL_URL: &str = "https://huggingface.co/sinjab/bge-reranker-v2-m3-F16-GGUF/resolve/1458e3304258a8a11773000c7d0c192abfe78291/bge-reranker-v2-m3-F16.gguf";

/// The two product models share installation, integrity and publication logic.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PinnedModel {
    EmbeddingGemma2,
    BgeRerankerV2M3,
}
impl PinnedModel {
    pub fn id(self) -> &'static str {
        match self {
            Self::EmbeddingGemma2 => MODEL_ID,
            Self::BgeRerankerV2M3 => RERANK_MODEL_ID,
        }
    }
    pub fn revision(self) -> &'static str {
        match self {
            Self::EmbeddingGemma2 => MODEL_REVISION,
            Self::BgeRerankerV2M3 => RERANK_MODEL_REVISION,
        }
    }
    pub fn file(self) -> &'static str {
        match self {
            Self::EmbeddingGemma2 => MODEL_FILE,
            Self::BgeRerankerV2M3 => RERANK_MODEL_FILE,
        }
    }
    pub fn url(self) -> &'static str {
        match self {
            Self::EmbeddingGemma2 => MODEL_URL,
            Self::BgeRerankerV2M3 => RERANK_MODEL_URL,
        }
    }
    pub fn bytes(self) -> u64 {
        match self {
            Self::EmbeddingGemma2 => MODEL_BYTES,
            Self::BgeRerankerV2M3 => RERANK_MODEL_BYTES,
        }
    }
    pub fn digest(self) -> [u8; 32] {
        match self {
            Self::EmbeddingGemma2 => MODEL_SHA256,
            Self::BgeRerankerV2M3 => RERANK_MODEL_SHA256,
        }
    }
    pub fn task(self) -> ModelTask {
        match self {
            Self::EmbeddingGemma2 => ModelTask::Embedding,
            Self::BgeRerankerV2M3 => ModelTask::Rerank,
        }
    }
    /// The model's download task in configuration and status.
    pub fn task_name(self) -> &'static str {
        match self {
            Self::EmbeddingGemma2 => "embedding",
            Self::BgeRerankerV2M3 => "rerank",
        }
    }
    /// The official pinned source.
    fn pin(self) -> Pin {
        Pin {
            url: self.url().to_owned(),
            bytes: self.bytes(),
            digest: self.digest(),
            loopback: false,
        }
    }
}

/// Where a model's bytes come from and what they must be: the official URL, length and
/// SHA-256 of [`PinnedModel`]. Tests replace it with a loopback fake (`test_source`).
#[derive(Clone)]
struct Pin {
    url: String,
    bytes: u64,
    digest: [u8; 32],
    loopback: bool,
}
impl Pin {
    fn manifests(&self, model: PinnedModel) -> io::Result<Vec<(String, Vec<u8>)>> {
        match model {
            PinnedModel::EmbeddingGemma2 => [128, 256, 512, 768]
                .into_iter()
                .map(|dimensions| {
                    Ok((
                        manifest_name(dimensions),
                        crate::models::embedding_manifest(dimensions, self.digest, self.bytes)?,
                    ))
                })
                .collect(),
            PinnedModel::BgeRerankerV2M3 => Ok(vec![(
                "model.json".into(),
                crate::models::rerank_manifest(self.digest, self.bytes)?,
            )]),
        }
    }
}

/// A fake model origin for one installation, so tests exercise the real download, checksum,
/// publication and selection without the upstream models.
#[cfg(test)]
pub(crate) mod test_source {
    use super::{Pin, PinnedModel};
    use std::{
        collections::BTreeMap,
        path::{Path, PathBuf},
        sync::Mutex,
    };
    static SOURCES: Mutex<BTreeMap<(PathBuf, &'static str), Pin>> = Mutex::new(BTreeMap::new());
    /// Serve `model` for the installation whose models directory is `models` from a loopback
    /// `url`, with the given length and SHA-256.
    #[cfg(target_os = "linux")]
    pub(crate) fn register(
        models: &Path,
        model: PinnedModel,
        url: String,
        bytes: u64,
        digest: [u8; 32],
    ) {
        SOURCES.lock().unwrap().insert(
            (models.to_owned(), model.id()),
            Pin {
                url,
                bytes,
                digest,
                loopback: true,
            },
        );
    }
    pub(super) fn lookup(models: &Path, model: PinnedModel) -> Option<Pin> {
        SOURCES
            .lock()
            .unwrap()
            .get(&(models.to_owned(), model.id()))
            .cloned()
    }
}

pub enum ProvisionError<E> {
    Io {
        kind: io::ErrorKind,
        native: Option<i32>,
    },
    Artifact(ArtifactError),
    Binding(ModelBindingError),
    Model(graphit_daemon::model_service::ModelServiceError),
    Admission(E),
    Network(NetworkStreamError<E, StageError>),
    Configuration,
    Integrity,
    Conflict,
    Redirect,
}
impl<E> fmt::Display for ProvisionError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { kind, native } => write!(f, "model IO {kind:?} native={native:?}"),
            Self::Artifact(e) => write!(f, "model artifact {e}"),
            Self::Binding(e) => write!(f, "model {e}"),
            Self::Model(e) => write!(f, "model {e}"),
            Self::Admission(_) => f.write_str("model admission rejected"),
            Self::Network(e) => write!(f, "model {e}"),
            Self::Configuration => f.write_str("model configuration invalid"),
            Self::Integrity => f.write_str("pinned model integrity mismatch"),
            Self::Conflict => f.write_str("model bundle content conflict"),
            Self::Redirect => f.write_str("model redirect rejected"),
        }
    }
}
impl<E> fmt::Debug for ProvisionError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}
impl<E: std::error::Error + 'static> std::error::Error for ProvisionError<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Artifact(e) => Some(e),
            Self::Binding(e) => Some(e),
            Self::Model(e) => Some(e),
            Self::Admission(e) => Some(e),
            Self::Network(e) => Some(e),
            _ => None,
        }
    }
}
impl<E> From<io::Error> for ProvisionError<E> {
    fn from(e: io::Error) -> Self {
        Self::Io {
            kind: e.kind(),
            native: e.raw_os_error(),
        }
    }
}
impl<E> From<ArtifactError> for ProvisionError<E> {
    fn from(e: ArtifactError) -> Self {
        Self::Artifact(e)
    }
}
impl<E> From<ModelBindingError> for ProvisionError<E> {
    fn from(e: ModelBindingError) -> Self {
        Self::Binding(e)
    }
}

#[derive(Clone, Copy, Debug)]
pub enum StageError {
    Io {
        kind: io::ErrorKind,
        native: Option<i32>,
    },
    Status(u16),
    Integrity,
    Redirect,
    RedirectDenied,
}
impl From<io::Error> for StageError {
    fn from(e: io::Error) -> Self {
        Self::Io {
            kind: e.kind(),
            native: e.raw_os_error(),
        }
    }
}
impl fmt::Display for StageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "model stage {self:?}")
    }
}
impl std::error::Error for StageError {}

/// Logical product ceilings, not RSS or preemption guarantees.
pub struct ProvisionLimits {
    pub artifact: ArtifactLimits,
    pub snapshot: SnapshotPolicy,
    pub read: SourceReadLimits,
    pub manifest: ManifestLimits,
    pub http: Limits,
}
impl ProvisionLimits {
    pub fn product() -> io::Result<Self> {
        let copy = CopyLimits::new(4 * 1024 * 1024 * 1024, 256)?;
        let retained = RetainedBytesLimits::new(64 * 1024, 16)?;
        Ok(Self {
            artifact: ArtifactLimits::new(1024 * 1024, 1024, copy)?,
            snapshot: SnapshotPolicy::new(
                CopyPolicy::FollowLinks,
                copy,
                RetainedFileSet::new([], retained)?,
                retained,
            )?,
            read: SourceReadLimits::new(64 * 1024, 64 * 1024, copy.total_file_bytes_limit())?,
            manifest: ManifestLimits {
                max_manifest_bytes: 32 * 1024,
                max_artifacts: 64,
                max_role_bytes: 128,
                max_relative_path_bytes: 16 * 1024,
                max_id_bytes: 128,
                max_revision_bytes: 128,
                max_dimension: 65536,
                max_tokens: 65536,
            },
            http: Limits {
                request_body_bytes: 1024,
                response_body_bytes: usize::try_from(MODEL_BYTES.max(RERANK_MODEL_BYTES))
                    .map_err(|_| io::ErrorKind::InvalidInput)?,
                url_bytes: 16 * 1024,
                header_bytes: 64 * 1024,
                header_count: 128,
                max_in_flight: 1,
                max_idle_per_host: 1,
                idle_timeout: Duration::from_secs(30),
                max_certificates: 8,
                max_certificate_bytes: 64 * 1024,
            },
        })
    }
}

/// Model paths and content publication policy; admission stays with the caller.
pub struct ModelProvisioner {
    paths: InstallationPaths,
    original: Arc<SnapshotContext>,
    limits: ProvisionLimits,
    artifacts: ArtifactStore,
    config: ConfigStore,
}
pub struct InstalledModel {
    pub bundle: PathBuf,
    pub manifest_relative: PathBuf,
    pub selected: bool,
}
pub enum InstallSource<'a> {
    Remote,
    Captured {
        reader: &'a CapturedSourceReader,
        relative: &'a Path,
    },
}

impl ModelProvisioner {
    pub fn capture(
        paths: &InstallationPaths,
        original: Arc<SnapshotContext>,
        limits: ProvisionLimits,
    ) -> Result<Self, ProvisionError<io::Error>> {
        original.required_deadline()?;
        if let Some(parent) = paths.root().parent() {
            fs::create_dir_all(parent)?;
        }
        original.check()?;
        match graphit_fs::create_private_directory(paths.root()) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        original.check()?;
        let identity = InstallationIdentityStore::new(paths)?
            .ensure(remaining(&original)?, original.cancellation())?;
        let models = paths.models_directory();
        fs::create_dir_all(&models)?;
        original.check()?;
        let scope =
            PublicationScope::installation_models(paths, identity.unit_id().clone(), [models])?;
        let artifacts = ArtifactStore::new(scope, limits.artifact);
        let config = ConfigStore::global(paths)?;
        original.check()?;
        Ok(Self {
            paths: paths.clone(),
            original,
            limits,
            artifacts,
            config,
        })
    }
    pub fn original(&self) -> &Arc<SnapshotContext> {
        &self.original
    }
    pub fn config(&self) -> &ConfigStore {
        &self.config
    }
    pub fn limits(&self) -> &ProvisionLimits {
        &self.limits
    }
    pub fn paths(&self) -> &InstallationPaths {
        &self.paths
    }
    fn pin(&self, model: PinnedModel) -> Pin {
        #[cfg(test)]
        if let Some(pin) = test_source::lookup(&self.paths.models_directory(), model) {
            return pin;
        }
        model.pin()
    }
    pub fn check<E>(
        &self,
        gate: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<(), ProvisionError<E>> {
        self.check_admission(gate)?;
        self.original.check()?;
        Ok(())
    }
    fn check_admission<E>(
        &self,
        gate: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<(), ProvisionError<E>> {
        self.original.check()?;
        let checked = gate();
        self.original.check()?;
        checked.map_err(ProvisionError::Admission)?;
        Ok(())
    }
    pub fn reader<E>(
        &self,
        bundle: &Path,
        gate: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<CapturedSourceReader, ProvisionError<E>> {
        self.check(gate)?;
        let reader = CapturedSourceReader::capture(
            bundle,
            graphit_fs::NodeKind::Directory,
            &self.limits.snapshot,
            self.limits.read,
            self.original.clone(),
        )?;
        self.check(gate)?;
        Ok(reader)
    }
    pub async fn install<E>(
        &self,
        model: PinnedModel,
        source: InstallSource<'_>,
        gate: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<InstalledModel, ProvisionError<E>> {
        self.install_observed(model, source, gate, None).await
    }
    /// [`Self::install`], counting the bytes received into `progress`.
    pub async fn install_observed<E>(
        &self,
        model: PinnedModel,
        source: InstallSource<'_>,
        gate: &mut impl FnMut() -> Result<(), E>,
        progress: Option<&AtomicU64>,
    ) -> Result<InstalledModel, ProvisionError<E>> {
        self.check(gate)?;
        let pin = self.pin(model);
        let bundle =
            self.paths
                .models_directory()
                .join(format!("{}-{}", model.id(), model.revision()));
        match fs::metadata(&bundle) {
            Ok(metadata) => {
                if !metadata.is_dir() {
                    return Err(ProvisionError::Conflict);
                }
                let existing = self.reader(&bundle, gate)?;
                let manifests = pin.manifests(model)?;
                if existing.nodes().any(|node| {
                    let path = node.relative();
                    !path.as_os_str().is_empty()
                        && path != Path::new(model.file())
                        && !manifests.iter().any(|(name, _)| path == Path::new(name))
                }) {
                    return Err(ProvisionError::Conflict);
                }
                for (name, expected) in manifests {
                    self.check(gate)?;
                    let file = existing.open_file(Path::new(&name))?;
                    if file.len() != expected.len() as u64 {
                        return Err(ProvisionError::Conflict);
                    }
                    let mut actual = vec![0; expected.len()];
                    file.stream(0)?.read_exact(&mut actual)?;
                    if actual != expected {
                        return Err(ProvisionError::Conflict);
                    }
                }
                self.bind_pin(model, &existing, Path::new("model.json"), gate)?;
                let manifest_relative = PathBuf::from("model.json");
                let selected = crate::models::select_bundle(
                    self,
                    &bundle,
                    &manifest_relative,
                    false,
                    None,
                    gate,
                )?;
                return Ok(InstalledModel {
                    bundle,
                    manifest_relative,
                    selected,
                });
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let stage = tempfile::Builder::new()
            .prefix(".model-stage-")
            .tempdir_in(self.paths.models_directory())?;
        self.check(gate)?;
        let mut output = fs::File::create_new(stage.path().join(model.file()))?;
        match source {
            InstallSource::Remote => self.fetch(&pin, &mut output, gate, progress).await?,
            InstallSource::Captured { reader, relative } => {
                self.original.check()?;
                let file = reader.open_file(relative)?;
                if file.len() != pin.bytes {
                    return Err(ProvisionError::Integrity);
                }
                let mut stream = file.stream(0)?;
                let mut digest = Sha256::new();
                let mut bytes = 0u64;
                let mut block = [0u8; 64 * 1024];
                loop {
                    // Preserve admission and Original around every copied block.
                    self.check_admission(gate)?;
                    let read = stream.read(&mut block)?;
                    self.check_admission(gate)?;
                    if read == 0 {
                        break;
                    }
                    bytes = bytes
                        .checked_add(read as u64)
                        .ok_or(ProvisionError::Integrity)?;
                    if bytes > pin.bytes {
                        return Err(ProvisionError::Integrity);
                    }
                    output.write_all(&block[..read])?;
                    digest.update(&block[..read]);
                    if let Some(progress) = progress {
                        progress.fetch_add(read as u64, Ordering::Relaxed);
                    }
                    self.check_admission(gate)?;
                }
                if bytes != pin.bytes || <[u8; 32]>::from(digest.finalize()) != pin.digest {
                    return Err(ProvisionError::Integrity);
                }
                // The exact bytes copied above must match the pinned digest.
            }
        }
        self.check(gate)?;
        drop(output);
        for (name, body) in pin.manifests(model)? {
            self.check(gate)?;
            if body.len() > self.limits.manifest.max_manifest_bytes {
                return Err(ProvisionError::Configuration);
            }
            fs::write(stage.path().join(name), &body)?;
            self.check(gate)?;
        }
        let staged = self.reader(stage.path(), gate)?;
        self.bind_pin(model, &staged, Path::new("model.json"), gate)?;
        let mut writer = self.artifacts.writer_with_context(&self.original)?;
        self.check(gate)?;
        match fs::metadata(&bundle) {
            Ok(metadata) => {
                if !metadata.is_dir() {
                    return Err(ProvisionError::Conflict);
                }
                let existing = self.reader(&bundle, gate)?;
                let signature = |reader: &CapturedSourceReader| {
                    reader
                        .nodes()
                        .map(|node| (node.relative().to_path_buf(), (node.digest(), node.bytes())))
                        .collect::<BTreeMap<_, _>>()
                };
                if signature(&staged) != signature(&existing) {
                    return Err(ProvisionError::Conflict);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        self.check(gate)?;
        // Capture and bind_pin already verified this private stage's digest;
        // the publisher also hashes and verifies its own physical copy.
        writer.publish(
            &ArtifactKey::new("models", model.id(), model.revision())?,
            stage.path(),
            &bundle,
            graphit_fs::NodeKind::Directory,
            ArtifactMode::Copy(CopyPolicy::FollowLinks),
        )?;
        drop(writer);
        self.check(gate)?;
        let manifest_relative = PathBuf::from("model.json");
        let selected =
            crate::models::select_bundle(self, &bundle, &manifest_relative, false, None, gate)?;
        self.check(gate)?;
        Ok(InstalledModel {
            bundle,
            manifest_relative,
            selected,
        })
    }
    fn bind_pin<E>(
        &self,
        model: PinnedModel,
        reader: &CapturedSourceReader,
        manifest: &Path,
        gate: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<(), ProvisionError<E>> {
        self.check(gate)?;
        bind_captured_model(
            reader,
            &self.original,
            manifest,
            &ModelSelection {
                id: model.id(),
                revision: model.revision(),
                task: model.task(),
            },
            &self.limits.manifest,
        )?;
        self.check(gate)
    }
    async fn fetch<E>(
        &self,
        pin: &Pin,
        file: &mut File,
        gate: &mut impl FnMut() -> Result<(), E>,
        progress: Option<&AtomicU64>,
    ) -> Result<(), ProvisionError<E>> {
        let mut url = Url::parse(&pin.url).map_err(|_| ProvisionError::Redirect)?;
        let mut clients = BTreeMap::new();
        for hop in 0..=2 {
            self.check(gate)?;
            let origin = match remote_origin(&url) {
                Some(origin) => origin.to_owned(),
                None if pin.loopback => url.origin().ascii_serialization(),
                None => return Err(ProvisionError::Redirect),
            };
            if let std::collections::btree_map::Entry::Vacant(entry) = clients.entry(origin.clone())
            {
                let client = BoundedClient::new(
                    ClientPolicy {
                        origin: &origin,
                        allow_loopback_http: pin.loopback,
                        proxy: None,
                        additional_roots: &[],
                    },
                    self.limits.http,
                )
                .map_err(|source| {
                    ProvisionError::Network(NetworkStreamError::Network {
                        source,
                        effect: graphit_http::client::NetworkEffect::NotSent,
                        accepted_bytes: 0,
                    })
                })?;
                entry.insert(client);
            }
            let mut admitting = || self.check_admission(gate);
            let result = receive(
                (pin.bytes, pin.digest),
                &clients[&origin],
                url.as_str(),
                file,
                &self.original,
                &mut admitting,
                progress,
            )
            .await
            .map_err(flatten)?;
            self.check(gate)?;
            match result {
                DownloadHop::Complete => return Ok(()),
                DownloadHop::Redirect(next) if hop < 2 => url = next,
                DownloadHop::Redirect(_) => return Err(ProvisionError::Redirect),
            }
        }
        Err(ProvisionError::Redirect)
    }
    /// Select an installed, captured manifest; infer runtime only in this App producer.
    pub fn select<E>(
        &self,
        manifest_relative: &Path,
        runtime: Option<graphit_daemon::model_service::RuntimeSettings>,
        gate: &mut impl FnMut() -> Result<(), E>,
    ) -> Result<bool, ProvisionError<E>> {
        self.check(gate)?;
        if manifest_relative.as_os_str().is_empty()
            || manifest_relative.as_os_str().len() > self.limits.manifest.max_relative_path_bytes
            || manifest_relative
                .components()
                .any(|part| !matches!(part, Component::Normal(_)))
        {
            return Err(ProvisionError::Configuration);
        }
        let manifest = self.paths.models_directory().join(manifest_relative);
        let parent = manifest.parent().ok_or(ProvisionError::Configuration)?;
        let bundle = fs::canonicalize(parent)?;
        let models = fs::canonicalize(self.paths.models_directory())?;
        if !bundle.starts_with(&models) {
            return Err(ProvisionError::Configuration);
        }
        let relative = PathBuf::from(manifest.file_name().ok_or(ProvisionError::Configuration)?);
        crate::models::select_bundle(self, &bundle, &relative, true, runtime, gate)
    }
}

pub fn manifest_name(dimensions: u64) -> String {
    if dimensions == 768 {
        "model.json".into()
    } else {
        format!("model-{dimensions}.json")
    }
}
pub fn remaining(original: &SnapshotContext) -> io::Result<Duration> {
    Ok(original
        .required_deadline()?
        .saturating_duration_since(Instant::now()))
}
fn remote_origin(url: &Url) -> Option<&'static str> {
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.port().is_some_and(|port| port != 443)
    {
        return None;
    }
    match url.host_str()? {
        "huggingface.co" => Some("https://huggingface.co"),
        "us.aws.cdn.hf.co" => Some("https://us.aws.cdn.hf.co"),
        _ => None,
    }
}
/// No diagnostic representation: a redirect can contain transient signed query data.
pub enum DownloadHop {
    Complete,
    Redirect(Url),
}
struct FileSink<'a> {
    expected: (u64, [u8; 32]),
    progress: Option<&'a AtomicU64>,
    file: &'a mut File,
    original: &'a SnapshotContext,
    url: Url,
    redirect: Option<Url>,
    bytes: u64,
    digest: Sha256,
}
impl NetworkResponseSink for FileSink<'_> {
    type Error = StageError;
    fn head(&mut self, status: StatusCode, headers: &HeaderMap) -> Result<(), StageError> {
        self.original.check()?;
        if matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308) {
            let mut values = headers.get_all(LOCATION).iter();
            let value = values
                .next()
                .ok_or(StageError::RedirectDenied)?
                .to_str()
                .map_err(|_| StageError::RedirectDenied)?;
            if values.next().is_some() {
                return Err(StageError::RedirectDenied);
            }
            let next = self
                .url
                .join(value)
                .map_err(|_| StageError::RedirectDenied)?;
            if remote_origin(&next).is_none() {
                return Err(StageError::RedirectDenied);
            }
            self.redirect = Some(next);
            return Err(StageError::Redirect);
        }
        if status != StatusCode::OK {
            return Err(StageError::Status(status.as_u16()));
        }
        if let Some(length) = headers.get(reqwest::header::CONTENT_LENGTH)
            && length.to_str().ok().and_then(|v| v.parse::<u64>().ok()) != Some(self.expected.0)
        {
            return Err(StageError::Integrity);
        }
        self.original.check().map_err(StageError::from)
    }
    fn chunk(&mut self, bytes: &[u8]) -> Result<(), StageError> {
        self.original.check()?;
        let next = self
            .bytes
            .checked_add(bytes.len() as u64)
            .ok_or(StageError::Integrity)?;
        if next > self.expected.0 {
            return Err(StageError::Integrity);
        }
        self.file.write_all(bytes)?;
        self.digest.update(bytes);
        self.bytes = next;
        if let Some(progress) = self.progress {
            progress.fetch_add(bytes.len() as u64, Ordering::Relaxed);
        }
        self.original.check().map_err(StageError::from)
    }
}
/// Receive into caller-owned private staging; integrity is always the actual fixed pin.
/// The supplied client owns origin admission. Redirects remain the fixed HTTPS allowlist.
pub async fn receive_pinned<E>(
    model: PinnedModel,
    client: &BoundedClient,
    url: &str,
    file: &mut File,
    original: &SnapshotContext,
    gate: &mut impl FnMut() -> Result<(), E>,
) -> Result<DownloadHop, ProvisionError<E>> {
    receive(
        (model.bytes(), model.digest()),
        client,
        url,
        file,
        original,
        gate,
        None,
    )
    .await
}
async fn receive<E>(
    expected: (u64, [u8; 32]),
    client: &BoundedClient,
    url: &str,
    file: &mut File,
    original: &SnapshotContext,
    gate: &mut impl FnMut() -> Result<(), E>,
    progress: Option<&AtomicU64>,
) -> Result<DownloadHop, ProvisionError<E>> {
    original.check()?;
    let mut sink = FileSink {
        expected,
        progress,
        file,
        original,
        url: Url::parse(url).map_err(|_| ProvisionError::Redirect)?,
        redirect: None,
        bytes: 0,
        digest: Sha256::new(),
    };
    let headers = HeaderMap::new();
    let mut denied = None;
    let result = {
        let mut admitting = || match gate() {
            Ok(()) => Ok(()),
            Err(error) => {
                if denied.is_none() {
                    denied = Some(error);
                }
                Err(())
            }
        };
        client
            .execute_stream_guarded(
                NetworkRequest {
                    method: Method::GET,
                    url,
                    headers: &headers,
                    body: &[],
                },
                NetworkRequestContext::new(original.required_deadline()?, original.cancellation()),
                &mut admitting,
                &mut sink,
            )
            .await
    };
    if let Err(error) = original.check() {
        let source = match error.kind() {
            io::ErrorKind::Interrupted => graphit_http::client::NetworkError::Cancelled,
            io::ErrorKind::TimedOut => graphit_http::client::NetworkError::Deadline,
            _ => return Err(error.into()),
        };
        let (effect, accepted_bytes) = match &result {
            Ok(response) => (
                graphit_http::client::NetworkEffect::MayHaveApplied,
                response.accepted_bytes(),
            ),
            Err(error) => (error.effect(), error.accepted_bytes()),
        };
        return Err(ProvisionError::Network(NetworkStreamError::Network {
            source,
            effect,
            accepted_bytes,
        }));
    }
    match result {
        Ok(_) => {
            if sink.bytes != expected.0 || <[u8; 32]>::from(sink.digest.finalize()) != expected.1 {
                return Err(ProvisionError::Integrity);
            }
            Ok(DownloadHop::Complete)
        }
        Err(NetworkStreamError::Sink {
            source: StageError::Redirect,
            effect,
            accepted_bytes,
        }) => {
            if let Some(source) = denied {
                return Err(ProvisionError::Network(NetworkStreamError::Admission {
                    source,
                    effect,
                    accepted_bytes,
                }));
            }
            Ok(DownloadHop::Redirect(
                sink.redirect.ok_or(ProvisionError::Redirect)?,
            ))
        }
        Err(NetworkStreamError::Admission {
            effect,
            accepted_bytes,
            ..
        }) => {
            let source = denied.ok_or(ProvisionError::Configuration)?;
            Err(ProvisionError::Network(NetworkStreamError::Admission {
                source,
                effect,
                accepted_bytes,
            }))
        }
        Err(NetworkStreamError::Network {
            source,
            effect,
            accepted_bytes,
        }) => Err(ProvisionError::Network(NetworkStreamError::Network {
            source,
            effect,
            accepted_bytes,
        })),
        Err(NetworkStreamError::Sink {
            source,
            effect,
            accepted_bytes,
        }) => Err(ProvisionError::Network(NetworkStreamError::Sink {
            source,
            effect,
            accepted_bytes,
        })),
    }
}

fn flatten<E>(error: ProvisionError<ProvisionError<E>>) -> ProvisionError<E> {
    match error {
        ProvisionError::Io { kind, native } => ProvisionError::Io { kind, native },
        ProvisionError::Artifact(e) => ProvisionError::Artifact(e),
        ProvisionError::Binding(e) => ProvisionError::Binding(e),
        ProvisionError::Model(e) => ProvisionError::Model(e),
        ProvisionError::Admission(e) => e,
        ProvisionError::Configuration => ProvisionError::Configuration,
        ProvisionError::Integrity => ProvisionError::Integrity,
        ProvisionError::Conflict => ProvisionError::Conflict,
        ProvisionError::Redirect => ProvisionError::Redirect,
        ProvisionError::Network(NetworkStreamError::Network {
            source,
            effect,
            accepted_bytes,
        }) => ProvisionError::Network(NetworkStreamError::Network {
            source,
            effect,
            accepted_bytes,
        }),
        ProvisionError::Network(NetworkStreamError::Sink {
            source,
            effect,
            accepted_bytes,
        }) => ProvisionError::Network(NetworkStreamError::Sink {
            source,
            effect,
            accepted_bytes,
        }),
        ProvisionError::Network(NetworkStreamError::Admission {
            source: ProvisionError::Admission(source),
            effect,
            accepted_bytes,
        }) => ProvisionError::Network(NetworkStreamError::Admission {
            source,
            effect,
            accepted_bytes,
        }),
        ProvisionError::Network(NetworkStreamError::Admission { source, .. }) => source,
    }
}

#[cfg(all(test, target_os = "linux"))]
mod namespace_tests;
