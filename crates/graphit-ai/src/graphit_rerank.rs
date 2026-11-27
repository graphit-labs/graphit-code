//! Graphit reranking through the existing bounded native rerank pipeline.
use crate::{
    context::InferenceContext,
    native_rerank::{GuardedRerankError, NativeRerankError, NativeRerankLimits},
    rerank_wire::{BatchScorer, Envelope, encode_request},
};
use graphit_auth::broker::BrokerRerankService;
use graphit_http::client::BoundedClient;
use http::HeaderMap;
use serde::Serialize;

pub struct GraphitReranker<'a> {
    client: &'a BoundedClient,
    descriptor: &'a BrokerRerankService,
    limits: NativeRerankLimits,
}
impl<'a> GraphitReranker<'a> {
    pub fn new(
        client: &'a BoundedClient,
        descriptor: &'a BrokerRerankService,
        limits: NativeRerankLimits,
    ) -> Result<Self, NativeRerankError> {
        let endpoint = &descriptor.endpoint;
        if endpoint.trim().is_empty()
            || descriptor.max_documents == 0
            || [
                &descriptor.identity.service_revision,
                &descriptor.identity.model,
                &descriptor.identity.model_revision,
                &descriptor.identity.recipe,
            ]
            .into_iter()
            .any(|value| value.is_empty())
        {
            return Err(NativeRerankError::Policy);
        }
        if endpoint.len() > limits.max_request_json {
            return Err(NativeRerankError::Limit);
        }
        Ok(Self {
            client,
            descriptor,
            limits,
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
        BatchScorer {
            client: self.client,
            endpoint: &self.descriptor.endpoint,
            envelope: Envelope::Graphit(&self.descriptor.identity),
            batch: self.limits.max_batch.min(self.descriptor.max_documents),
            limits: self.limits,
        }
        .score(query, documents, Ok(headers), context, gate, |chunk| {
            encode_request(
                &Request {
                    query,
                    documents: chunk,
                    top_n: chunk.len(),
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
    query: &'a str,
    documents: &'a [&'a str],
    top_n: usize,
}
