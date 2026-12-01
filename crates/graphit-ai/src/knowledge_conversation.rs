//! Private USER binding storage; App authorization remains a separate gate.
use graphit_core::{
    artifact_store::{
        ArtifactEntry, ArtifactKey, ArtifactLimits, ArtifactMode, ArtifactSnapshot, ArtifactStore,
        ArtifactWriter, CopyPolicy, GeneratedNode, PayloadMode, PayloadPolicy, PublicationScope,
        StoreOwner, ValidatedPayloadPlan,
    },
    file_io::SnapshotContext,
    file_lock::FileLock,
};
use graphit_fs::NodeKind;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    error::Error,
    fmt, io,
    io::Read,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::Arc,
};

const ADAPTER: &str = "graphit-ai";
const TYPE: &str = "knowledge-conversation";

#[derive(Clone, Copy)]
pub struct ConversationLimits {
    pub artifacts: ArtifactLimits,
    pub record_bytes: NonZeroUsize,
    pub field_bytes: NonZeroUsize,
    pub sources: NonZeroUsize,
    pub list_records: NonZeroUsize,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConversationSource {
    pub slug: String,
    pub source_path: String,
    pub physical_digest: Option<[u8; 32]>,
    pub compilation_digest: [u8; 32],
    pub recipe: String,
    pub fallback_title: String,
    pub kind_on_absent: String,
    pub max_summary_bytes: NonZeroUsize,
}
/// The agent a conversation runs on, from the one agent registry.
pub type ConversationEngine = graphit_hub::NativeBinding;
/// Observed selection data. No corpus-wide generation or authority is encoded.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConversationBinding {
    pub provider: String,
    pub engine: ConversationEngine,
    pub model: String,
    pub program: PathBuf,
    pub project_id: String,
    pub project_version: String,
    pub sources: Vec<ConversationSource>,
}
#[derive(Serialize, PartialEq, Eq)]
pub struct PublicConversation {
    pub conversation_id: String,
    pub provider: String,
    pub engine: ConversationEngine,
    pub model: String,
    pub project_id: String,
    pub project_version: String,
    pub selected_slugs: Vec<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u32,
    conversation_id: String,
    binding: ConversationBinding,
    native_id: String,
}
impl Record {
    fn public(&self) -> PublicConversation {
        PublicConversation {
            conversation_id: self.conversation_id.clone(),
            provider: self.binding.provider.clone(),
            engine: self.binding.engine,
            model: self.binding.model.clone(),
            project_id: self.binding.project_id.clone(),
            project_version: self.binding.project_version.clone(),
            selected_slugs: self
                .binding
                .sources
                .iter()
                .map(|s| s.slug.clone())
                .collect(),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConversationErrorKind {
    Request,
    InvalidInput,
    InvalidRecord,
    Limit,
    Missing,
    Conflict,
    BindingChanged,
    NativeSession,
    Store,
}
/// Formatting is sanitized; original owned causes require explicit inspection.
pub struct ConversationError {
    kind: ConversationErrorKind,
    cause: Option<Box<dyn Error + Send + Sync>>,
}
impl ConversationError {
    fn new(kind: ConversationErrorKind) -> Self {
        Self { kind, cause: None }
    }
    fn caused(kind: ConversationErrorKind, cause: impl Error + Send + Sync + 'static) -> Self {
        Self {
            kind,
            cause: Some(Box::new(cause)),
        }
    }
    pub fn kind(&self) -> ConversationErrorKind {
        self.kind
    }
    /// Operational diagnostics, never public wire output or default logging.
    pub fn cause(&self) -> Option<&(dyn Error + Send + Sync + 'static)> {
        self.cause.as_deref()
    }
}
impl fmt::Debug for ConversationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConversationError")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}
impl fmt::Display for ConversationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Knowledge conversation: {:?}", self.kind)
    }
}
impl Error for ConversationError {}
type Result<T> = std::result::Result<T, ConversationError>;
fn request(e: io::Error) -> ConversationError {
    ConversationError::caused(ConversationErrorKind::Request, e)
}
fn artifact(e: graphit_core::artifact_store::ArtifactError) -> ConversationError {
    ConversationError::caused(ConversationErrorKind::Store, e)
}
fn live(current: &SnapshotContext) -> Result<()> {
    current.check().map_err(request)
}
fn path(scope: &PublicationScope, id: &str) -> Result<PathBuf> {
    let name = format!(
        "graphit-ai-conversation-{}.json",
        hex::encode(Sha256::digest(id.as_bytes()))
    );
    Ok(scope.user_root().map_err(request)?.join(name))
}
fn find<'a>(
    snapshot: Option<&'a ArtifactSnapshot>,
    key: &ArtifactKey,
) -> Result<&'a ArtifactEntry> {
    snapshot
        .and_then(|s| s.entries().iter().find(|e| e.key() == key))
        .ok_or_else(|| ConversationError::new(ConversationErrorKind::Missing))
}
fn text(value: &str, limits: ConversationLimits, required: bool) -> Result<()> {
    if (required && value.is_empty()) || value.chars().any(char::is_control) {
        return Err(ConversationError::new(ConversationErrorKind::InvalidInput));
    }
    if value.len() > limits.field_bytes.get() {
        return Err(ConversationError::new(ConversationErrorKind::Limit));
    }
    Ok(())
}
fn binding(value: &ConversationBinding, limits: ConversationLimits) -> Result<()> {
    for field in [&value.provider, &value.project_id, &value.project_version] {
        text(field, limits, true)?;
    }
    // An empty model keeps the agent's own default.
    text(&value.model, limits, false)?;
    if !value.program.is_absolute() {
        return Err(ConversationError::new(ConversationErrorKind::InvalidInput));
    }
    if value.program.as_os_str().as_encoded_bytes().len() > limits.field_bytes.get()
        || value.sources.len() > limits.sources.get()
    {
        return Err(ConversationError::new(ConversationErrorKind::Limit));
    }
    for (index, source) in value.sources.iter().enumerate() {
        for field in [&source.slug, &source.source_path, &source.recipe] {
            text(field, limits, true)?;
        }
        for field in [&source.fallback_title, &source.kind_on_absent] {
            text(field, limits, false)?;
        }
        if value.sources[..index].iter().any(|s| s.slug == source.slug) {
            return Err(ConversationError::new(ConversationErrorKind::InvalidInput));
        }
    }
    Ok(())
}
struct Encoder {
    bytes: Vec<u8>,
    limit: usize,
}
impl io::Write for Encoder {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit.saturating_sub(self.bytes.len()) {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.bytes
            .try_reserve(bytes.len())
            .map_err(io::Error::other)?;
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn encode(record: &Record, limits: ConversationLimits) -> Result<Vec<u8>> {
    let mut writer = Encoder {
        bytes: Vec::new(),
        limit: limits.record_bytes.get(),
    };
    serde_json::to_writer(&mut writer, record)
        .map_err(|e| ConversationError::caused(ConversationErrorKind::Limit, e))?;
    Ok(writer.bytes)
}

/// USER conversation persistence at configured paths. Callers separately obtain
/// current USER admissions and retain the original request.
pub struct KnowledgeConversationStore {
    store: ArtifactStore,
    limits: ConversationLimits,
}
impl KnowledgeConversationStore {
    pub fn new(
        scope: PublicationScope,
        current: Arc<SnapshotContext>,
        limits: ConversationLimits,
    ) -> Result<Self> {
        current.check().map_err(request)?;
        if !matches!(scope.owner(), StoreOwner::User { .. }) {
            return Err(ConversationError::new(ConversationErrorKind::InvalidInput));
        }
        Ok(Self {
            store: ArtifactStore::new(scope, limits.artifacts),
            limits,
        })
    }
    fn turn_writer(
        &self,
        id: &str,
        current: &Arc<SnapshotContext>,
    ) -> Result<(ArtifactWriter, FileLock)> {
        live(current)?;
        let writer = self.store.writer_with_context(current).map_err(artifact)?;
        let lock_path = path(self.store.scope(), id)?.with_extension("lock");
        writer
            .ensure_publication_parent(&lock_path)
            .map_err(artifact)?;
        let guard = FileLock::acquire_in_existing_parent_until(
            &lock_path,
            current.deadline(),
            current.cancellation(),
        )
        .map_err(|error| match error.kind() {
            io::ErrorKind::Interrupted | io::ErrorKind::TimedOut => request(error),
            _ => ConversationError::caused(ConversationErrorKind::Store, error),
        })?;
        live(current)?;
        Ok((writer, guard))
    }
    fn key(&self, id: &str) -> Result<ArtifactKey> {
        let key = ArtifactKey::new(ADAPTER, TYPE, id)
            .map_err(|e| ConversationError::caused(ConversationErrorKind::InvalidInput, e))?;
        self.limits
            .artifacts
            .validate_key(&key)
            .map_err(|e| ConversationError::caused(ConversationErrorKind::Limit, e))?;
        Ok(key)
    }
    fn load(&self, current: &Arc<SnapshotContext>) -> Result<Option<ArtifactSnapshot>> {
        live(current)?;
        let observed = self.store.load().map_err(artifact);
        live(current)?;
        observed
    }
    fn read_entry(&self, entry: &ArtifactEntry, current: &Arc<SnapshotContext>) -> Result<Record> {
        live(current)?;
        let key = self.key(entry.key().id())?;
        let destination = path(self.store.scope(), key.id())?;
        if entry.key() != &key
            || entry.destination() != destination
            || entry.kind() != NodeKind::File
            || entry.mode() != ArtifactMode::Copy(CopyPolicy::FollowLinks)
        {
            return Err(ConversationError::new(ConversationErrorKind::InvalidRecord));
        }
        let mut bytes = Vec::new();
        let mut file = std::fs::File::open(&destination).map_err(request)?;
        let mut block = [0u8; 16 * 1024];
        loop {
            live(current)?;
            let count = file.read(&mut block).map_err(request)?;
            if count == 0 {
                break;
            }
            let total = bytes
                .len()
                .checked_add(count)
                .filter(|total| *total <= self.limits.record_bytes.get())
                .ok_or_else(|| ConversationError::new(ConversationErrorKind::Limit))?;
            bytes
                .try_reserve(total - bytes.len())
                .map_err(|error| ConversationError::caused(ConversationErrorKind::Limit, error))?;
            bytes.extend_from_slice(&block[..count]);
        }
        live(current)?;
        let record: Record = serde_json::from_slice(&bytes)
            .map_err(|e| ConversationError::caused(ConversationErrorKind::InvalidRecord, e))?;
        if record.version != 1 || record.conversation_id != key.id() {
            return Err(ConversationError::new(ConversationErrorKind::InvalidRecord));
        }
        binding(&record.binding, self.limits)?;
        text(&record.native_id, self.limits, true)?;
        live(current)?;
        Ok(record)
    }
    pub fn read(&self, id: &str, current: &Arc<SnapshotContext>) -> Result<PublicConversation> {
        let key = self.key(id)?;
        let snapshot = self.load(current)?;
        Ok(self
            .read_entry(find(snapshot.as_ref(), &key)?, current)?
            .public())
    }
    pub fn list(&self, current: &Arc<SnapshotContext>) -> Result<Vec<PublicConversation>> {
        let snapshot = self.load(current)?;
        let mut output = Vec::new();
        if let Some(snapshot) = snapshot {
            for entry in snapshot
                .entries()
                .iter()
                .filter(|e| e.key().adapter() == ADAPTER && e.key().artifact_type() == TYPE)
            {
                current.check().map_err(request)?;
                if output.len() == self.limits.list_records.get() {
                    return Err(ConversationError::new(ConversationErrorKind::Limit));
                }
                output
                    .try_reserve(1)
                    .map_err(|e| ConversationError::caused(ConversationErrorKind::Limit, e))?;
                output.push(self.read_entry(entry, current)?.public());
            }
        }
        output.sort_by(|a, b| a.conversation_id.cmp(&b.conversation_id));
        live(current)?;
        Ok(output)
    }
    /// Reserve a new Graphit selector before any native execution, without a
    /// provisional persisted record or vendor-generated identity.
    pub fn begin_create(
        &self,
        id: &str,
        metadata: ConversationBinding,
        current: &Arc<SnapshotContext>,
    ) -> Result<ConversationTurn> {
        let key = self.key(id)?;
        binding(&metadata, self.limits)?;
        encode(
            &Record {
                version: 1,
                conversation_id: id.into(),
                binding: metadata.clone(),
                native_id: String::new(),
            },
            self.limits,
        )?;
        live(current)?;
        let (writer, turn_guard) = self.turn_writer(id, current)?;
        let snapshot = writer.load().map_err(artifact)?;
        if snapshot
            .as_ref()
            .is_some_and(|s| s.entries().iter().any(|e| e.key() == &key))
        {
            return Err(ConversationError::new(ConversationErrorKind::Conflict));
        }
        let destination = path(self.store.scope(), id)?;
        match std::fs::metadata(&destination) {
            Ok(_) => return Err(ConversationError::new(ConversationErrorKind::Conflict)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(request(error)),
        }
        live(current)?;
        Ok(ConversationTurn {
            writer,
            _turn_guard: turn_guard,
            store: self.store.clone(),
            limits: self.limits,
            key,
            binding: metadata,
            expected: None,
            observed: None,
            session_failed: false,
        })
    }
    pub fn begin_turn(
        &self,
        id: &str,
        metadata: &ConversationBinding,
        current: &Arc<SnapshotContext>,
    ) -> Result<ConversationTurn> {
        let key = self.key(id)?;
        binding(metadata, self.limits)?;
        live(current)?;
        let (writer, turn_guard) = self.turn_writer(id, current)?;
        let snapshot = writer.load().map_err(artifact)?;
        let record = self.read_entry(find(snapshot.as_ref(), &key)?, current)?;
        if &record.binding != metadata {
            return Err(ConversationError::new(
                ConversationErrorKind::BindingChanged,
            ));
        }
        Ok(ConversationTurn {
            writer,
            _turn_guard: turn_guard,
            store: self.store.clone(),
            limits: self.limits,
            key,
            binding: record.binding,
            expected: Some(record.native_id),
            observed: None,
            session_failed: false,
        })
    }
    pub fn delete(&self, id: &str, current: &Arc<SnapshotContext>) -> Result<()> {
        let key = self.key(id)?;
        live(current)?;
        let (mut writer, _turn_guard) = self.turn_writer(id, current)?;
        let snapshot = writer.load().map_err(artifact)?;
        self.read_entry(find(snapshot.as_ref(), &key)?, current)?;
        writer.remove(&key).map_err(artifact)?;
        live(current)
    }
}

/// Owns the native-session lock for this conversation through the entire turn. App must transfer
/// it to durable custody before the first execution poll, preserving it while
/// any RemainingProcess still owns unfinished native execution.
pub struct ConversationTurn {
    writer: ArtifactWriter,
    _turn_guard: FileLock,
    store: ArtifactStore,
    limits: ConversationLimits,
    key: ArtifactKey,
    binding: ConversationBinding,
    expected: Option<String>,
    observed: Option<String>,
    session_failed: bool,
}
fn binding_changed() -> ConversationError {
    ConversationError::new(ConversationErrorKind::BindingChanged)
}
impl ConversationTurn {
    /// The native session to resume, when this is a follow-up, for a run of the held binding.
    /// The agent, executable and model must be the ones the conversation started with.
    pub fn resume(
        &self,
        engine: ConversationEngine,
        program: &Path,
        model: &str,
        current: &Arc<SnapshotContext>,
    ) -> Result<Option<&str>> {
        live(current)?;
        current.required_deadline().map_err(request)?;
        if self.binding.engine != engine
            || program != self.binding.program
            || model != self.binding.model
            || self.session_failed
        {
            return Err(binding_changed());
        }
        Ok(self.expected.as_deref())
    }
    /// Consume the native session the agent announced. A follow-up must continue the held
    /// session; a different one fails the turn.
    pub fn observe_engine_session(
        &mut self,
        engine: ConversationEngine,
        id: &str,
        current: &Arc<SnapshotContext>,
    ) -> Result<()> {
        if self.binding.engine != engine {
            return Err(binding_changed());
        }
        self.observe_session(id, current)
    }
    fn observe_session(&mut self, id: &str, current: &Arc<SnapshotContext>) -> Result<()> {
        live(current)?;
        if self.session_failed {
            return Err(ConversationError::new(ConversationErrorKind::NativeSession));
        }
        if let Err(error) = text(id, self.limits, true) {
            self.session_failed = true;
            return Err(error);
        }
        if self.expected.as_deref().is_some_and(|e| e != id)
            || self.observed.as_deref().is_some_and(|o| o != id)
        {
            self.session_failed = true;
            return Err(ConversationError::new(ConversationErrorKind::NativeSession));
        }
        if self.observed.is_none() {
            self.observed = Some(id.into());
        }
        Ok(())
    }
    /// Commit observed binding; an error leaves the owned guard with the caller.
    /// This operation cannot establish that Process cleanup is terminal.
    pub fn commit(&mut self, current: &Arc<SnapshotContext>) -> Result<PublicConversation> {
        live(current)?;
        if self.session_failed {
            return Err(ConversationError::new(ConversationErrorKind::NativeSession));
        }
        let native = self
            .observed
            .as_ref()
            .ok_or_else(|| ConversationError::new(ConversationErrorKind::NativeSession))?;
        let record = Record {
            version: 1,
            conversation_id: self.key.id().into(),
            binding: self.binding.clone(),
            native_id: native.clone(),
        };
        let bytes = encode(&record, self.limits)?;
        let mode = PayloadMode::private_file();
        let policy = PayloadPolicy::new(NodeKind::File, mode, self.limits.artifacts.copy_limits());
        let plan = ValidatedPayloadPlan::generated(
            [GeneratedNode::file(PathBuf::new(), bytes, mode).map_err(request)?],
            &policy,
            current,
        )
        .map_err(request)?;
        self.writer
            .publish_generated(
                &self.key,
                &plan,
                &path(self.store.scope(), self.key.id())?,
                NodeKind::File,
                ArtifactMode::Copy(CopyPolicy::FollowLinks),
            )
            .map_err(artifact)?;
        live(current)?;
        Ok(record.public())
    }
}
