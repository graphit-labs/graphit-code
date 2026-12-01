//! Inference consumers with explicit execution context and finite policies.
pub mod context;
pub mod embedding;
pub mod gguf_rerank;
pub mod google_embedding;
pub mod graphit_embedding;
pub mod graphit_rerank;
pub mod http_embedding;
pub mod http_rerank;
pub mod model_artifact;
pub mod model_bindings;
pub mod model_manifest;
pub mod native_embedding;
pub mod native_rerank;
pub mod ranking;

mod rerank_wire;

#[cfg(test)]
mod model_bindings_tests;

pub mod local_execution;

pub mod direct_native_rerank;

pub mod direct_embedding;

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub mod knowledge_conversation;

pub mod agent;

mod embedding_wire;

// Link the one Cargo-built native engine used by the CXX adapter.
use llama_cpp_sys_2 as _;

#[cfg(test)]
#[path = "../tests/support/rerank_http.rs"]
mod rerank_http;
