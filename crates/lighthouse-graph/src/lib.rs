//! The query database: memoised pure functions of inputs, validated by
//! revisions instead of recomputed.
//!
//! - An [`Input`] is set from outside with a [`Durability`]. A new
//!   [`Revision`] starts only when the value's digest differs.
//! - A [`Query`] is a function of a key and of what it reads through the
//!   [`Graph`]. Every read is recorded with the digest seen.
//! - A pull validates a stored node, deps in order, and runs it only when a
//!   dependency moved. A run that gives an equal digest keeps `changed_at`
//!   (backdating), so what read it stays green. Nodes that read only durable
//!   inputs are green without a walk while none of them changed.
//! - A node keeps its last [`RETAINED`] values with what each read. A node
//!   whose dependencies moved takes back one whose dependencies all hold
//!   again, an edit and its revert, without running.
//! - The store, `graph.db`, is the cache: rows are read when pulled, values
//!   apart from hashes, and written back at [`Graph::commit`]. An evicted value
//!   keeps its digest and dependencies.
//!
//! The model is Salsa's red-green algorithm and Bazel's verifying traces,
//! implemented at the size needed: Mokhov, Mitchell and Peyton Jones, *Build
//! Systems a la Carte* (ICFP 2018).

mod blob;
pub mod db;
mod dirty;
mod error;
mod explain;
mod fan;
mod frame;
mod graph;
mod node;
mod pack;
mod pool;
mod pull;
mod query;
mod reads;
mod retained;
mod revision;
mod settle;
mod shared;
mod store;

pub use blob::{checkpoint, trim};
pub use error::Error;
pub(crate) use explain::Explanation;
pub use explain::Reason;
pub use graph::{Graph, Options, VERSION, holds};
pub use node::{Digest, RETAINED};
pub use pool::{WORKER_STACK, configure_pool, worker_pool};
pub use query::{Input, Query, digest};
pub(crate) use query::{Key, Value};
pub use reads::{Reads, keys, reads, revision};
pub use revision::{Durability, Revision};
