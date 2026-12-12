//! The checks of the bundled decision packs, and the machinery that compiles
//! a decision's spec into them. A `cel` check names what it selects
//! (`symbol`, `function`, `edge`, `module`, `file` or `test`), a `where`
//! expression that is true for a violation, and a message; the decision that
//! holds it supplies id, severity, scope, evidence fields and the examples
//! that `lighthouse decision test` runs. Around the declarative core sit the
//! per-function metrics the checks read and the
//! registry of every bundled plugin, derived from the catalog's packs.

mod abstain;
mod builder;
mod bundled;
mod cel_rule;
mod check;
mod checks;
mod compose;
mod error;
mod eval;
mod fact;
mod facts;
mod fix;
mod glob;
mod graph;
mod indexes;
mod library;
#[cfg(test)]
mod local;
mod manifest;
mod modules;
mod naming;
mod planting;
mod text;
mod views;

mod attribute;

pub mod command;
pub mod layout;
pub mod metrics;
#[doc(hidden)]
pub mod probe;

pub use attribute::{Counter, counters};
pub use builder::level;
pub use bundled::{core_pack::version_files as core_version_files, ids, registry, registry_of};
pub use checks::Checks;
pub use compose::{Composition, Entry, compose, compose_from};
pub use error::Error;
pub use planting::{planted, with_local};
