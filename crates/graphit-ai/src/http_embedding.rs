//! OpenAI-shaped, Cohere and Voyage text embeddings on the caller's bounded HTTP client.
use crate::{
    context::{InferenceContext, encode_json},
    embedding::{
        EmbeddingBatch, EmbeddingCall, EmbeddingError, EmbeddingInput, EmbeddingLimits,
        EmbeddingWire, GuardedEmbeddingError, credential_headers, ungated,
    },
    embedding_wire::{self, Decoded, Format},
};
use graphit_http::client::BoundedClient;
use http::HeaderMap;
use secrecy::{ExposeSecret, SecretString, zeroize::Zeroizing};
use serde::Serialize;

/// Request/response dialect of a hosted embedding endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmbeddingApi {
    /// `input` and `encoding_format`, optional `dimensions`, indexed `data`; no input type.
    OpenAi { request_dimensions: Option<usize> },
    /// `texts`, `input_type` and `embedding_types`, positional `embeddings.float`, 96 per call.
    Cohere,
    /// `input`, `input_type` and `output_dtype`, indexed `data`, 1000 per call.
    Voyage,
}

pub struct HttpEmbeddings<'a> {
    api: EmbeddingApi,
    client: &'a BoundedClient,
    endpoint: &'a str,
    model: &'a str,
    dimensions: usize,
    limits: EmbeddingLimits,
}
impl<'a> HttpEmbeddings<'a> {
    pub fn new(
        api: EmbeddingApi,
        client: &'a BoundedClient,
        endpoint: &'a str,
        model: &'a str,
        dimensions: usize,
        limits: EmbeddingLimits,
    ) -> Result<Self, EmbeddingError> {
        if endpoint.trim().is_empty() || model.trim().is_empty() || dimensions == 0 {
            return Err(EmbeddingError::InvalidRequest);
        }
        if endpoint.len() > limits.request_json_bytes
            || model.len() > limits.request_json_bytes
            || dimensions > limits.max_dimensions
        {
            return Err(EmbeddingError::Limit);
        }
        if let EmbeddingApi::OpenAi {
            request_dimensions: Some(width),
        } = api
            && (width == 0 || width != dimensions)
        {
            return Err(EmbeddingError::InvalidRequest);
        }
        Ok(Self {
            api,
            client,
            endpoint,
            model,
            dimensions,
            limits,
        })
    }

    /// Bearer-key form of [`Self::embed_guarded`] without an admission gate.
    pub async fn embed(
        &self,
        texts: &[&str],
        input: EmbeddingInput,
        key: &SecretString,
        context: InferenceContext<'_>,
    ) -> Result<EmbeddingBatch<'a>, EmbeddingError> {
        self.limits
            .validate_input(texts, self.dimensions, context)?;
        let headers = if texts.is_empty() {
            HeaderMap::new()
        } else {
            credential_headers(key.expose_secret(), false, self.limits)?
        };
        let mut gate = || Ok(());
        ungated(
            self.embed_guarded(texts, input, &headers, context, &mut gate)
                .await,
        )
    }

    /// Borrow admission and credential for the original finite embedding operation.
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
            model: self.model,
            dimensions: self.dimensions,
            limits: self.limits,
        }
        .run(&Wire { http: self, input }, texts, headers, context, gate)
        .await
    }
}

struct Wire<'w, 'a> {
    http: &'w HttpEmbeddings<'a>,
    input: EmbeddingInput,
}
impl EmbeddingWire for Wire<'_, '_> {
    fn batch_end(
        &self,
        texts: &[&str],
        start: usize,
        _context: InferenceContext<'_>,
    ) -> Result<usize, EmbeddingError> {
        let ceiling = match self.http.api {
            EmbeddingApi::OpenAi { .. } => usize::MAX,
            EmbeddingApi::Cohere => 96,
            EmbeddingApi::Voyage => 1000,
        };
        Ok(texts
            .len()
            .min(start + self.http.limits.max_batch.min(ceiling)))
    }
    fn encode(
        &self,
        texts: &[&str],
        context: InferenceContext<'_>,
    ) -> Result<Zeroizing<Vec<u8>>, EmbeddingError> {
        let model = self.http.model;
        let request = match self.http.api {
            EmbeddingApi::OpenAi { request_dimensions } => Request::OpenAi {
                model,
                input: texts,
                encoding_format: "float",
                dimensions: request_dimensions,
            },
            EmbeddingApi::Cohere => Request::Cohere {
                model,
                texts,
                input_type: match self.input {
                    EmbeddingInput::Document => "search_document",
                    EmbeddingInput::Query => "search_query",
                },
                embedding_types: ["float"],
            },
            EmbeddingApi::Voyage => Request::Voyage {
                model,
                input: texts,
                input_type: match self.input {
                    EmbeddingInput::Document => "document",
                    EmbeddingInput::Query => "query",
                },
                output_dtype: "float",
            },
        };
        Ok(encode_json(
            &request,
            self.http.limits.request_json_bytes,
            context,
        )?)
    }
    fn endpoint(&self, _count: usize) -> &str {
        self.http.endpoint
    }
    fn decode(
        &self,
        body: &[u8],
        _headers: &HeaderMap,
        count: usize,
        context: InferenceContext<'_>,
    ) -> Result<Decoded, EmbeddingError> {
        let format = match self.http.api {
            EmbeddingApi::Cohere => Format::Cohere,
            EmbeddingApi::OpenAi { .. } | EmbeddingApi::Voyage => Format::Indexed,
        };
        embedding_wire::decode(body, count, self.http.dimensions, format, context)
    }
}

#[derive(Serialize)]
#[serde(untagged)]
enum Request<'a> {
    OpenAi {
        model: &'a str,
        input: &'a [&'a str],
        encoding_format: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        dimensions: Option<usize>,
    },
    Cohere {
        model: &'a str,
        texts: &'a [&'a str],
        input_type: &'static str,
        embedding_types: [&'static str; 1],
    },
    Voyage {
        model: &'a str,
        input: &'a [&'a str],
        input_type: &'static str,
        output_dtype: &'static str,
    },
}

/// Fixed-dialect constructors; `graphit-broker` builds embedding clients through these names.
macro_rules! dialect {
    ($name:ident, $api:expr) => {
        pub struct $name<'a>(HttpEmbeddings<'a>);
        impl<'a> $name<'a> {
            pub fn new(
                client: &'a BoundedClient,
                endpoint: &'a str,
                model: &'a str,
                dimensions: usize,
                limits: EmbeddingLimits,
            ) -> Result<Self, EmbeddingError> {
                HttpEmbeddings::new($api, client, endpoint, model, dimensions, limits).map(Self)
            }
        }
        impl<'a> std::ops::Deref for $name<'a> {
            type Target = HttpEmbeddings<'a>;
            fn deref(&self) -> &HttpEmbeddings<'a> {
                &self.0
            }
        }
    };
}
dialect!(CohereEmbeddings, EmbeddingApi::Cohere);
dialect!(VoyageEmbeddings, EmbeddingApi::Voyage);

/// OpenAI-shaped embeddings have no input type.
pub struct OpenAiEmbeddings<'a>(HttpEmbeddings<'a>);
impl<'a> OpenAiEmbeddings<'a> {
    pub fn new(
        client: &'a BoundedClient,
        endpoint: &'a str,
        model: &'a str,
        dimensions: usize,
        request_dimensions: Option<usize>,
        limits: EmbeddingLimits,
    ) -> Result<Self, EmbeddingError> {
        HttpEmbeddings::new(
            EmbeddingApi::OpenAi { request_dimensions },
            client,
            endpoint,
            model,
            dimensions,
            limits,
        )
        .map(Self)
    }
    pub async fn embed(
        &self,
        texts: &[&str],
        key: &SecretString,
        context: InferenceContext<'_>,
    ) -> Result<EmbeddingBatch<'a>, EmbeddingError> {
        self.0
            .embed(texts, EmbeddingInput::Document, key, context)
            .await
    }
    pub async fn embed_guarded<G, E>(
        &self,
        texts: &[&str],
        headers: &HeaderMap,
        context: InferenceContext<'_>,
        gate: &mut G,
    ) -> Result<EmbeddingBatch<'a>, GuardedEmbeddingError<E>>
    where
        G: FnMut() -> Result<(), E>,
    {
        self.0
            .embed_guarded(texts, EmbeddingInput::Document, headers, context, gate)
            .await
    }
}
