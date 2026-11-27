//! Graphit embeddings v1 through the existing guarded HTTP and vector decoder.
use crate::{
    context::{InferenceContext, encode_json},
    embedding::{
        EmbeddingBatch, EmbeddingCall, EmbeddingError, EmbeddingInput, EmbeddingLimits,
        EmbeddingWire, GuardedEmbeddingError,
    },
    embedding_wire::{self, Decoded, Format},
};
use graphit_auth::broker::BrokerEmbeddingService;
use graphit_http::client::BoundedClient;
use http::HeaderMap;
use secrecy::zeroize::Zeroizing;
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, DeserializeSeed, IgnoredAny, SeqAccess, Visitor},
};
use serde_json::value::RawValue;
use std::{borrow::Cow, collections::BTreeMap, fmt};

/// The descriptor is checked configuration data; the caller must independently
/// retain and recheck its real Auth lease through `embed_guarded`'s gate.
pub struct GraphitEmbeddings<'a> {
    client: &'a BoundedClient,
    service: &'a BrokerEmbeddingService,
    limits: EmbeddingLimits,
    width: usize,
}
impl<'a> GraphitEmbeddings<'a> {
    pub fn new(
        client: &'a BoundedClient,
        service: &'a BrokerEmbeddingService,
        limits: EmbeddingLimits,
    ) -> Result<Self, EmbeddingError> {
        let width = usize::try_from(service.dimensions).map_err(|_| EmbeddingError::Limit)?;
        if width == 0
            || service.max_batch == 0
            || service.max_input_bytes == 0
            || [
                &service.endpoint,
                &service.identity.model,
                &service.identity.model_revision,
                &service.identity.recipe,
                &service.identity.service_revision,
            ]
            .iter()
            .any(|s| s.trim().is_empty())
        {
            return Err(EmbeddingError::InvalidRequest);
        }
        if width > limits.max_dimensions
            || [
                &service.endpoint,
                &service.identity.model,
                &service.identity.model_revision,
                &service.identity.recipe,
                &service.identity.service_revision,
            ]
            .iter()
            .any(|s| s.len() > limits.request_json_bytes)
        {
            return Err(EmbeddingError::Limit);
        }
        Ok(Self {
            client,
            service,
            limits,
            width,
        })
    }

    pub async fn embed_guarded<G, E>(
        &self,
        texts: &[&str],
        input: EmbeddingInput,
        headers: &HeaderMap,
        context: InferenceContext<'_>,
        gate: &mut G,
    ) -> Result<EmbeddingBatch<'a>, GuardedEmbeddingError<E>>
    where
        G: FnMut() -> Result<(), E>,
    {
        EmbeddingCall {
            client: self.client,
            model: &self.service.identity.model,
            dimensions: self.width,
            limits: self.limits,
        }
        .run(
            &Wire {
                graphit: self,
                input,
            },
            texts,
            headers,
            context,
            gate,
        )
        .await
    }

    fn batch_end(
        &self,
        texts: &[&str],
        start: usize,
        context: InferenceContext<'_>,
    ) -> Result<usize, EmbeddingError> {
        let count = self.limits.max_batch.min(self.service.max_batch);
        let mut bytes = 0usize;
        let mut end = start;
        while end < texts.len() && end - start < count {
            context.check()?;
            let next = bytes
                .checked_add(texts[end].len())
                .ok_or(EmbeddingError::Limit)?;
            if next > self.service.max_input_bytes {
                break;
            }
            bytes = next;
            end += 1;
        }
        if end == start {
            return Err(EmbeddingError::Limit);
        }
        Ok(end)
    }
    fn encode(
        &self,
        input: &[&str],
        input_type: EmbeddingInput,
        context: InferenceContext<'_>,
    ) -> Result<Zeroizing<Vec<u8>>, EmbeddingError> {
        Ok(encode_json(
            &Request { input, input_type },
            self.limits.request_json_bytes,
            context,
        )?)
    }
}

struct Wire<'w, 'a> {
    graphit: &'w GraphitEmbeddings<'a>,
    input: EmbeddingInput,
}
impl EmbeddingWire for Wire<'_, '_> {
    fn batch_end(
        &self,
        texts: &[&str],
        start: usize,
        context: InferenceContext<'_>,
    ) -> Result<usize, EmbeddingError> {
        self.graphit.batch_end(texts, start, context)
    }
    fn encode(
        &self,
        texts: &[&str],
        context: InferenceContext<'_>,
    ) -> Result<Zeroizing<Vec<u8>>, EmbeddingError> {
        self.graphit.encode(texts, self.input, context)
    }
    fn endpoint(&self, _count: usize) -> &str {
        &self.graphit.service.endpoint
    }
    fn decode(
        &self,
        body: &[u8],
        headers: &HeaderMap,
        count: usize,
        context: InferenceContext<'_>,
    ) -> Result<Decoded, EmbeddingError> {
        decode_response(
            body,
            headers,
            self.graphit.service,
            count,
            self.graphit.width,
            context,
        )
    }
}

#[derive(Serialize)]
struct Request<'a> {
    input: &'a [&'a str],
    input_type: EmbeddingInput,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResponseIdentity<'a> {
    #[serde(borrow)]
    revision: Cow<'a, str>,
    #[serde(borrow)]
    model: Cow<'a, str>,
    #[serde(borrow)]
    model_revision: Cow<'a, str>,
    #[serde(borrow)]
    recipe: Cow<'a, str>,
    dimensions: u32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Response<'a> {
    #[serde(borrow)]
    object: Cow<'a, str>,
    #[serde(borrow)]
    data: &'a RawValue,
    #[serde(borrow)]
    graphit: ResponseIdentity<'a>,
    #[serde(default, borrow, deserialize_with = "present_raw")]
    usage: Option<&'a RawValue>,
}
fn present_raw<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<&'de RawValue>, D::Error> {
    <&RawValue>::deserialize(deserializer).map(Some)
}
fn exact_header(headers: &HeaderMap, name: &'static str, expected: &str) -> bool {
    let mut values = headers.get_all(name).iter();
    matches!((values.next(), values.next()), (Some(value), None) if value.as_bytes() == expected.as_bytes())
}
fn valid_usage(raw: &RawValue) -> bool {
    type Object = BTreeMap<String, IgnoredAny>;
    serde_json::from_str::<Object>(raw.get()).is_ok()
        || serde_json::from_str::<Vec<Object>>(raw.get()).is_ok()
}
fn decode_response(
    body: &[u8],
    headers: &HeaderMap,
    service: &BrokerEmbeddingService,
    count: usize,
    width: usize,
    context: InferenceContext<'_>,
) -> Result<Decoded, EmbeddingError> {
    context.check()?;
    let response = serde_json::from_slice::<Response<'_>>(body);
    context.check()?;
    let response = response.map_err(|_| EmbeddingError::Codec)?;
    let identity = &service.identity;
    if response.object != "list"
        || response.graphit.revision.as_ref() != identity.service_revision
        || response.graphit.model.as_ref() != identity.model
        || response.graphit.model_revision.as_ref() != identity.model_revision
        || response.graphit.recipe.as_ref() != identity.recipe
        || response.graphit.dimensions != service.dimensions
        || !exact_header(
            headers,
            "x-graphit-embedding-revision",
            &identity.service_revision,
        )
        || !exact_header(
            headers,
            "x-graphit-embedding-dimensions",
            &service.dimensions.to_string(),
        )
        || response.usage.is_some_and(|raw| !valid_usage(raw))
    {
        return Err(EmbeddingError::Shape);
    }
    // Validate the protocol discriminator with bounded Serde iteration. The
    // existing indexed decoder still owns indices, vectors, finite values and EOF.
    let mut data = serde_json::Deserializer::from_str(response.data.get());
    let objects = ObjectRows { count, context }.deserialize(&mut data);
    context.check()?;
    objects.map_err(|_| EmbeddingError::Shape)?;
    data.end().map_err(|_| EmbeddingError::Codec)?;
    context.check()?;
    embedding_wire::decode(body, count, width, Format::Indexed, context)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ObjectRow<'a> {
    #[serde(borrow)]
    object: Cow<'a, str>,
    index: usize,
    #[serde(borrow)]
    embedding: &'a RawValue,
}
struct ObjectRows<'a> {
    count: usize,
    context: InferenceContext<'a>,
}
impl<'de> DeserializeSeed<'de> for ObjectRows<'_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_seq(self)
    }
}
impl<'de> Visitor<'de> for ObjectRows<'_> {
    type Value = ();
    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("bounded Graphit embedding objects")
    }
    fn visit_seq<S: SeqAccess<'de>>(self, mut rows: S) -> Result<(), S::Error> {
        let mut count = 0usize;
        while let Some(row) = rows.next_element::<ObjectRow<'_>>()? {
            self.context
                .check()
                .map_err(|_| de::Error::custom("embedding operation ended"))?;
            if count >= self.count || row.object != "embedding" || row.index >= self.count {
                return Err(de::Error::custom("Graphit embedding object shape"));
            }
            let _vector = row.embedding;
            count += 1;
        }
        if count != self.count {
            return Err(de::Error::custom("Graphit embedding object count"));
        }
        Ok(())
    }
}

#[cfg(test)]
use crate::rerank_http as http_fixture;

#[cfg(test)]
mod tests {
    use super::*;
    use graphit_auth::broker::BrokerModelIdentity;
    use graphit_core::file_lock::Cancellation;
    use graphit_http::client::{ClientPolicy, Limits, NetworkEffect};
    use serde_json::{Value, json};
    use std::time::{Duration, Instant};

    fn service() -> BrokerEmbeddingService {
        BrokerEmbeddingService {
            endpoint: "http://127.0.0.1:9000/embedding".into(),
            identity: BrokerModelIdentity {
                model: "model".into(),
                model_revision: "upstream-r1".into(),
                recipe: "retrieval-v1".into(),
                service_revision: "service-v1".into(),
            },
            dimensions: 2,
            max_batch: 2,
            max_input_bytes: 5,
        }
    }
    fn body() -> Value {
        json!({"object":"list","data":[
        {"object":"embedding","index":1,"embedding":[0.3,0.4]},
        {"object":"embedding","index":0,"embedding":[0.1,0.2]}],
        "graphit":{"revision":"service-v1","model":"model","model_revision":"upstream-r1","recipe":"retrieval-v1","dimensions":2}})
    }
    fn headers() -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-graphit-embedding-revision",
            "service-v1".parse().unwrap(),
        );
        headers.insert("x-graphit-embedding-dimensions", "2".parse().unwrap());
        headers
    }
    fn context(cancel: &Cancellation) -> InferenceContext<'_> {
        InferenceContext::new(cancel, Instant::now() + Duration::from_secs(5))
    }
    fn decode(
        value: &Value,
        headers: &HeaderMap,
        context: InferenceContext<'_>,
    ) -> Result<Decoded, EmbeddingError> {
        decode_response(
            &serde_json::to_vec(value).unwrap(),
            headers,
            &service(),
            2,
            2,
            context,
        )
    }
    fn limits() -> EmbeddingLimits {
        EmbeddingLimits::new(16, 4096, 4, 64, 8, 8192, 8192).unwrap()
    }
    fn client(origin: &str) -> BoundedClient {
        BoundedClient::new(
            ClientPolicy {
                origin,
                allow_loopback_http: true,
                proxy: None,
                additional_roots: &[],
            },
            Limits {
                request_body_bytes: 8192,
                response_body_bytes: 8192,
                url_bytes: 2048,
                header_bytes: 4096,
                header_count: 32,
                max_in_flight: 1,
                max_idle_per_host: 1,
                idle_timeout: Duration::from_secs(1),
                max_certificates: 1,
                max_certificate_bytes: 4096,
            },
        )
        .unwrap()
    }
    fn response_headers() -> Vec<(String, String)> {
        vec![
            ("x-graphit-embedding-revision".into(), "service-v1".into()),
            ("x-graphit-embedding-dimensions".into(), "2".into()),
        ]
    }
    #[tokio::test]
    async fn actual_http_chunks_preserve_input_duplicates_order_and_observed_usage() {
        let mut first = body();
        first["usage"] = json!({"tokens":5});
        let peer = http_fixture::fixture_with_headers(
            vec![http_fixture::reply(first), http_fixture::reply(body())],
            vec![response_headers(), response_headers()],
        )
        .await;
        let client = client(&peer.origin);
        let mut service = service();
        service.endpoint = format!("{}/embedding", peer.origin);
        service.max_input_bytes = 100;
        let model = GraphitEmbeddings::new(&client, &service, limits()).unwrap();
        let cancel = Cancellation::default();
        let mut checks = 0;
        let output = model
            .embed_guarded(
                &["dup", "dup", "third", "last"],
                EmbeddingInput::Document,
                &HeaderMap::new(),
                context(&cancel),
                &mut || {
                    checks += 1;
                    Ok::<(), ()>(())
                },
            )
            .await
            .unwrap();
        assert_eq!(
            output.vectors(),
            &[
                vec![0.1, 0.2],
                vec![0.3, 0.4],
                vec![0.1, 0.2],
                vec![0.3, 0.4]
            ]
        );
        assert_eq!(output.usage().len(), 1);
        assert!(checks > 2);
        peer.observed.notified().await;
        let requests = peer.server.await.unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(
            requests[0].body,
            json!({"input":["dup","dup"],"input_type":"document"})
        );
        assert_eq!(
            requests[1].body,
            json!({"input":["third","last"],"input_type":"document"})
        );
        assert!(requests[0].head.starts_with("POST /embedding "));
    }
    #[tokio::test]
    async fn actual_http_metadata_change_retains_only_previously_confirmed_items() {
        let mut changed = body();
        changed["graphit"]["model_revision"] = json!("new-upstream");
        let peer = http_fixture::fixture_with_headers(
            vec![http_fixture::reply(body()), http_fixture::reply(changed)],
            vec![response_headers(), response_headers()],
        )
        .await;
        let client = client(&peer.origin);
        let mut service = service();
        service.endpoint = format!("{}/embedding", peer.origin);
        service.max_input_bytes = 100;
        let model = GraphitEmbeddings::new(&client, &service, limits()).unwrap();
        let cancel = Cancellation::default();
        let error = model
            .embed_guarded(
                &["one", "two", "three", "four"],
                EmbeddingInput::Query,
                &HeaderMap::new(),
                context(&cancel),
                &mut || Ok::<(), ()>(()),
            )
            .await
            .err()
            .unwrap();
        assert_eq!(error.effect(), NetworkEffect::MayHaveApplied);
        assert_eq!(
            error.completed(),
            &[(0, vec![0.1, 0.2]), (1, vec![0.3, 0.4])]
        );
        assert!(matches!(
            error,
            GuardedEmbeddingError::Embedding {
                source: EmbeddingError::Shape,
                ..
            }
        ));
        assert_eq!(peer.server.await.unwrap().len(), 2);
    }
    #[test]
    fn encoding_and_service_limits_preserve_utf8_without_openai_fields() {
        let client = client("http://127.0.0.1:9000");
        let service = service();
        let model = GraphitEmbeddings::new(&client, &service, limits()).unwrap();
        let cancel = Cancellation::default();
        let texts = ["é", "é", "aaa"];
        assert_eq!(model.batch_end(&texts, 0, context(&cancel)).unwrap(), 2);
        assert_eq!(model.batch_end(&texts, 2, context(&cancel)).unwrap(), 3);
        let body = model
            .encode(&texts[..2], EmbeddingInput::Query, context(&cancel))
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap(),
            json!({"input":["é","é"],"input_type":"query"})
        );
        assert!(model.batch_end(&["123456"], 0, context(&cancel)).is_err());
    }
    #[test]
    fn identity_order_and_usage_are_preserved_without_inventing_cache_usage() {
        let cancel = Cancellation::default();
        let plain = decode(&body(), &headers(), context(&cancel)).unwrap();
        assert_eq!(
            plain.entries,
            vec![(0, vec![0.1, 0.2]), (1, vec![0.3, 0.4])]
        );
        assert!(plain.failure.is_none() && plain.usage.is_none());
        let mut observed = body();
        observed["usage"] = json!([{"tokens":5},{"tokens":8}]);
        let usage = decode(&observed, &headers(), context(&cancel))
            .unwrap()
            .usage
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(usage.get()).unwrap(),
            observed["usage"]
        );
        observed["usage"] = Value::Null;
        assert!(decode(&observed, &headers(), context(&cancel)).is_err());
    }
    #[test]
    fn identity_headers_objects_and_eof_are_checked_before_vectors() {
        let cancel = Cancellation::default();
        for field in ["revision", "model", "model_revision", "recipe"] {
            let mut changed = body();
            changed["graphit"][field] = json!("changed");
            assert!(
                decode(&changed, &headers(), context(&cancel)).is_err(),
                "{field}"
            );
        }
        let mut changed = body();
        changed["graphit"]["dimensions"] = json!(3);
        assert!(decode(&changed, &headers(), context(&cancel)).is_err());
        let mut missing = headers();
        missing.remove("x-graphit-embedding-revision");
        assert!(decode(&body(), &missing, context(&cancel)).is_err());
        let mut duplicate = headers();
        duplicate.append("x-graphit-embedding-dimensions", "2".parse().unwrap());
        assert!(decode(&body(), &duplicate, context(&cancel)).is_err());
        let mut changed = body();
        changed["data"][0]["object"] = json!("other");
        assert!(decode(&changed, &headers(), context(&cancel)).is_err());
        let mut extra = serde_json::to_vec(&body()).unwrap();
        extra.extend_from_slice(b" {}");
        assert!(decode_response(&extra, &headers(), &service(), 2, 2, context(&cancel)).is_err());
    }
}
