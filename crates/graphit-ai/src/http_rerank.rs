//! Native Cohere, Jina and Voyage reranking on the caller's bounded HTTP client.
use crate::{
    context::InferenceContext,
    native_rerank::{GuardedRerankError, NativeRerankError, NativeRerankLimits},
    rerank_wire::{BatchScorer, Envelope, credential_headers, encode_request},
};
use graphit_http::client::BoundedClient;
use http::HeaderMap;
use secrecy::{ExposeSecret, SecretString};
use serde::Serialize;

/// Request/response dialect of a hosted rerank endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RerankApi {
    /// `top_n`, `results` envelope.
    Cohere,
    /// `top_n` and `return_documents: false`, `results` envelope.
    Jina,
    /// `top_k` and `return_documents: false`, `data` envelope, at most 1000 documents per call.
    Voyage,
}

pub struct HttpReranker<'a> {
    api: RerankApi,
    client: &'a BoundedClient,
    endpoint: &'a str,
    model: &'a str,
    limits: NativeRerankLimits,
}
impl<'a> HttpReranker<'a> {
    pub fn new(
        api: RerankApi,
        client: &'a BoundedClient,
        endpoint: &'a str,
        model: &'a str,
        limits: NativeRerankLimits,
    ) -> Result<Self, NativeRerankError> {
        if endpoint.trim().is_empty() || model.trim().is_empty() {
            return Err(NativeRerankError::Policy);
        }
        if endpoint.len() > limits.max_request_json || model.len() > limits.max_request_json {
            return Err(NativeRerankError::Limit);
        }
        Ok(Self {
            api,
            client,
            endpoint,
            model,
            limits,
        })
    }

    /// Bearer-key form of [`Self::score_guarded`] without an admission gate.
    pub async fn score(
        &self,
        query: &str,
        documents: &[&str],
        key: &SecretString,
        context: InferenceContext<'_>,
    ) -> Result<Vec<f64>, NativeRerankError> {
        let headers = credential_headers(key.expose_secret(), self.limits, context);
        let mut gate = || Ok::<(), std::convert::Infallible>(());
        self.score_with(
            query,
            documents,
            headers.as_ref().map_err(|e| *e),
            context,
            &mut gate,
        )
        .await
        .map_err(|error| match error {
            GuardedRerankError::Rerank { source, .. } => source,
            GuardedRerankError::Admission { source, .. } => match source {},
        })
    }

    /// Borrow configured headers and admission for this finite operation.
    pub async fn score_guarded<G, E>(
        &self,
        query: &str,
        documents: &[&str],
        headers: &HeaderMap,
        context: InferenceContext<'_>,
        gate: &mut G,
    ) -> Result<Vec<f64>, GuardedRerankError<E>>
    where
        G: FnMut() -> Result<(), E>,
    {
        self.score_with(query, documents, Ok(headers), context, gate)
            .await
    }

    async fn score_with<G, E>(
        &self,
        query: &str,
        documents: &[&str],
        headers: Result<&HeaderMap, NativeRerankError>,
        context: InferenceContext<'_>,
        gate: &mut G,
    ) -> Result<Vec<f64>, GuardedRerankError<E>>
    where
        G: FnMut() -> Result<(), E>,
    {
        let (envelope, batch) = match self.api {
            RerankApi::Cohere | RerankApi::Jina => (Envelope::Results, self.limits.max_batch),
            RerankApi::Voyage => (Envelope::Data, self.limits.max_batch.min(1000)),
        };
        let scorer = BatchScorer {
            client: self.client,
            endpoint: self.endpoint,
            envelope,
            batch,
            limits: self.limits,
        };
        scorer
            .score(query, documents, headers, context, gate, |chunk| {
                let top = Some(chunk.len());
                let (top_n, top_k, return_documents) = match self.api {
                    RerankApi::Cohere => (top, None, None),
                    RerankApi::Jina => (top, None, Some(false)),
                    RerankApi::Voyage => (None, top, Some(false)),
                };
                encode_request(
                    &Request {
                        model: self.model,
                        query,
                        documents: chunk,
                        top_n,
                        top_k,
                        return_documents,
                    },
                    self.limits,
                    context,
                )
            })
            .await
    }
}
#[derive(Serialize)]
struct Request<'a> {
    model: &'a str,
    query: &'a str,
    documents: &'a [&'a str],
    #[serde(skip_serializing_if = "Option::is_none")]
    top_n: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    top_k: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    return_documents: Option<bool>,
}

/// Fixed-dialect constructors; `graphit-broker` builds rerankers through these names.
macro_rules! dialect {
    ($name:ident, $api:expr) => {
        pub struct $name<'a>(HttpReranker<'a>);
        impl<'a> $name<'a> {
            pub fn new(
                client: &'a BoundedClient,
                endpoint: &'a str,
                model: &'a str,
                limits: NativeRerankLimits,
            ) -> Result<Self, NativeRerankError> {
                HttpReranker::new($api, client, endpoint, model, limits).map(Self)
            }
        }
        impl<'a> std::ops::Deref for $name<'a> {
            type Target = HttpReranker<'a>;
            fn deref(&self) -> &HttpReranker<'a> {
                &self.0
            }
        }
    };
}
dialect!(CohereReranker, RerankApi::Cohere);
dialect!(JinaReranker, RerankApi::Jina);
dialect!(VoyageReranker, RerankApi::Voyage);
