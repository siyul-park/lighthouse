//! What an incomplete analysis refuses. A fix is refused only when the
//! analysis it rests on has an incomplete part: a file it edits, or a file the rule that
//! found its finding read, lies in the incomplete scope. An incomplete part with a path
//! covers that file; an incomplete part of a provider without one covers the files of that
//! provider; an incomplete part of neither covers everything. A rule the graph holds no
//! reads of rests on the whole analysis.

use std::path::Path;

use lighthouse_model::{Incomplete, ucm::Model};

use super::{super::propose::Proposal, reads};
use crate::{Engine, Outcome};

/// Why the analysis of `outcome` is too incomplete for `proposal`, if it is.
pub(super) fn refusal(engine: &Engine, outcome: &Outcome, proposal: &Proposal) -> Option<String> {
    if outcome.incomplete.is_empty() {
        return None;
    }
    let Some(mut read) = reads::files(engine, (&proposal.rule_id, &proposal.file), None) else {
        return outcome.incomplete.first().map(describe);
    };
    read.extend(proposal.files.iter().cloned());
    outcome
        .incomplete
        .iter()
        .find(|part| read.iter().any(|file| covers(engine, outcome, part, file)))
        .map(describe)
}

fn covers(engine: &Engine, outcome: &Outcome, part: &Incomplete, file: &Path) -> bool {
    if let Some(path) = &part.path {
        return path == file;
    }
    let Some(provider) = &part.provider else {
        return true;
    };
    outcome
        .project
        .file(file)
        .and_then(|f| engine.language(&f.lang))
        .is_some_and(|language| language.manifest().id == *provider)
}

fn describe(part: &Incomplete) -> String {
    format!(
        "the analysis is incomplete ({}{}{}), so the fix was not made",
        part.provider
            .as_ref()
            .map_or(String::new(), |p| format!("{p}: ")),
        part.path
            .as_ref()
            .map_or(String::new(), |p| format!("{}: ", p.display())),
        part.reason
    )
}
