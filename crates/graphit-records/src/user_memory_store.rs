//! Literal USER Memory data contracts and exact native corpus layout.
//!
//! Owner identifiers, result DTOs and schemas describe data. Access to a USER
//! corpus additionally requires the original request and a principal with a USER namespace.
mod automatic;
mod embeddings;
mod fenced;
mod hybrid;
pub use hybrid::UserMemoryHybridSearchRead;
mod model;
pub use embeddings::*;
mod native;
pub(crate) use native::owner;
mod references;
pub(crate) mod rows;
mod search;
pub(crate) mod store;

pub use model::*;
pub use rows::user_memory_schema;
pub struct NativeUserMemoryStore;

#[cfg(test)]
#[path = "../tests/user_memory_store/domain.rs"]
mod domain_tests;
