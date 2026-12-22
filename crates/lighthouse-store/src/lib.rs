//! The quality store: findings with their history in a local SQLite cache,
//! and the judgments and suppressions on them in a committed, append-only
//! judgment log (`.lighthouse/judgments.jsonl`) that the cache is synchronized
//! from. The cache has one schema and no migrations: a database of another
//! version is emptied and filled again from the log.
//!
//! Labels for later learning follow [`lighthouse_model::Label`]: `fail` is
//! positive, `pass` and `notApplicable` are negative, a `fail` left in place by
//! a suppression is a target of its own, and a finding nobody judged has no
//! label.

mod error;
mod log;
mod record;
mod records;
mod schema;
mod signal;
mod standings;
mod store;

use lighthouse_model::Schema;
pub use log::{
    Change, JudgmentEvent, JudgmentSpec, RevisionEvent, RevisionSpec, SuppressionEvent,
    SuppressionSpec,
};
pub use record::{
    Allowance, Filter, FindingRecord, NewJudgment, Observed, Proposed, Resolved, Ruling, Run,
    RunSummary, Standing, State, StatusFilter, Subject, Unchecked, Versions,
};
pub use signal::{NewSignal, Proposal, Signal, SignalFilter};
pub use store::{Ranked, Store};

pub use error::Error;
pub use records::{Records, append_revision};

/// The JSON Schema of every record kind the judgment log holds.
pub fn descriptors() -> Vec<Schema> {
    vec![
        Schema::new::<JudgmentSpec>(),
        Schema::new::<SuppressionSpec>(),
        Schema::new::<RevisionSpec>(),
    ]
}
