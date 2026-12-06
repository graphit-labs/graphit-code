//! Portable identity of a configured remote embedding space.
//!
//! A declared deployment/model revision and query/document recipe identify the
//! vectors. Credentials, endpoint location, devices and service rollout revisions
//! do not. An incompatible change therefore follows ordinary reindexing. A Broker
//! computes the same identity with this formula and publishes it as `space_id`.
use crate::embedding_service::{EmbeddingMetadata, EmbeddingServiceError};
use graphit_auth::{broker::BrokerEmbeddingService, profile::DirectProtocol};
use sha2::{Digest, Sha256};

/// The Broker's `space_id` is the lowercase hex of `remote("graphit-embeddings-v1", …)`
/// over its model, model revision, recipe and dimensions; it is used as the vector id.
pub(crate) fn broker(
    service: &BrokerEmbeddingService,
) -> Result<EmbeddingMetadata, EmbeddingServiceError> {
    let mut vector_id = [0; 32];
    hex::decode_to_slice(&service.space_id, &mut vector_id)
        .map_err(|_| EmbeddingServiceError::Metadata)?;
    EmbeddingMetadata::remote(
        vector_id,
        u64::from(service.dimensions),
        service.model.clone(),
        service.space_id.clone(),
    )
}

pub(crate) fn direct(
    protocol: DirectProtocol,
    model: &str,
    model_revision: &str,
    recipe: &str,
    dimensions: u32,
) -> Result<EmbeddingMetadata, EmbeddingServiceError> {
    let protocol = match protocol {
        DirectProtocol::OpenAi => "openai",
        DirectProtocol::OpenAiCompatible => "openai-compatible",
        DirectProtocol::Cohere => "cohere",
        DirectProtocol::CohereV2 => "cohere-v2",
        DirectProtocol::Voyage => "voyage",
        DirectProtocol::VoyageV1 => "voyage-v1",
        DirectProtocol::GoogleGemini1 => "google-gemini-1",
        DirectProtocol::GoogleGemini2 => "google-gemini-2",
        DirectProtocol::Jina => "jina",
        DirectProtocol::JinaV1 => "jina-v1",
    };
    remote(protocol, model, model_revision, recipe, dimensions)
}

fn remote(
    protocol: &str,
    model: &str,
    model_revision: &str,
    recipe: &str,
    dimensions: u32,
) -> Result<EmbeddingMetadata, EmbeddingServiceError> {
    for value in [model, model_revision, recipe] {
        if value.is_empty() || value.trim() != value || value.chars().any(char::is_control) {
            return Err(EmbeddingServiceError::Metadata);
        }
    }
    let mut hash = Sha256::new();
    hash.update(b"graphit.embedding.vector-space.v1\0");
    for value in [protocol, model, model_revision, recipe] {
        hash.update((value.len() as u64).to_le_bytes());
        hash.update(value.as_bytes());
    }
    hash.update(dimensions.to_le_bytes());
    EmbeddingMetadata::remote(
        hash.finalize().into(),
        u64::from(dimensions),
        model.to_owned(),
        model_revision.to_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pinned with the Broker: the same inputs give the same `space_id`.
    const GOLDEN_SPACE: &str = "9764a330bf9106bd5ac7911874dad4430bd01fbdc24914a76757ff61bf9abae3";

    fn service() -> BrokerEmbeddingService {
        BrokerEmbeddingService {
            endpoint: "https://broker.invalid/v1/embeddings".into(),
            model: "embeddinggemma-2".into(),
            space_id: GOLDEN_SPACE.into(),
            dimensions: 768,
            max_batch: 16,
            max_input_bytes: 8192,
            max_input_tokens: Some(2048),
        }
    }

    #[test]
    fn space_id_golden_matches_the_vector_space_formula() {
        let formula = remote(
            "graphit-embeddings-v1",
            "embeddinggemma-2",
            "r1",
            "gemma-retrieval",
            768,
        )
        .unwrap();
        assert_eq!(hex::encode(formula.vector_id), GOLDEN_SPACE);
        // Vectors indexed before `space_id` existed keep their identity.
        let broker = broker(&service()).unwrap();
        assert_eq!(broker.vector_id, formula.vector_id);
        assert_eq!(broker.dimensions, 768);
        assert_eq!(broker.model, "embeddinggemma-2");
        assert!(broker.local_generation.is_none());
    }

    #[test]
    fn location_and_batching_do_not_change_the_vector_space() {
        let original = broker(&service()).unwrap();
        let mut moved = service();
        moved.endpoint = "https://another.invalid/v1/embeddings".into();
        moved.max_batch = 2;
        moved.max_input_bytes = 4096;
        assert!(broker(&moved).unwrap() == original);
        let mut other = service();
        other.space_id = "0".repeat(64);
        assert_ne!(broker(&other).unwrap().vector_id, original.vector_id);
        other.space_id = "not-hex".into();
        assert!(broker(&other).is_err());
    }

    #[test]
    fn incompatible_remote_spaces_never_share_an_identity() {
        let expected = direct(DirectProtocol::OpenAi, "model", "r1", "recipe", 768)
            .unwrap()
            .vector_id;
        for (model, revision, recipe, dimensions) in [
            ("model-other", "r1", "recipe", 768),
            ("model", "r2", "recipe", 768),
            ("model", "r1", "recipe-other", 768),
            ("model", "r1", "recipe", 769),
        ] {
            let changed = direct(DirectProtocol::OpenAi, model, revision, recipe, dimensions);
            assert_ne!(changed.unwrap().vector_id, expected);
        }
    }

    #[test]
    fn direct_requires_a_real_declared_revision_recipe_and_positive_dimensions() {
        assert!(direct(DirectProtocol::OpenAi, "model", "", "recipe", 768).is_err());
        assert!(direct(DirectProtocol::OpenAi, "model", "r1", "", 768).is_err());
        assert!(direct(DirectProtocol::OpenAi, "model", "r1", "recipe", 0).is_err());
    }
}
