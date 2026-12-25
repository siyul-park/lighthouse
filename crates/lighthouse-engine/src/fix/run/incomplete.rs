//! What an incomplete analysis refuses, and which of it a fix run lists.
//!
//! A fix is refused only when the
//! analysis it rests on has an incomplete part: a file it edits, or a file the rule that
//! found its finding read, lies in the incomplete scope. An incomplete part with a path
//! covers that file; an incomplete part of a provider without one covers the files of that
//! provider; an incomplete part of neither covers everything. A rule the graph holds no
//! reads of rests on the whole analysis.
//!
//! A run that changed or previewed anything lists every part: every rule took
//! part in proving the change. One that changed nothing leaves out the part of
//! a rule it was not asked about, unless that part refused a fix or a rule
//! asked about judges directives, which may name any rule.

use std::path::Path;

use lighthouse_model::{Incomplete, ucm::CodeModel};

use super::{super::propose::Proposal, Orchestrator, reads};
use crate::{Engine, Outcome};

/// Why the analysis of `outcome` is too incomplete for `proposal`, if it is.
pub(super) fn refusal<'a>(
    engine: &Engine,
    outcome: &'a Outcome,
    proposal: &Proposal,
) -> Option<&'a Incomplete> {
    if outcome.incomplete.is_empty() {
        return None;
    }
    let Some(mut read) = reads::files(engine, (&proposal.rule_id, &proposal.file), None) else {
        return outcome.incomplete.first();
    };
    read.extend(proposal.files.iter().cloned());
    outcome
        .incomplete
        .iter()
        .find(|part| read.iter().any(|file| covers(engine, outcome, part, file)))
}

pub(super) fn describe(part: &Incomplete) -> String {
    format!(
        "the analysis is incomplete ({}{}{}), so the fix was not made",
        part.provider
            .as_ref()
            .map_or(String::new(), |p| format!("{p}: ")),
        part.path
            .as_ref()
            .map_or(String::new(), |p| format!("{}: ", p.display())),
        part.message()
    )
}

impl Orchestrator<'_> {
    /// The incomplete parts the run lists, of those its checks gathered;
    /// `changed` says whether it changed or previewed anything.
    pub(super) fn listed(&mut self, changed: bool) -> Vec<Incomplete> {
        let parts = std::mem::take(&mut self.incomplete).into_iter();
        let (engine, asked) = (self.proposer.engine, &self.proposer.run.rules);
        let judges = |id: &String| {
            engine
                .registry
                .checker(id)
                .is_some_and(|rule| rule.after_suppression())
        };
        if changed || asked.is_empty() || asked.iter().any(judges) {
            return parts.collect();
        }
        parts
            .filter(|part| {
                part.rule.as_ref().is_none_or(|rule| asked.contains(rule))
                    || self.refused.contains(part)
            })
            .collect()
    }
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
        .and_then(|f| engine.registry.language(&f.language))
        .is_some_and(|language| language.provider.manifest().id == *provider)
}
