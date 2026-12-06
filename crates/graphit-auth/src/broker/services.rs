//! Discovered AI configuration is data, never authentication or PROJECT authority.
use super::BrokerError;
use serde::Deserialize;
use serde_json::Value;
use std::num::{NonZeroU32, NonZeroUsize};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BrokerEmbeddingService {
    pub endpoint: String,
    pub model: String,
    /// The vector space identity: 64 lowercase hex digits of a SHA-256.
    pub space_id: String,
    pub dimensions: u32,
    pub max_batch: usize,
    /// The most input bytes in one request.
    pub max_input_bytes: usize,
    /// The model's input window in tokens, the provider's query/document prefix
    /// included; `None` when the Broker does not report it.
    pub max_input_tokens: Option<usize>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BrokerRerankService {
    pub endpoint: String,
    pub model: String,
    pub max_documents: usize,
}

#[derive(Deserialize)]
struct EmbeddingsWire {
    model: String,
    space_id: String,
    dimensions: NonZeroU32,
    max_batch: NonZeroUsize,
    max_input_bytes: NonZeroUsize,
    #[serde(default)]
    max_input_tokens: Option<NonZeroUsize>,
}

#[derive(Deserialize)]
struct RerankWire {
    model: String,
    max_documents: NonZeroUsize,
}

#[derive(Default)]
pub(super) struct BrokerServices {
    storage: bool,
    embedding: Option<Value>,
    rerank: Option<Value>,
}

impl BrokerServices {
    // The caller already bounded the discovery JSON. Retain observations without
    // resolving an unused AI service during login or an unrelated search.
    pub(super) fn read(services: &Value) -> Result<Self, BrokerError> {
        let services = services.as_object().ok_or(BrokerError::InvalidMetadata)?;
        Ok(Self {
            storage: services
                .get("storage")
                .and_then(Value::as_bool)
                .ok_or(BrokerError::InvalidMetadata)?,
            embedding: services.get("embeddings").cloned(),
            rerank: services.get("rerank").cloned(),
        })
    }

    pub(super) fn storage(&self) -> bool {
        self.storage
    }

    // Each getter parses only the explicitly selected service. Its caller uses
    // the existing trusted-origin URL validator; descriptors are not authority.
    pub(super) fn embedding(
        &self,
        endpoint: impl FnOnce(&str) -> Result<String, BrokerError>,
    ) -> Result<Option<BrokerEmbeddingService>, BrokerError> {
        let Some(value) = &self.embedding else {
            return Ok(None);
        };
        let wire = EmbeddingsWire::deserialize(value).map_err(|_| BrokerError::InvalidMetadata)?;
        if !text(&wire.model)
            || wire.space_id.len() != 64
            || !wire
                .space_id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(BrokerError::InvalidMetadata);
        }
        Ok(Some(BrokerEmbeddingService {
            endpoint: endpoint("/v1/embeddings")?,
            model: wire.model,
            space_id: wire.space_id,
            dimensions: wire.dimensions.get(),
            max_batch: wire.max_batch.get(),
            max_input_bytes: wire.max_input_bytes.get(),
            max_input_tokens: wire.max_input_tokens.map(NonZeroUsize::get),
        }))
    }

    pub(super) fn rerank(
        &self,
        endpoint: impl FnOnce(&str) -> Result<String, BrokerError>,
    ) -> Result<Option<BrokerRerankService>, BrokerError> {
        let Some(value) = &self.rerank else {
            return Ok(None);
        };
        let wire = RerankWire::deserialize(value).map_err(|_| BrokerError::InvalidMetadata)?;
        if !text(&wire.model) {
            return Err(BrokerError::InvalidMetadata);
        }
        Ok(Some(BrokerRerankService {
            endpoint: endpoint("/v1/rerank")?,
            model: wire.model,
            max_documents: wire.max_documents.get(),
        }))
    }
}

fn text(value: &str) -> bool {
    !value.is_empty() && value.trim() == value && !value.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SPACE: &str = "9764a330bf9106bd5ac7911874dad4430bd01fbdc24914a76757ff61bf9abae3";

    /// The `services` object of the contract's golden discovery document.
    fn services() -> Value {
        json!({
            "storage": true,
            "embeddings": {"model":"embeddinggemma-2", "space_id":SPACE, "dimensions":768,
                "max_batch":64, "max_input_bytes":8192, "max_input_tokens":2048},
            "rerank": {"model":"reranker", "max_documents":100}
        })
    }

    fn parse(services: &Value) -> Result<Option<BrokerEmbeddingService>, BrokerError> {
        BrokerServices::read(services)?.embedding(endpoint)
    }

    fn endpoint(path: &str) -> Result<String, BrokerError> {
        Ok(format!("https://broker.invalid{path}"))
    }

    #[test]
    fn golden_services_resolve_fixed_routes_and_the_space_identity() {
        let parsed = BrokerServices::read(&services()).unwrap();
        assert!(parsed.storage());
        assert_eq!(
            parsed.embedding(endpoint).unwrap().unwrap(),
            BrokerEmbeddingService {
                endpoint: "https://broker.invalid/v1/embeddings".into(),
                model: "embeddinggemma-2".into(),
                space_id: SPACE.into(),
                dimensions: 768,
                max_batch: 64,
                max_input_bytes: 8192,
                max_input_tokens: Some(2048),
            }
        );
        assert_eq!(
            parsed.rerank(endpoint).unwrap().unwrap(),
            BrokerRerankService {
                endpoint: "https://broker.invalid/v1/rerank".into(),
                model: "reranker".into(),
                max_documents: 100,
            }
        );
    }

    #[test]
    fn storage_is_a_required_boolean() {
        let disabled = BrokerServices::read(&json!({"storage":false})).unwrap();
        assert!(!disabled.storage());
        for invalid in [json!({}), json!({"storage":"true"}), Value::Null] {
            assert!(BrokerServices::read(&invalid).is_err());
        }
    }

    #[test]
    fn absent_services_are_not_an_inferred_local_service() {
        let services = BrokerServices::read(&json!({"storage":false})).unwrap();
        assert!(services.embedding(endpoint).unwrap().is_none());
        assert!(services.rerank(endpoint).unwrap().is_none());
    }

    #[test]
    fn rejects_incomplete_identity_and_nonpositive_capabilities() {
        for field in [
            "model",
            "space_id",
            "dimensions",
            "max_batch",
            "max_input_bytes",
        ] {
            let mut value = services();
            value["embeddings"].as_object_mut().unwrap().remove(field);
            assert!(parse(&value).is_err(), "missing {field}");
        }
        for field in [
            "dimensions",
            "max_batch",
            "max_input_bytes",
            "max_input_tokens",
        ] {
            let mut value = services();
            value["embeddings"][field] = json!(0);
            assert!(parse(&value).is_err(), "zero {field}");
        }
        for space in [
            "",
            "ABCD",
            &SPACE.to_uppercase(),
            &SPACE[1..],
            &format!("{SPACE}0"),
        ] {
            let mut value = services();
            value["embeddings"]["space_id"] = json!(space);
            assert!(parse(&value).is_err(), "space {space}");
        }
        let mut value = services();
        value["embeddings"]["model"] = json!(" padded");
        assert!(parse(&value).is_err());
        assert!(matches!(
            BrokerServices::read(&services())
                .unwrap()
                .embedding(|_| Err(BrokerError::Cancelled)),
            Err(BrokerError::Cancelled)
        ));
    }

    #[test]
    fn the_token_window_is_optional() {
        let mut value = services();
        value["embeddings"]
            .as_object_mut()
            .unwrap()
            .remove("max_input_tokens");
        assert_eq!(parse(&value).unwrap().unwrap().max_input_tokens, None);
        value["embeddings"]["max_input_tokens"] = json!("2048");
        assert!(parse(&value).is_err());
    }

    #[test]
    fn an_unused_reranker_cannot_block_embedding_or_resolve_its_endpoint() {
        let mut value = services();
        value["rerank"] = json!({"model":"reranker"});
        let services = BrokerServices::read(&value).unwrap();
        let mut endpoints = Vec::new();
        let embedding = services
            .embedding(|path| {
                endpoints.push(path.to_owned());
                endpoint(path)
            })
            .unwrap()
            .unwrap();
        assert_eq!(embedding.dimensions, 768);
        assert_eq!(endpoints, ["/v1/embeddings"]);
        assert!(services.rerank(endpoint).is_err());
    }
}
