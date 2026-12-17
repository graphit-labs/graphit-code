//! The service mesh: what each system provides and consumes, as agents and people record it in
//! the system's `.graphit/mesh.yaml` while they work, and the edges that join systems across
//! projects and versions. Every change is kept as a revision, so the mesh can be read as it was.

pub mod analysis;
pub mod file;
pub mod history;
pub mod identity;
pub mod model;
pub mod registry;
pub mod resolve;
pub mod store;

pub use file::{Entry, FileEvidence, MeshFile, Side};
pub use model::*;
pub use registry::Registry;
pub use resolve::{Corpus, Versions, anonymise, is_project_node, resource_node};
pub use store::{Refresh, Revision, Store};
