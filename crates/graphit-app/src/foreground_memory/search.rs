//! Browser search consumes native rankings and generations without a local corpus filter.
use super::{Filter, limits};
use crate::embedding_service::EmbeddingServiceError;
use crate::foreground_memory_jobs::MemoryJobResources;
use crate::task_server::{TaskPolicy, browser::codec};
use graphit_auth::{Principal, Service};
use graphit_core::{artifact_store::StoreOwner, embedding_coverage::EmbeddingCoverage};
use graphit_daemon::model_service::EmbedInput;
use graphit_hub::native::ContentLimits;
use graphit_hub::policy::RequestContext;
use graphit_records::{memory_store::*, user_memory_store::*};
use serde::{Deserialize, Serialize};
use std::num::NonZeroUsize;

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mode {
    #[default]
    Fts,
    Semantic,
    Hybrid,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Input {
    pub(crate) text: String,
    pub(crate) top_k: NonZeroUsize,
    #[serde(default)]
    pub(crate) mode: Mode,
    #[serde(default)]
    pub(crate) filter: Filter,
    #[serde(default)]
    pub(crate) include_deleted_history: bool,
}
impl Input {
    pub(crate) fn validate(&self, limits: ContentLimits) -> Result<(), &'static str> {
        if self.text.trim().is_empty()
            || self.text.contains('\0')
            || self.text.len() > limits.max_scalar_bytes
            || self.top_k.get() > limits.max_collection_entries
        {
            return Err("invalid_arguments");
        }
        self.filter.validate(limits)
    }
    fn lexical(self) -> MemoryLexicalQuery {
        MemoryLexicalQuery {
            text: self.text,
            top_k: self.top_k,
            filter: self.filter.into_native(),
            include_deleted_history: self.include_deleted_history,
        }
    }
}
#[derive(Serialize)]
struct Response<'a, T> {
    mode: Mode,
    model: Option<Model>,
    /// How much of the corpus has vectors in the query's space; absent for `fts`.
    #[serde(skip_serializing_if = "Option::is_none")]
    semantic: Option<EmbeddingCoverage>,
    #[serde(flatten)]
    result: &'a T,
}
/// While Memories wait for a vector in the query's space, a semantic query is answered as
/// hybrid: vectors rank what is embedded and lexical ranking covers the rest.
fn hybrid_options(options: &MemorySemanticSearchOptions) -> MemoryHybridSearchOptions {
    MemoryHybridSearchOptions {
        filter: options.filter.clone(),
        top_k: options.top_k,
        include_deleted_history: options.include_deleted_history,
    }
}
#[derive(Serialize)]
struct Unavailable {
    state: &'static str,
    mode: Mode,
    reason: &'static str,
}

#[derive(Debug)]
pub(crate) enum Error {
    Store(MemoryStoreError),
    Operation(std::io::Error),
    Service(graphit_auth::ServiceUseError),
    Auth(graphit_auth::AuthError),
    Model(EmbeddingServiceError),
    Json(serde_json::Error),
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Memory search: {self:?}")
    }
}
impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            Self::Operation(e) => Some(e),
            Self::Service(e) => Some(e),
            Self::Auth(e) => Some(e),
            Self::Model(e) => Some(e),
            Self::Json(e) => Some(e),
        }
    }
}
macro_rules! from_error {
    ($variant:ident,$ty:ty) => {
        impl From<$ty> for Error {
            fn from(e: $ty) -> Self {
                Self::$variant(e)
            }
        }
    };
}
from_error!(Store, MemoryStoreError);
from_error!(Operation, std::io::Error);
from_error!(Service, graphit_auth::ServiceUseError);
from_error!(Auth, graphit_auth::AuthError);
from_error!(Model, EmbeddingServiceError);
from_error!(Json, serde_json::Error);
#[derive(Serialize)]
struct Model {
    vector_id: [u8; 32],
    dimensions: u32,
    projection_recipe: &'static str,
}
impl Model {
    fn from_identity(identity: &MemoryEmbeddingIdentity) -> Self {
        Self {
            vector_id: *identity.vector_id(),
            dimensions: identity.dimensions().get(),
            projection_recipe: MEMORY_DOCUMENT_RECIPE,
        }
    }
}
/// The caller's embedding service, chosen like every other search: a Broker session embeds
/// its query at its Broker, never with this machine's local model.
pub(crate) fn caller_service(
    resources: &MemoryJobResources,
    admission: &Principal,
) -> Result<Option<Service>, Error> {
    Ok(crate::embedding_service::search_service(
        resources.auth.issuer(),
        admission,
    )?)
}
/// Embed a query for the corpus whose documents use `recipe`.
pub(crate) async fn infer(
    resources: &MemoryJobResources,
    request: &RequestContext<'_>,
    service: &Service,
    text: String,
    recipe: &str,
) -> Result<(MemoryEmbeddingIdentity, Vec<f32>), Error> {
    let original = request.snapshot();
    original.check()?;
    let metadata = crate::embedding_service::metadata(service, &resources.execution()).await?;
    let dimensions = u32::try_from(metadata.dimensions)
        .ok()
        .and_then(std::num::NonZeroU32::new)
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidData))?;
    let identity = MemoryEmbeddingIdentity::new(metadata.vector_id, dimensions, recipe.into())?;
    let mut output = resources
        .embed_within(
            original,
            service,
            &metadata,
            graphit_daemon::model_service::EmbedOperation {
                input: EmbedInput::Query,
                texts: vec![text],
                deadline: original.required_deadline()?,
            },
        )
        .await?;
    let vector = output
        .vectors
        .pop()
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidData))?;
    original.check()?;
    Ok((identity, vector))
}
impl From<std::io::ErrorKind> for Error {
    fn from(kind: std::io::ErrorKind) -> Self {
        Self::Operation(kind.into())
    }
}

enum PreparedQuery {
    Semantic(MemorySemanticSearchOptions),
    Hybrid(MemoryHybridQuery),
}

pub(crate) async fn project<'a>(
    request: &'a RequestContext<'a>,
    admission: &Principal,
    policy: &TaskPolicy,
    selection: &codec::AdmittedSelection,
    input: Input,
    resources: Option<&'a MemoryJobResources>,
) -> Result<Vec<u8>, Error> {
    let original = request.snapshot();
    let maximum = policy.content.max_output_bytes;
    let limits = limits(policy)?;
    let mode = input.mode;
    let bytes = if matches!(mode, Mode::Fts) {
        let native =
            NativeMemoryStore::search_lexical(original, admission, input.lexical(), limits).await?;
        codec::encode(
            selection,
            &Response {
                mode,
                model: None,
                semantic: None,
                result: &native,
            },
            maximum,
        )?
    } else if let Some(resources) = resources
        && let Some(service) = caller_service(resources, admission)?
    {
        let query = if matches!(mode, Mode::Hybrid) {
            PreparedQuery::Hybrid(MemoryHybridQuery::new(
                &input.text,
                MemoryHybridSearchOptions {
                    filter: input.filter.into_native(),
                    top_k: input.top_k,
                    include_deleted_history: input.include_deleted_history,
                },
                limits,
            )?)
        } else {
            PreparedQuery::Semantic(MemorySemanticSearchOptions {
                filter: input.filter.into_native(),
                top_k: input.top_k,
                include_deleted_history: input.include_deleted_history,
            })
        };
        let text = input.text.clone();
        let (identity, vector) = infer(
            resources,
            request,
            &service,
            input.text,
            MEMORY_DOCUMENT_RECIPE,
        )
        .await?;
        let model = Some(Model::from_identity(&identity));
        let hybrid = |query| {
            NativeMemoryStore::search_hybrid_covered(
                original,
                admission,
                identity.clone(),
                query,
                &vector,
                limits,
            )
        };
        let bytes = match query {
            PreparedQuery::Hybrid(query) => {
                let (native, coverage) = hybrid(query).await?;
                codec::encode(
                    selection,
                    &Response {
                        mode,
                        model,
                        semantic: Some(coverage),
                        result: &native,
                    },
                    maximum,
                )?
            }
            PreparedQuery::Semantic(options) => {
                let fused = hybrid_options(&options);
                let (native, coverage) = NativeMemoryStore::search_semantic_covered(
                    original,
                    admission,
                    identity.clone(),
                    &vector,
                    options,
                    limits,
                )
                .await?;
                if coverage.incomplete() {
                    let query = MemoryHybridQuery::new(&text, fused, limits)?;
                    let (native, coverage) = hybrid(query).await?;
                    codec::encode(
                        selection,
                        &Response {
                            mode: Mode::Hybrid,
                            model,
                            semantic: Some(coverage),
                            result: &native,
                        },
                        maximum,
                    )?
                } else {
                    codec::encode(
                        selection,
                        &Response {
                            mode,
                            model,
                            semantic: Some(coverage),
                            result: &native,
                        },
                        maximum,
                    )?
                }
            }
        };
        service.check()?;
        bytes
    } else {
        codec::encode(
            selection,
            &Unavailable {
                state: "unavailable",
                mode,
                reason: "model_unavailable",
            },
            maximum,
        )?
    };
    original.check()?;
    Ok(bytes)
}
pub(crate) async fn user<'a>(
    request: &'a RequestContext<'a>,
    admission: &Principal,
    policy: &TaskPolicy,
    input: Input,
    resources: Option<&'a MemoryJobResources>,
) -> Result<Vec<u8>, Error> {
    let original = request.snapshot();
    let scope = admission.user()?;
    let StoreOwner::User {
        installation_id,
        identity,
    } = scope.owner()
    else {
        return Err(MemoryStoreError::WrongAdmission.into());
    };
    let owner = UserMemoryOwner {
        installation_id: installation_id.clone(),
        identity: identity.clone(),
    };
    let scope_id = UserMemoryScopeId::from_owner(&owner)?;
    let maximum = policy.content.max_output_bytes;
    let limits = limits(policy)?;
    let mode = input.mode;
    let bytes = if matches!(mode, Mode::Fts) {
        let native =
            NativeUserMemoryStore::search_lexical(original, admission, input.lexical(), limits)
                .await?;
        codec::encode_response(
            &crate::foreground_user_memory::Response {
                scope_id: &scope_id,
                current_owner: &owner,
                native: &Response {
                    mode,
                    model: None,
                    semantic: None,
                    result: &native,
                },
            },
            maximum,
        )?
    } else if let Some(resources) = resources
        && let Some(service) = caller_service(resources, admission)?
    {
        let query = if matches!(mode, Mode::Hybrid) {
            PreparedQuery::Hybrid(MemoryHybridQuery::new(
                &input.text,
                MemoryHybridSearchOptions {
                    filter: input.filter.into_native(),
                    top_k: input.top_k,
                    include_deleted_history: input.include_deleted_history,
                },
                limits,
            )?)
        } else {
            PreparedQuery::Semantic(MemorySemanticSearchOptions {
                filter: input.filter.into_native(),
                top_k: input.top_k,
                include_deleted_history: input.include_deleted_history,
            })
        };
        let text = input.text.clone();
        let (identity, vector) = infer(
            resources,
            request,
            &service,
            input.text,
            MEMORY_DOCUMENT_RECIPE,
        )
        .await?;
        let model = Some(Model::from_identity(&identity));
        let hybrid = |query| {
            NativeUserMemoryStore::search_hybrid_covered(
                original,
                admission,
                identity.clone(),
                query,
                &vector,
                limits,
            )
        };
        let encode = |response: Response<'_, _>| {
            codec::encode_response(
                &crate::foreground_user_memory::Response {
                    scope_id: &scope_id,
                    current_owner: &owner,
                    native: &response,
                },
                maximum,
            )
        };
        let bytes = match query {
            PreparedQuery::Hybrid(query) => {
                let (native, coverage) = hybrid(query).await?;
                encode(Response {
                    mode,
                    model,
                    semantic: Some(coverage),
                    result: &native,
                })?
            }
            PreparedQuery::Semantic(options) => {
                let fused = hybrid_options(&options);
                let (native, coverage) = NativeUserMemoryStore::search_semantic_covered(
                    original,
                    admission,
                    identity.clone(),
                    &vector,
                    options,
                    limits,
                )
                .await?;
                if coverage.incomplete() {
                    let query = MemoryHybridQuery::new(&text, fused, limits)?;
                    let (native, coverage) = hybrid(query).await?;
                    encode(Response {
                        mode: Mode::Hybrid,
                        model,
                        semantic: Some(coverage),
                        result: &native,
                    })?
                } else {
                    codec::encode_response(
                        &crate::foreground_user_memory::Response {
                            scope_id: &scope_id,
                            current_owner: &owner,
                            native: &Response {
                                mode,
                                model,
                                semantic: Some(coverage),
                                result: &native,
                            },
                        },
                        maximum,
                    )?
                }
            }
        };
        service.check()?;
        bytes
    } else {
        codec::encode_response(
            &crate::foreground_user_memory::Response {
                scope_id: &scope_id,
                current_owner: &owner,
                native: &Unavailable {
                    state: "unavailable",
                    mode,
                    reason: "model_unavailable",
                },
            },
            maximum,
        )?
    };
    original.check()?;
    Ok(bytes)
}
