//! Embedding execution for an already admitted service selection.
//!
//! Model observations are data, never authority. The caller resolves a coherent
//! vector-space identity and retains its corpus admission independently. Remote
//! selection does not require a local slot, manifest, process or loaded model.
use axum::http::{HeaderMap, HeaderValue, header};
use graphit_ai::{
    direct_embedding::{self, DirectEmbeddingError},
    embedding::{EmbeddingError, EmbeddingInput, EmbeddingLimits, GuardedEmbeddingError},
    graphit_embedding::GraphitEmbeddings,
};
use graphit_auth::{
    Service, ServiceBinding, ServicePurpose, ServiceUseError,
    broker::{BrokerEmbeddingService, BrokerError, BrokerRequestContext},
};
use graphit_core::{
    file_io::SnapshotContext, file_lock::Cancellation, runtime_key::RuntimeKeyOwner,
};
use graphit_daemon::{
    broker_verifiers::{BrokerVerifierCache, BrokerVerifierCacheError},
    model_service::{
        EmbedInput, EmbedOperation, ExpectedModel, ModelErrorKind, ModelServiceClient,
        ModelServiceError,
    },
};
use graphit_http::client::BoundedClient;
use std::{
    error::Error,
    fmt, io,
    net::SocketAddr,
    time::{Duration, Instant},
};
use tokio::net::TcpStream;
use zeroize::Zeroizing;

/// Portable model observations resolved by the composition layer. In particular,
/// `revision` must describe the resolved service rather than a fabricated local
/// artifact. Operational device/threads and credentials do not identify vectors.
#[derive(Clone, Eq, PartialEq)]
pub struct EmbeddingMetadata {
    pub vector_id: [u8; 32],
    pub dimensions: u64,
    pub model: String,
    pub revision: String,
    pub local_generation: Option<u64>,
}
impl EmbeddingMetadata {
    pub fn local(expected: &ExpectedModel) -> Result<Self, EmbeddingServiceError> {
        let metadata = Self {
            vector_id: expected.vector_id(),
            dimensions: expected
                .dimensions()
                .ok_or(EmbeddingServiceError::Metadata)?,
            model: expected.model().to_owned(),
            revision: expected.revision().to_owned(),
            local_generation: None,
        };
        metadata.validate()?;
        Ok(metadata)
    }
    pub fn remote(
        vector_id: [u8; 32],
        dimensions: u64,
        model: String,
        revision: String,
    ) -> Result<Self, EmbeddingServiceError> {
        let metadata = Self {
            vector_id,
            dimensions,
            model,
            revision,
            local_generation: None,
        };
        metadata.validate()?;
        Ok(metadata)
    }
    fn validate(&self) -> Result<usize, EmbeddingServiceError> {
        if self.model.trim().is_empty() || self.revision.trim().is_empty() {
            return Err(EmbeddingServiceError::Metadata);
        }
        usize::try_from(self.dimensions)
            .ok()
            .filter(|width| *width > 0)
            .ok_or(EmbeddingServiceError::Metadata)
    }
    fn matches_local(&self, expected: &ExpectedModel) -> bool {
        self.vector_id == expected.vector_id()
            && Some(self.dimensions) == expected.dimensions()
            && self.model == expected.model()
            && self.revision == expected.revision()
    }
}

pub struct EmbeddingResult {
    pub metadata: EmbeddingMetadata,
    pub vectors: Vec<Vec<f32>>,
}

#[derive(Clone, Copy)]
pub struct LocalEmbeddingResources<'a> {
    pub client: &'a ModelServiceClient,
    pub runtime: &'a RuntimeKeyOwner,
    pub expected: &'a ExpectedModel,
    pub address: SocketAddr,
}

/// Borrow existing owners. `local` is required only for an actual Local binding.
pub struct EmbeddingResources<'a> {
    pub local: Option<LocalEmbeddingResources<'a>>,
    pub http: Option<&'a BoundedClient>,
    pub brokers: &'a BrokerVerifierCache,
    pub limits: EmbeddingLimits,
}

#[derive(Debug)]
pub enum EmbeddingServiceError {
    Service(ServiceUseError),
    Local(ModelServiceError),
    Direct(DirectEmbeddingError),
    Broker(BrokerError),
    Verifier(BrokerVerifierCacheError),
    Graphit(GuardedEmbeddingError<ServiceUseError>),
    MissingLocal,
    MissingHttp,
    Unavailable,
    Operation(io::Error),
    Metadata,
    Output,
}
impl fmt::Display for EmbeddingServiceError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "embedding service: {self:?}")
    }
}
impl Error for EmbeddingServiceError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Service(error) => Some(error),
            Self::Local(error) => Some(error),
            Self::Direct(error) => Some(error),
            Self::Broker(error) => Some(error),
            Self::Verifier(error) => Some(error),
            Self::Graphit(error) => Some(error),
            Self::Operation(error) => Some(error),
            Self::Metadata
            | Self::Output
            | Self::MissingLocal
            | Self::MissingHttp
            | Self::Unavailable => None,
        }
    }
}
impl From<ServiceUseError> for EmbeddingServiceError {
    fn from(error: ServiceUseError) -> Self {
        Self::Service(error)
    }
}
impl From<ModelServiceError> for EmbeddingServiceError {
    fn from(error: ModelServiceError) -> Self {
        Self::Local(error)
    }
}
impl From<DirectEmbeddingError> for EmbeddingServiceError {
    fn from(error: DirectEmbeddingError) -> Self {
        Self::Direct(error)
    }
}
impl From<io::Error> for EmbeddingServiceError {
    fn from(error: io::Error) -> Self {
        Self::Operation(error)
    }
}

fn output(
    metadata: &EmbeddingMetadata,
    expected_count: usize,
    vectors: Vec<Vec<f32>>,
    local_generation: Option<u64>,
) -> Result<EmbeddingResult, EmbeddingServiceError> {
    let width = metadata.validate()?;
    if vectors.len() != expected_count
        || vectors
            .iter()
            .any(|vector| vector.len() != width || vector.iter().any(|n| !n.is_finite()))
    {
        return Err(EmbeddingServiceError::Output);
    }
    let mut metadata = metadata.clone();
    metadata.local_generation = local_generation;
    Ok(EmbeddingResult { metadata, vectors })
}

fn embedding_input(input: EmbedInput) -> EmbeddingInput {
    match input {
        EmbedInput::Query | EmbedInput::CodeQuery => EmbeddingInput::Query,
        EmbedInput::Document | EmbedInput::CodeDocument => EmbeddingInput::Document,
    }
}

/// Broker metadata discovery is cached by the verifier; this bounds a cold lookup.
const METADATA_TIMEOUT: Duration = Duration::from_secs(30);

/// The context of one finite operation that has no caller context of its own;
/// dropping the caller's future cancels it.
fn operation_context(deadline: Instant) -> Result<SnapshotContext, EmbeddingServiceError> {
    if Instant::now() >= deadline {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(SnapshotContext::new(deadline, Cancellation::default()))
}

/// Preserve the strict private RPC and its actual model generation.
async fn embed_local(
    original: &SnapshotContext,
    service: &Service,
    resources: LocalEmbeddingResources<'_>,
    metadata: &EmbeddingMetadata,
    operation: EmbedOperation,
) -> Result<EmbeddingResult, EmbeddingServiceError> {
    if !matches!(
        service.binding(),
        ServiceBinding::Local {
            purpose: ServicePurpose::Embedding,
            ..
        }
    ) {
        return Err(ServiceUseError::WrongMode.into());
    }
    if !metadata.matches_local(resources.expected) {
        return Err(EmbeddingServiceError::Metadata);
    }
    metadata.validate()?;
    let count = operation.texts.len();
    if Instant::now() >= operation.deadline {
        return Err(io::ErrorKind::TimedOut.into());
    }
    let result = resources
        .client
        .embed(
            service,
            original,
            resources.runtime,
            resources.expected,
            operation,
            TcpStream::connect(resources.address),
        )
        .await?;
    output(metadata, count, result.vectors, Some(result.generation))
}

/// Embed through the selected Direct provider within the operation's deadline.
async fn embed_direct(
    original: &SnapshotContext,
    service: &Service,
    resources: &EmbeddingResources<'_>,
    metadata: &EmbeddingMetadata,
    operation: EmbedOperation,
) -> Result<EmbeddingResult, EmbeddingServiceError> {
    metadata.validate()?;
    let selected = match service.binding() {
        ServiceBinding::Direct {
            purpose: ServicePurpose::Embedding,
            protocol,
            model,
            model_revision,
            recipe,
            dimensions,
            ..
        } => crate::embedding_metadata::direct(
            *protocol,
            model,
            model_revision,
            recipe,
            *dimensions,
        )?,
        _ => return Err(ServiceUseError::WrongMode.into()),
    };
    if !same_space(metadata, &selected) {
        return Err(EmbeddingServiceError::Metadata);
    }
    original.check()?;
    if Instant::now() >= operation.deadline {
        return Err(io::ErrorKind::TimedOut.into());
    }
    // Background callers pass a deadline-free service context: the request is
    // bounded by the operation's own deadline under the caller's cancellation.
    let deadline = original
        .deadline()
        .map_or(operation.deadline, |outer| outer.min(operation.deadline));
    let bounded = SnapshotContext::new(deadline, original.cancellation().clone());
    let texts: Vec<_> = operation.texts.iter().map(String::as_str).collect();
    let vectors = direct_embedding::embed(
        service,
        &bounded,
        &texts,
        embedding_input(operation.input),
        resources.http.ok_or(EmbeddingServiceError::MissingHttp)?,
        resources.limits,
    )
    .await?;
    service.check()?;
    output(metadata, texts.len(), vectors, None)
}
impl From<io::ErrorKind> for EmbeddingServiceError {
    fn from(kind: io::ErrorKind) -> Self {
        Self::Operation(kind.into())
    }
}

impl From<BrokerError> for EmbeddingServiceError {
    fn from(error: BrokerError) -> Self {
        Self::Broker(error)
    }
}
impl From<BrokerVerifierCacheError> for EmbeddingServiceError {
    fn from(error: BrokerVerifierCacheError) -> Self {
        Self::Verifier(error)
    }
}
impl From<GuardedEmbeddingError<ServiceUseError>> for EmbeddingServiceError {
    fn from(error: GuardedEmbeddingError<ServiceUseError>) -> Self {
        Self::Graphit(error)
    }
}
fn same_space(left: &EmbeddingMetadata, right: &EmbeddingMetadata) -> bool {
    left.vector_id == right.vector_id
        && left.dimensions == right.dimensions
        && left.model == right.model
        && left.revision == right.revision
}
async fn broker_service(
    service: &Service,
    resources: &EmbeddingResources<'_>,
    original: &SnapshotContext,
) -> Result<BrokerEmbeddingService, EmbeddingServiceError> {
    if !matches!(
        service.binding(),
        ServiceBinding::Broker {
            purpose: ServicePurpose::Embedding,
            ..
        }
    ) {
        return Err(ServiceUseError::WrongMode.into());
    }
    let verifier = resources.brokers.get(service)?;
    let metadata = verifier
        .metadata(BrokerRequestContext::new(original))
        .await?;
    original.check()?;
    metadata
        .embedding_service()?
        .ok_or(EmbeddingServiceError::Unavailable)
}

/// Bytes per embedding window for `service` (see `graphit_core::embedding_windows`):
/// within the Broker's `max_input_bytes` and its model window `max_input_tokens`
/// (less the prefix reserve), capped at the default window. Other services, and a
/// Broker that reports no token window, use the default window.
pub async fn window_bytes(
    service: &Service,
    resources: &EmbeddingResources<'_>,
) -> Result<usize, EmbeddingServiceError> {
    Ok(match service.binding() {
        ServiceBinding::Broker {
            purpose: ServicePurpose::Embedding,
            ..
        } => {
            let original = operation_context(Instant::now() + METADATA_TIMEOUT)?;
            let broker = broker_service(service, resources, &original).await?;
            graphit_core::embedding_windows::window_bytes(
                Some(broker.max_input_bytes),
                broker.max_input_tokens,
            )
        }
        _ => graphit_core::embedding_windows::DEFAULT_WINDOW_BYTES,
    })
}

/// The embedding service `caller` searches with, from the one selection point
/// (`RoleIssuer::service`). `None` when that provider has embeddings disabled, for example a
/// Broker that does not serve them: the search then runs without a model and says so. A Broker
/// session never gets this machine's local model instead.
pub fn search_service(
    issuer: &graphit_auth::RoleIssuer,
    caller: &graphit_auth::Principal,
) -> Result<Option<Service>, ServiceUseError> {
    match issuer.service(caller, ServicePurpose::Embedding) {
        Ok(service) => Ok(Some(service)),
        // No model serves the query: the service is off, or a Broker is configured and the
        // installation is not signed in to it (nothing is active). Search answers lexically.
        Err(
            ServiceUseError::Disabled
            | ServiceUseError::Profile(graphit_auth::profile::ProfileError::NoActive),
        ) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Resolve only the explicitly selected embedding service. This never resolves
/// reranking or starts a model process. The returned metadata grants no access.
pub async fn metadata(
    service: &Service,
    resources: &EmbeddingResources<'_>,
) -> Result<EmbeddingMetadata, EmbeddingServiceError> {
    match service.binding() {
        ServiceBinding::Local {
            purpose: ServicePurpose::Embedding,
            ..
        } => EmbeddingMetadata::local(
            resources
                .local
                .ok_or(EmbeddingServiceError::MissingLocal)?
                .expected,
        ),
        ServiceBinding::Direct {
            purpose: ServicePurpose::Embedding,
            protocol,
            model,
            model_revision,
            recipe,
            dimensions,
            ..
        } => {
            crate::embedding_metadata::direct(*protocol, model, model_revision, recipe, *dimensions)
        }
        ServiceBinding::Broker {
            purpose: ServicePurpose::Embedding,
            ..
        } => {
            let original = operation_context(Instant::now() + METADATA_TIMEOUT)?;
            let service = broker_service(service, resources, &original).await?;
            crate::embedding_metadata::broker(&service)
        }
        _ => Err(ServiceUseError::WrongMode.into()),
    }
}

/// Execute the selected mode through its concrete existing client. Only the Local
/// branch requires a model child; no mode silently falls back to another provider.
/// One operation without a caller context; dropping its future cancels it.
pub async fn embed(
    service: &Service,
    resources: &EmbeddingResources<'_>,
    expected: &EmbeddingMetadata,
    operation: EmbedOperation,
) -> Result<EmbeddingResult, EmbeddingServiceError> {
    let original = operation_context(operation.deadline)?;
    embed_within(&original, service, resources, expected, operation).await
}

/// `original` carries the caller's cancellation; the operation keeps its own deadline.
pub async fn embed_within(
    original: &SnapshotContext,
    service: &Service,
    resources: &EmbeddingResources<'_>,
    expected: &EmbeddingMetadata,
    operation: EmbedOperation,
) -> Result<EmbeddingResult, EmbeddingServiceError> {
    match service.binding() {
        ServiceBinding::Local {
            purpose: ServicePurpose::Embedding,
            ..
        } => {
            embed_local(
                original,
                service,
                resources.local.ok_or(EmbeddingServiceError::MissingLocal)?,
                expected,
                operation,
            )
            .await
        }
        ServiceBinding::Direct {
            purpose: ServicePurpose::Embedding,
            ..
        } => embed_direct(original, service, resources, expected, operation).await,
        ServiceBinding::Broker {
            purpose: ServicePurpose::Embedding,
            ..
        } => {
            if Instant::now() >= operation.deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let broker = broker_service(service, resources, original).await?;
            if !same_space(expected, &crate::embedding_metadata::broker(&broker)?) {
                return Err(EmbeddingServiceError::Metadata);
            }
            let client = GraphitEmbeddings::new(
                resources.http.ok_or(EmbeddingServiceError::MissingHttp)?,
                &broker,
                resources.limits,
            )
            .map_err(|source| {
                EmbeddingServiceError::Graphit(GuardedEmbeddingError::Embedding {
                    source,
                    effect: graphit_http::client::NetworkEffect::NotSent,
                    completed: Vec::new(),
                    usage: Vec::new(),
                })
            })?;
            service.check()?;
            let mut headers = HeaderMap::new();
            if let Some(credential) = service.credential() {
                let mut bearer = Zeroizing::new(String::from("Bearer "));
                bearer
                    .try_reserve(credential.len())
                    .map_err(io::Error::other)?;
                bearer.push_str(credential);
                let mut value = HeaderValue::from_bytes(bearer.as_bytes())
                    .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
                value.set_sensitive(true);
                headers.insert(header::AUTHORIZATION, value);
            }
            let texts: Vec<_> = operation.texts.iter().map(String::as_str).collect();
            let input = embedding_input(operation.input);
            let context = graphit_ai::context::InferenceContext::new(
                original.cancellation(),
                operation.deadline,
            );
            let result = client
                .embed_guarded(&texts, input, &headers, context, &mut || service.check())
                .await?;
            output(expected, texts.len(), result.into_vectors(), None)
        }
        _ => Err(ServiceUseError::WrongMode.into()),
    }
}

impl EmbeddingServiceError {
    pub fn into_io(self) -> io::Error {
        let kind = match self.kind() {
            ModelErrorKind::Cancelled => io::ErrorKind::Interrupted,
            ModelErrorKind::Deadline => io::ErrorKind::TimedOut,
            ModelErrorKind::Authentication => io::ErrorKind::PermissionDenied,
            ModelErrorKind::Configuration | ModelErrorKind::Limit => io::ErrorKind::InvalidInput,
            ModelErrorKind::ConfigChanged | ModelErrorKind::Output => io::ErrorKind::InvalidData,
            ModelErrorKind::Selection => io::ErrorKind::NotConnected,
            _ => io::ErrorKind::Other,
        };
        io::Error::new(kind, self)
    }

    /// Finite classification for consumers' existing model error/status paths;
    /// the concrete provider cause remains available through Error::source.
    pub fn kind(&self) -> ModelErrorKind {
        match self {
            Self::Local(error) => error.kind(),
            Self::Operation(error) => match error.kind() {
                io::ErrorKind::Interrupted => ModelErrorKind::Cancelled,
                io::ErrorKind::TimedOut => ModelErrorKind::Deadline,
                _ => ModelErrorKind::Transport,
            },
            Self::Service(error) => service_kind(error),
            Self::Verifier(BrokerVerifierCacheError::Service(error)) => service_kind(error),
            Self::Verifier(_) => ModelErrorKind::Authentication,
            Self::Broker(BrokerError::Cancelled) => ModelErrorKind::Cancelled,
            Self::Broker(BrokerError::Deadline) => ModelErrorKind::Deadline,
            Self::Broker(BrokerError::Connection | BrokerError::Transport) => {
                ModelErrorKind::Transport
            }
            Self::Broker(_) => ModelErrorKind::Authentication,
            Self::Direct(DirectEmbeddingError::UnsupportedBinding) => ModelErrorKind::Selection,
            Self::Direct(DirectEmbeddingError::Context(error)) => io_kind(error.kind()),
            Self::Direct(DirectEmbeddingError::Service { source, .. })
            | Self::Graphit(GuardedEmbeddingError::Admission { source, .. }) => {
                service_kind(source)
            }
            Self::Direct(DirectEmbeddingError::Embedding { source, .. })
            | Self::Graphit(GuardedEmbeddingError::Embedding { source, .. }) => {
                embedding_kind(*source)
            }
            Self::Output => ModelErrorKind::Output,
            Self::Metadata => ModelErrorKind::ConfigChanged,
            Self::MissingHttp | Self::MissingLocal | Self::Unavailable => ModelErrorKind::Selection,
        }
    }
}

/// Whether `error` says the provider serves no embeddings at all (a Broker without the
/// service). Indexing then makes no vectors and reports `models_unavailable`, never a failure.
pub fn unavailable(error: &io::Error) -> bool {
    let mut source = error.get_ref().map(|e| e as &(dyn Error + 'static));
    while let Some(cause) = source {
        if matches!(
            cause.downcast_ref::<EmbeddingServiceError>(),
            Some(EmbeddingServiceError::Unavailable)
        ) {
            return true;
        }
        // A wrapped `io::Error` hides its payload from `source`; step into it.
        source = match cause.downcast_ref::<io::Error>() {
            Some(inner) => inner.get_ref().map(|e| e as &(dyn Error + 'static)),
            None => cause.source(),
        };
    }
    false
}

pub(crate) fn service_kind(error: &ServiceUseError) -> ModelErrorKind {
    use graphit_auth::{AuthError, profile::ProfileError};
    match error {
        ServiceUseError::Auth(AuthError::Request)
        | ServiceUseError::Profile(ProfileError::Cancelled)
        | ServiceUseError::Broker(BrokerError::Cancelled) => ModelErrorKind::Cancelled,
        ServiceUseError::Profile(ProfileError::Deadline)
        | ServiceUseError::Broker(BrokerError::Deadline) => ModelErrorKind::Deadline,
        ServiceUseError::Auth(AuthError::Unavailable)
        | ServiceUseError::Broker(BrokerError::Connection | BrokerError::Transport) => {
            ModelErrorKind::Transport
        }
        ServiceUseError::Broker(BrokerError::Busy) => ModelErrorKind::Busy,
        ServiceUseError::Broker(
            BrokerError::InvalidMetadata | BrokerError::InvalidDocument | BrokerError::InvalidKeys,
        ) => ModelErrorKind::Output,
        ServiceUseError::Profile(ProfileError::Limit)
        | ServiceUseError::Broker(BrokerError::Limit) => ModelErrorKind::Limit,
        ServiceUseError::Profile(ProfileError::Conflict | ProfileError::Stale) => {
            ModelErrorKind::ConfigChanged
        }
        ServiceUseError::Auth(AuthError::Invalid)
        | ServiceUseError::Profile(ProfileError::InvalidPolicy | ProfileError::InvalidDocument)
        | ServiceUseError::Broker(BrokerError::InvalidPolicy) => ModelErrorKind::Configuration,
        _ => ModelErrorKind::Authentication,
    }
}

fn io_kind(kind: io::ErrorKind) -> ModelErrorKind {
    match kind {
        io::ErrorKind::Interrupted => ModelErrorKind::Cancelled,
        io::ErrorKind::TimedOut => ModelErrorKind::Deadline,
        io::ErrorKind::PermissionDenied => ModelErrorKind::Authentication,
        _ => ModelErrorKind::Transport,
    }
}

fn embedding_kind(error: EmbeddingError) -> ModelErrorKind {
    use graphit_ai::context::ContextError;
    use graphit_http::client::NetworkError;
    match error {
        EmbeddingError::Context(ContextError::Cancelled)
        | EmbeddingError::Network(NetworkError::Cancelled) => ModelErrorKind::Cancelled,
        EmbeddingError::Context(ContextError::Deadline)
        | EmbeddingError::Network(NetworkError::Deadline) => ModelErrorKind::Deadline,
        EmbeddingError::Network(_) => ModelErrorKind::Transport,
        EmbeddingError::Credential => ModelErrorKind::Authentication,
        EmbeddingError::Status(status) if matches!(status.as_u16(), 401 | 403) => {
            ModelErrorKind::Authentication
        }
        EmbeddingError::Status(_) => ModelErrorKind::Transport,
        EmbeddingError::Limit | EmbeddingError::Allocation => ModelErrorKind::Limit,
        EmbeddingError::InvalidPolicy | EmbeddingError::InvalidRequest => {
            ModelErrorKind::Configuration
        }
        EmbeddingError::Codec | EmbeddingError::Shape | EmbeddingError::NonFinite => {
            ModelErrorKind::Output
        }
        EmbeddingError::SpaceChanged => ModelErrorKind::ConfigChanged,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_interruption_preserves_consumer_io_and_cause() {
        use graphit_auth::profile::ProfileError;
        for (profile, kind, io_kind) in [
            (
                ProfileError::Cancelled,
                ModelErrorKind::Cancelled,
                io::ErrorKind::Interrupted,
            ),
            (
                ProfileError::Deadline,
                ModelErrorKind::Deadline,
                io::ErrorKind::TimedOut,
            ),
            (
                ProfileError::Conflict,
                ModelErrorKind::ConfigChanged,
                io::ErrorKind::InvalidData,
            ),
            (
                ProfileError::Stale,
                ModelErrorKind::ConfigChanged,
                io::ErrorKind::InvalidData,
            ),
        ] {
            let error = EmbeddingServiceError::Service(ServiceUseError::Profile(profile));
            assert_eq!(error.kind(), kind);
            let error = error.into_io();
            assert_eq!(error.kind(), io_kind);
            assert!(matches!(
                error.get_ref().and_then(|source| source.downcast_ref::<EmbeddingServiceError>()),
                Some(EmbeddingServiceError::Service(ServiceUseError::Profile(actual))) if *actual == profile
            ));
        }
        for cause in [
            ServiceUseError::WrongMode,
            ServiceUseError::Auth(graphit_auth::AuthError::Denied),
        ] {
            assert_eq!(
                EmbeddingServiceError::Service(cause).into_io().kind(),
                io::ErrorKind::PermissionDenied
            );
        }
    }

    #[test]
    fn service_transport_and_configuration_failures_are_not_authentication_denials() {
        for (cause, expected) in [
            (
                ServiceUseError::Broker(BrokerError::Connection),
                ModelErrorKind::Transport,
            ),
            (
                ServiceUseError::Broker(BrokerError::Busy),
                ModelErrorKind::Busy,
            ),
            (
                ServiceUseError::Broker(BrokerError::Limit),
                ModelErrorKind::Limit,
            ),
            (
                ServiceUseError::Broker(BrokerError::InvalidMetadata),
                ModelErrorKind::Output,
            ),
            (
                ServiceUseError::Broker(BrokerError::InvalidDocument),
                ModelErrorKind::Output,
            ),
            (
                ServiceUseError::Broker(BrokerError::InvalidKeys),
                ModelErrorKind::Output,
            ),
            (
                ServiceUseError::Broker(BrokerError::InvalidToken),
                ModelErrorKind::Authentication,
            ),
            (
                ServiceUseError::Auth(graphit_auth::AuthError::Unavailable),
                ModelErrorKind::Transport,
            ),
            (
                ServiceUseError::Profile(graphit_auth::profile::ProfileError::InvalidDocument),
                ModelErrorKind::Configuration,
            ),
            (
                ServiceUseError::Auth(graphit_auth::AuthError::Denied),
                ModelErrorKind::Authentication,
            ),
        ] {
            assert_eq!(service_kind(&cause), expected);
        }
    }

    fn metadata() -> EmbeddingMetadata {
        EmbeddingMetadata::remote(
            [73; 32],
            2,
            "observed-model".into(),
            "observed-revision".into(),
        )
        .unwrap()
    }

    #[test]
    fn output_preserves_vectors_and_only_observed_local_generation() {
        let metadata = metadata();
        let vectors = vec![vec![0.25, -0.75], vec![1., 0.]];
        let local = output(&metadata, 2, vectors.clone(), Some(7)).unwrap();
        assert_eq!(local.vectors, vectors);
        assert_eq!(local.metadata.local_generation, Some(7));
        let remote = output(&local.metadata, 2, vectors.clone(), None).unwrap();
        assert_eq!(remote.vectors, vectors);
        assert_eq!(remote.metadata.local_generation, None);
        assert_eq!(remote.metadata.vector_id, metadata.vector_id);
        assert_eq!(remote.metadata.model, metadata.model);
        assert_eq!(remote.metadata.revision, metadata.revision);
    }

    #[test]
    fn incompatible_width_count_and_nonfinite_values_are_errors() {
        let metadata = metadata();
        for vectors in [
            vec![],
            vec![vec![1.]],
            vec![vec![f32::NAN, 0.]],
            vec![vec![0., f32::INFINITY]],
        ] {
            assert!(matches!(
                output(&metadata, 1, vectors, None),
                Err(EmbeddingServiceError::Output)
            ));
        }
        assert!(EmbeddingMetadata::remote([1; 32], 0, "model".into(), "revision".into()).is_err());
        assert!(EmbeddingMetadata::remote([1; 32], 2, "model".into(), "".into()).is_err());
    }

    #[test]
    fn code_roles_select_provider_query_or_document_without_prefixing_text() {
        assert_eq!(embedding_input(EmbedInput::Query), EmbeddingInput::Query);
        assert_eq!(
            embedding_input(EmbedInput::CodeQuery),
            EmbeddingInput::Query
        );
        assert_eq!(
            embedding_input(EmbedInput::Document),
            EmbeddingInput::Document
        );
        assert_eq!(
            embedding_input(EmbedInput::CodeDocument),
            EmbeddingInput::Document
        );
    }
}
