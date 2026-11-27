//! Google text retrieval embeddings with explicit family and captured endpoints.
pub use crate::embedding::EmbeddingInput as GoogleInput;
use crate::{
    context::{InferenceContext, encode_json},
    embedding::{
        EmbeddingBatch, EmbeddingCall, EmbeddingError, EmbeddingInput, EmbeddingLimits,
        EmbeddingWire, GuardedEmbeddingError, credential_headers, ungated,
    },
    embedding_wire::{self, Decoded, Format},
};
use graphit_http::client::BoundedClient;
use http::{HeaderMap, Uri};
use secrecy::{ExposeSecret, SecretString, zeroize::Zeroizing};
use serde::Serialize;

/// The caller selects the family; a model name never supplies implicit capabilities.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum GoogleFamily {
    Gemini1,
    Gemini2,
}
impl GoogleFamily {
    /// Semantic input overhead before JSON encoding, for a caller's literal byte budget.
    pub fn max_input_prefix_bytes(self) -> usize {
        match self {
            Self::Gemini1 => 0,
            Self::Gemini2 => prefix(EmbeddingInput::Query)
                .len()
                .max(prefix(EmbeddingInput::Document).len()),
        }
    }
}

fn task_type(input: EmbeddingInput) -> &'static str {
    match input {
        EmbeddingInput::Document => "RETRIEVAL_DOCUMENT",
        EmbeddingInput::Query => "RETRIEVAL_QUERY",
    }
}
fn prefix(input: EmbeddingInput) -> &'static str {
    match input {
        EmbeddingInput::Document => "title: none | text: ",
        EmbeddingInput::Query => "task: search result | query: ",
    }
}
/// Captured operation endpoints for the same Google model resource.
pub struct GoogleEndpoints<'a> {
    pub single: &'a str,
    pub batch: &'a str,
}

pub struct GoogleEmbeddings<'a> {
    client: &'a BoundedClient,
    single_endpoint: &'a str,
    batch_endpoint: &'a str,
    model_resource: &'a str,
    dimensions: usize,
    request_dimensions: Option<usize>,
    family: GoogleFamily,
    limits: EmbeddingLimits,
}
impl<'a> GoogleEmbeddings<'a> {
    pub fn new(
        client: &'a BoundedClient,
        endpoints: GoogleEndpoints<'a>,
        model_resource: &'a str,
        dimensions: usize,
        request_dimensions: Option<usize>,
        family: GoogleFamily,
        limits: EmbeddingLimits,
    ) -> Result<Self, EmbeddingError> {
        let GoogleEndpoints {
            single: single_endpoint,
            batch: batch_endpoint,
        } = endpoints;
        if dimensions == 0
            || request_dimensions.is_some_and(|width| width == 0 || width != dimensions)
        {
            return Err(EmbeddingError::InvalidRequest);
        }
        if dimensions > limits.max_dimensions
            || [single_endpoint, batch_endpoint, model_resource]
                .iter()
                .any(|s| s.len() > limits.request_json_bytes)
        {
            return Err(EmbeddingError::Limit);
        }
        let name = model_resource
            .strip_prefix("models/")
            .ok_or(EmbeddingError::InvalidRequest)?;
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            || !coherent_endpoint(single_endpoint, model_resource, ":embedContent")
            || !coherent_endpoint(batch_endpoint, model_resource, ":batchEmbedContents")
        {
            return Err(EmbeddingError::InvalidRequest);
        }
        Ok(Self {
            client,
            single_endpoint,
            batch_endpoint,
            model_resource,
            dimensions,
            request_dimensions,
            family,
            limits,
        })
    }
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
            credential_headers(key.expose_secret(), true, self.limits)?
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
        let prefix = if self.family == GoogleFamily::Gemini2 {
            prefix(input)
        } else {
            ""
        };
        EmbeddingCall {
            client: self.client,
            model: self.model_resource,
            dimensions: self.dimensions,
            limits: self.limits,
        }
        .run(
            &Wire {
                google: self,
                input,
                prefix,
            },
            texts,
            headers,
            context,
            gate,
        )
        .await
    }
}

struct Wire<'w, 'a> {
    google: &'w GoogleEmbeddings<'a>,
    input: EmbeddingInput,
    prefix: &'static str,
}
impl EmbeddingWire for Wire<'_, '_> {
    // Include every prefix before allocating or opening any socket.
    fn validate(
        &self,
        texts: &[&str],
        context: InferenceContext<'_>,
    ) -> Result<(), EmbeddingError> {
        let mut bytes = 0usize;
        for text in texts {
            context.check()?;
            bytes = bytes
                .checked_add(text.len())
                .and_then(|n| n.checked_add(self.prefix.len()))
                .ok_or(EmbeddingError::Limit)?;
            if bytes > self.google.limits.max_input_bytes {
                return Err(EmbeddingError::Limit);
            }
        }
        Ok(())
    }
    fn batch_end(
        &self,
        texts: &[&str],
        start: usize,
        _context: InferenceContext<'_>,
    ) -> Result<usize, EmbeddingError> {
        Ok(texts.len().min(start + self.google.limits.max_batch))
    }
    fn encode(
        &self,
        texts: &[&str],
        context: InferenceContext<'_>,
    ) -> Result<Zeroizing<Vec<u8>>, EmbeddingError> {
        let mut prepared = Vec::new();
        prepared
            .try_reserve_exact(texts.len())
            .map_err(|_| EmbeddingError::Allocation)?;
        for text in texts {
            context.check()?;
            let len = text
                .len()
                .checked_add(self.prefix.len())
                .ok_or(EmbeddingError::Limit)?;
            let mut value = Zeroizing::new(String::new());
            value
                .try_reserve_exact(len)
                .map_err(|_| EmbeddingError::Allocation)?;
            value.push_str(self.prefix);
            value.push_str(text);
            prepared.push(value);
        }
        let mut requests = Vec::new();
        requests
            .try_reserve_exact(prepared.len())
            .map_err(|_| EmbeddingError::Allocation)?;
        for text in &prepared {
            context.check()?;
            requests.push(Request {
                model: self.google.model_resource,
                content: Content {
                    parts: [Part { text }],
                },
                config: Config {
                    output_dimensionality: self.google.request_dimensions,
                    task_type: (self.google.family == GoogleFamily::Gemini1)
                        .then(|| task_type(self.input)),
                },
            });
        }
        let cap = self.google.limits.request_json_bytes;
        Ok(if let [request] = requests.as_slice() {
            encode_json(
                &SingleRequest {
                    content: &request.content,
                    config: &request.config,
                },
                cap,
                context,
            )
        } else {
            encode_json(
                &BatchRequest {
                    requests: &requests,
                },
                cap,
                context,
            )
        }?)
    }
    fn endpoint(&self, count: usize) -> &str {
        if count == 1 {
            self.google.single_endpoint
        } else {
            self.google.batch_endpoint
        }
    }
    fn decode(
        &self,
        body: &[u8],
        _headers: &HeaderMap,
        count: usize,
        context: InferenceContext<'_>,
    ) -> Result<Decoded, EmbeddingError> {
        let format = if count == 1 {
            Format::GoogleSingle
        } else {
            Format::GoogleBatch
        };
        embedding_wire::decode(body, count, self.google.dimensions, format, context)
    }
}
fn coherent_endpoint(endpoint: &str, resource: &str, operation: &str) -> bool {
    let Ok(uri) = endpoint.parse::<Uri>() else {
        return false;
    };
    matches!(uri.scheme_str(), Some("http" | "https"))
        && uri.authority().is_some()
        && uri.query().is_none()
        && uri
            .path()
            .strip_suffix(operation)
            .and_then(|p| p.strip_suffix(resource))
            .is_some_and(|p| p.ends_with('/'))
}
#[derive(Serialize)]
struct Part<'a> {
    text: &'a str,
}
#[derive(Serialize)]
struct Content<'a> {
    parts: [Part<'a>; 1],
}
#[derive(Serialize)]
struct Config {
    #[serde(rename = "outputDimensionality")]
    #[serde(skip_serializing_if = "Option::is_none")]
    output_dimensionality: Option<usize>,
    #[serde(rename = "taskType", skip_serializing_if = "Option::is_none")]
    task_type: Option<&'static str>,
}
#[derive(Serialize)]
struct Request<'a> {
    model: &'a str,
    content: Content<'a>,
    #[serde(rename = "embedContentConfig")]
    config: Config,
}
#[derive(Serialize)]
struct SingleRequest<'a> {
    content: &'a Content<'a>,
    #[serde(rename = "embedContentConfig")]
    config: &'a Config,
}
#[derive(Serialize)]
struct BatchRequest<'a> {
    requests: &'a [Request<'a>],
}
