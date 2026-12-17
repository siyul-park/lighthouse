//! The operations every Lighthouse frontend shares: loading a project, running
//! a check and remembering it, recording judgments, testing and
//! authoring rules, validating spec documents, and writing
//! the agent skill. The CLI, the MCP server and
//! the agent hooks only parse their own input and print the results of these.

mod authoring;
mod check;
mod cofiring;
mod contradictions;
mod convert;
mod descriptor;
mod docs;
mod examples;
mod extends;
mod findings;
mod generated;
mod git;
mod patch;
mod permit;
mod project;
mod rules;
mod scope;
mod selector;
mod suppress;
mod validate;
mod warm;
mod why;

pub mod ask;
pub mod baseline;
pub mod consistency;
pub mod environment;
pub mod fix;
pub mod model;
pub mod review;
pub mod signal;

pub use authoring::{Authored, create_rule, replace_rule};
pub use check::{CheckReport, CheckRequest, Checked, RunStatus, Summary, check};
pub use cofiring::{Cofire, MIN_SHARE, MIN_SUBJECTS, cofiring, likely_implied_by};
pub use convert::{Conversion, Converted, Kept, convert};
pub use descriptor::Fixing;
pub use docs::{configured_docs, contained};
pub use extends::{AUTHORING, Extended, ensure_extends};
pub use findings::Remembered;
pub use generated::{pack_docs, schema_of, schemas, skill_for};
pub use git::head;
pub use lighthouse_engine::{FailOn, ModelOptions, Overlays, Timings, cache};
pub use lighthouse_model::schema_file;
pub use lighthouse_model::{AgentKind, Attribution, Judgment, Severity};
pub use lighthouse_report::docs::{AGENT_LOOP, DOCS_DIR, NOTICE, SKILL_MARKER};
pub use lighthouse_spec::{FILE_NAME, local_dir};
pub use project::{DEFAULT_CONFIG, Session, catalog_at, config_file, project_root};
pub use rules::{
    RuleRow, RuleTest, TestTimings, active_rules, catalog_index, config_summary, explain,
    rule_rows, rule_text, test_rules,
};
pub use scope::{changed, since};
pub(crate) use selector::Selector;
pub use validate::{Problem, Validated, validate_paths};
pub use warm::Warm;

/// Directories no search for files enters.
pub use lighthouse_model::Result;

use lighthouse_checks::Composition;
use lighthouse_plugin::{Plugin, Registry};

/// The registry of the CEL libraries the tool bundles: the one plugin the
/// composition root registers, which the checks take as given.
pub(crate) fn libraries() -> Result<Registry> {
    let plugin = lang_cel::Cel::new();
    let mut registry = Registry::default();
    registry
        .register(&plugin)
        .map_err(|e| format!("the `{}` plugin: {e}", plugin.manifest().id))?;
    Ok(registry)
}

/// The CEL environment of the bundled libraries: built at the composition
/// root every way into the session goes through before a rule is read,
/// and passed on from there.
pub(crate) fn compose() -> Result<Composition> {
    lighthouse_checks::compose(&libraries()?).map_err(Into::into)
}
