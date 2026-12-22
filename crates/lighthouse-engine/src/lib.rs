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
    CommandModels, Contradicted, ContradictionSearch, Contradictions, EXIT_INCOMPLETE, Engine,
    Environment, FailOn, Found, Gaps, ModelOptions, Orders, Outcome, Overlays, Place, Run, active,
    is_unjudged_notice,
};
pub use error::Error;
pub use fix::{
    AppliedFix, BatchTrace, DeclinedFix, EditUsage, FileChange, FixBinding, FixPlan, FixReport,
    FixRun, FixedBy, MAX_ROUNDS, ModelCounts, PreviewedFix, ToolCounts, brief, unified_diff,
};
pub use tester::{
    Arrangement, Basis, Bounded, Cell, Contradiction, Decl, Edge, ExampleRun, Flagged, Forced, Hit,
    Incomplete, Interference, Kind, Matched, Oracle, Plant, Planted, Relation, RuleTester,
    Searched, Shape, Single, Spent, Tested, Verdict, Visibility, Witness, local_rules, matched,
};
pub use timings::{Detect, FixTimings, Timings};
