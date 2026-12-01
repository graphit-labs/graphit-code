//! External AI contracts share one libtest executable and retain their own fixtures.

#[path = "support/direct_rerank_auth.rs"]
mod direct_rerank_auth;
#[path = "support/rerank_http.rs"]
mod rerank_http;

mod agent_drivers;
mod cohere_embeddings;
mod direct_embedding_leases;
mod direct_embeddings;
mod direct_native_rerank;
mod google_embeddings;
mod graphit_reranking;
mod http_reranking;
mod native_rerank;
mod ranking;
mod voyage_embeddings;
