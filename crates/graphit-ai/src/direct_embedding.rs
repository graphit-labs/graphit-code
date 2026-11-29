//! Direct text embeddings using the caller's selected Auth service and HTTP pool.
use crate::{
    context::InferenceContext,
    embedding::{EmbeddingError, EmbeddingInput, EmbeddingLimits, GuardedEmbeddingError},
    google_embedding::{GoogleEmbeddings, GoogleEndpoints, GoogleFamily},
    http_embedding::{EmbeddingApi, HttpEmbeddings},
};
use graphit_auth::{
    Service, ServiceBinding, ServicePurpose, ServiceUseError, profile::DirectProtocol,
};
use graphit_core::file_io::SnapshotContext;
use graphit_http::client::{BoundedClient, NetworkEffect};
use std::{fmt, io};

pub enum DirectEmbeddingError {
    UnsupportedBinding,
    Context(io::Error),
    Service {
        source: ServiceUseError,
        effect: NetworkEffect,
    },
    Embedding {
        source: EmbeddingError,
        effect: NetworkEffect,
    },
}
impl DirectEmbeddingError {
    pub fn effect(&self) -> NetworkEffect {
        match self {
            Self::UnsupportedBinding | Self::Context(_) => NetworkEffect::NotSent,
            Self::Service { effect, .. } | Self::Embedding { effect, .. } => *effect,
        }
    }
}
impl fmt::Debug for DirectEmbeddingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self {
            Self::UnsupportedBinding => "UnsupportedBinding",
            Self::Context(_) => "Context",
            Self::Service { .. } => "Service",
            Self::Embedding { .. } => "Embedding",
        };
        f.debug_struct(kind)
            .field("effect", &self.effect())
            .finish_non_exhaustive()
    }
}
impl fmt::Display for DirectEmbeddingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("direct embedding failed")
    }
}
impl std::error::Error for DirectEmbeddingError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::UnsupportedBinding => None,
            Self::Context(source) => Some(source),
            Self::Service { source, .. } => Some(source),
            Self::Embedding { source, .. } => Some(source),
        }
    }
}
impl From<GuardedEmbeddingError<ServiceUseError>> for DirectEmbeddingError {
    fn from(error: GuardedEmbeddingError<ServiceUseError>) -> Self {
        match error {
            GuardedEmbeddingError::Embedding { source, effect, .. } => {
                Self::Embedding { source, effect }
            }
            GuardedEmbeddingError::Admission { source, effect } => Self::Service { source, effect },
        }
    }
}
fn not_sent_service(source: ServiceUseError) -> DirectEmbeddingError {
    DirectEmbeddingError::Service {
        source,
        effect: NetworkEffect::NotSent,
    }
}
fn not_sent_embedding(source: EmbeddingError) -> DirectEmbeddingError {
    DirectEmbeddingError::Embedding {
        source,
        effect: NetworkEffect::NotSent,
    }
}

/// Selection and authentication stay with Auth; cancellation and deadline come from `original`.
pub async fn embed(
    service: &Service,
    original: &SnapshotContext,
    texts: &[&str],
    input: EmbeddingInput,
    client: &BoundedClient,
    limits: EmbeddingLimits,
) -> Result<Vec<Vec<f32>>, DirectEmbeddingError> {
    let ServiceBinding::Direct {
        purpose: ServicePurpose::Embedding,
        protocol,
        endpoint,
        model,
        dimensions,
        request_dimensions,
        batch_endpoint,
        ..
    } = service.binding()
    else {
        return Err(DirectEmbeddingError::UnsupportedBinding);
    };
    let protocol = *protocol;
    if *dimensions == 0
        || !matches!(
            protocol,
            DirectProtocol::Cohere
                | DirectProtocol::Voyage
                | DirectProtocol::OpenAi
                | DirectProtocol::OpenAiCompatible
                | DirectProtocol::GoogleGemini1
                | DirectProtocol::GoogleGemini2
        )
    {
        return Err(DirectEmbeddingError::UnsupportedBinding);
    }
    let dimensions =
        usize::try_from(*dimensions).map_err(|_| not_sent_embedding(EmbeddingError::Limit))?;
    let deadline = original
        .required_deadline()
        .map_err(DirectEmbeddingError::Context)?;
    let context = InferenceContext::new(original.cancellation(), deadline);
    if texts.is_empty() {
        limits
            .validate_input(texts, dimensions, context)
            .map_err(not_sent_embedding)?;
        context
            .check()
            .map_err(|error| not_sent_embedding(error.into()))?;
        service.check().map_err(not_sent_service)?;
        return Ok(Vec::new());
    }
    let key = service
        .credential()
        .ok_or_else(|| not_sent_service(ServiceUseError::LoginRequired))?;
    let headers = crate::embedding::credential_headers(
        key,
        matches!(
            protocol,
            DirectProtocol::GoogleGemini1 | DirectProtocol::GoogleGemini2
        ),
        limits,
    )
    .map_err(not_sent_embedding)?;
    let mut gate = || service.check();
    let result = match protocol {
        DirectProtocol::Cohere
        | DirectProtocol::Voyage
        | DirectProtocol::OpenAi
        | DirectProtocol::OpenAiCompatible => {
            let api = match protocol {
                DirectProtocol::Cohere => EmbeddingApi::Cohere,
                DirectProtocol::Voyage => EmbeddingApi::Voyage,
                _ => {
                    let request_dimensions = request_dimensions
                        .map(usize::try_from)
                        .transpose()
                        .map_err(|_| not_sent_embedding(EmbeddingError::Limit))?;
                    if let Some(width) = request_dimensions {
                        let native = match (protocol, model.as_str()) {
                            (DirectProtocol::OpenAi, "text-embedding-3-small") => 1536,
                            (DirectProtocol::OpenAi, "text-embedding-3-large") => 3072,
                            _ => return Err(not_sent_embedding(EmbeddingError::InvalidRequest)),
                        };
                        if width == 0 || width >= native || width != dimensions {
                            return Err(not_sent_embedding(EmbeddingError::InvalidRequest));
                        }
                    }
                    EmbeddingApi::OpenAi { request_dimensions }
                }
            };
            HttpEmbeddings::new(api, client, endpoint, model, dimensions, limits)
                .map_err(not_sent_embedding)?
                .embed_guarded(texts, input, &headers, context, &mut gate)
                .await
        }
        DirectProtocol::GoogleGemini1 | DirectProtocol::GoogleGemini2 => {
            let family = if protocol == DirectProtocol::GoogleGemini1 {
                GoogleFamily::Gemini1
            } else {
                GoogleFamily::Gemini2
            };
            let batch_endpoint = batch_endpoint
                .as_deref()
                .ok_or(DirectEmbeddingError::UnsupportedBinding)?;
            GoogleEmbeddings::new(
                client,
                GoogleEndpoints {
                    single: endpoint,
                    batch: batch_endpoint,
                },
                model,
                dimensions,
                Some(dimensions),
                family,
                limits,
            )
            .map_err(not_sent_embedding)?
            .embed_guarded(texts, input, &headers, context, &mut gate)
            .await
        }
        _ => return Err(DirectEmbeddingError::UnsupportedBinding),
    };
    let effect = result
        .as_ref()
        .map_or_else(|error| error.effect(), |_| NetworkEffect::MayHaveApplied);
    context
        .check()
        .map_err(|error| DirectEmbeddingError::Embedding {
            source: error.into(),
            effect,
        })?;
    result.map(|batch| batch.into_vectors()).map_err(Into::into)
}
