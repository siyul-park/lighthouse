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

pub use engine::{
    CommandModels, Conflicts, Contradicted, Contradictions, EXIT_INCOMPLETE, Engine, Environment,
    FailOn, Found, Gaps, ModelOptions, Nogood, NogoodKind, Orders, Outcome, Overlays, Place, Run,
    active, is_unjudged_notice,
};
pub use error::Error;
pub use fix::{
    AppliedFix, BatchTrace, DeclinedFix, EditUsage, FileChange, FixBinding, FixPlan, FixReport,
    FixRun, FixedBy, MAX_ROUNDS, ModelCounts, PreviewedFix, ToolCounts, brief, unified_diff,
};
pub use tester::{
    Alphabet, Arrangement, Basis, Bounded, Cell, Contradiction, Decl, Edge, ExampleRun, Flagged,
    Forced, Hit, Incomplete, Interference, Kind, Language, MAX_BOUND, Matched, Oracle, Plant,
    Planted, Relation, RuleTester, Scratch, Searched, Shape, Single, Spent, Tested, Unit, Verdict,
    Visibility, Witness, enumerate, local_rules, matched,
};
pub use timings::{Detect, FixTimings, Timings};
