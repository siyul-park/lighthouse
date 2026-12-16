//! The host side of mlops: the labels of a rule, the dataset they make,
//! the training of a model on it and the evaluation of a check against them.
//! What needs a project to run checks (a session) stays with the caller,
//! which hands over what the checks found.

mod artifact;
mod dataset;

pub mod attach;
pub mod eval;
pub mod labels;
pub mod metrics;
pub mod rebuild;
pub mod train;

use std::collections::BTreeMap;

use lighthouse_plugin::{RuleRef, Subject};

/// What a model is told of a rule by the language of the subject: the
/// reference of each language, and under the empty one the rule's own.
pub type References = BTreeMap<String, RuleRef>;

/// What a model is told of the rule when it judges `subject`: the reference of
/// the language of the subject, else the rule's own.
pub(crate) fn told<'r>(references: &'r References, subject: &Subject) -> &'r RuleRef {
    references
        .get(&subject.state.language)
        .or_else(|| references.get(""))
        .or_else(|| references.values().next())
        .expect("a rule has a reference")
}

/// The id of the rule the references are of.
pub(crate) fn rule_id(references: &References) -> &str {
    &told_any(references).id
}

fn told_any(references: &References) -> &RuleRef {
    references.values().next().expect("a rule has a reference")
}
