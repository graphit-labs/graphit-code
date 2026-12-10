//! The service mesh: what each system provides and consumes, as agents and people record it in
//! the system's `.graphit/mesh.yaml` while they work, and the edges that join systems across
//! projects and versions.

pub mod analysis;
pub mod file;
pub mod identity;
pub mod model;
pub mod registry;
pub mod resolve;
pub mod store;

pub use file::{Entry, FileEvidence, MeshFile, Side};
pub use model::*;
pub use registry::Registry;
pub use resolve::{Corpus, Versions, anonymise, is_project_node, resource_node};
pub use store::{Refresh, Store};
