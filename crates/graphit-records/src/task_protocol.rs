//! Typed wire operations dispatched directly to the authenticated native Task store.
//! Transport hosts authenticate their real caller before using these operations.
//!
//! Five operations: `find`, `get`, `session_heads` (reads) and `save`, `note` (writes).
//! Writes are last-write-wins: no claims, leases, revisions, keys or reasons.
mod input;
mod output;
mod read;
mod write;
pub use input::*;
pub use output::*;
pub use read::execute_read;
pub use write::execute_write;
