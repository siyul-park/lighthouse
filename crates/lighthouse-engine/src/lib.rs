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
    CommandModels, Conflicts, Contradicted, EXIT_INCOMPLETE, Engine, Environment, FailOn, Gaps,
    ModelOptions, Nogood, NogoodKind, Orders, Outcome, Overlays, Place, Run, active,
    is_unjudged_notice,
};
pub use engine::{Contradictions, Found};
pub use error::Error;
pub use fix::{
    AppliedFix, BatchTrace, DeclinedFix, FixBinding, FixPlan, FixReport, FixRun, FixedBy,
    MAX_ROUNDS, ModelCounts, PreviewedFix, ToolCounts, brief, unified_diff,
};
pub use fix::{EditUsage, FileChange};
pub use tester::{Arrangement, Contradiction, Incomplete, Relation, Shape, Single, Witness};
pub use tester::{
    Basis, Bounded, Cell, Decl, Edge, ExampleRun, Flagged, Forced, Hit, Interference, Kind,
    Matched, Oracle, Plant, Planted, RuleTester, Searched, Spent, Tested, Verdict, Visibility,
    local_rules, matched,
};
pub use timings::Detect;
pub use timings::{FixTimings, Timings};
