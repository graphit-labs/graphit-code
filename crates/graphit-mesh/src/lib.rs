//! The service mesh: what each system provides and consumes, read from its code, manifests,
//! contracts and declarations, and the edges that join systems across projects and versions.

pub mod cache;
pub mod declaration;
pub mod extract;
pub mod identity;
pub mod model;
pub mod resolve;

pub use cache::{Refresh, Store, scope};
pub use declaration::{Declarations, Declared, Side};
pub use model::*;
pub use resolve::{Corpus, Versions, anonymise};
