//! Orchestration of one run: index the project, analyze, check, suppress what
//! its directives say, and apply fixes in rounds. It never touches the store
//! or a frontend; the composition root hands it a registry and a catalog.

mod directives;
mod documents;
mod engine;
mod error;
mod finding_attributes;
mod fix;
mod generated;
mod graph;
mod tester;
mod timings;
mod tools;

pub mod cache;

pub use directives::first_code_line;
pub use engine::{
    CommandModels, Contradicted, ContradictionSearch, Engine, FailOn, Host, ModelOptions, Orders,
    Outcome, Overlays, Place, Run, Unsearched, active,
};
pub use error::Error;
pub use fix::{
    AppliedFix, BatchTrace, DeclinedFix, FixBinding, FixPlan, FixReport, FixRun, FixedBy,
    MAX_ROUNDS, ModelCounts, PreviewedFix, ToolCounts, brief, unified_diff,
};
pub(crate) use tester::Witness;
pub use tester::{
    Basis, Bounded, Cell, Conflict, DeclKind, ExampleRun, Oracle, Plant, Planted, RuleTester,
    Searched, Spent, Tested, Verdict, Visibility, local_rules, matched,
};
pub use timings::{FixTimings, Timings};
