//! What an incomplete analysis refuses, and which of it a fix run lists.
//!
//! A fix is refused only when the
//! analysis it rests on has an incomplete part: a file it edits, or a file the rule that
//! found its finding read, lies in the incomplete scope. An incomplete part with a path
//! covers that file; an incomplete part of a provider without one covers the files of that
//! provider; an incomplete part of neither covers everything. A rule the graph holds no
//! reads of rests on the whole analysis.
//!
//! A run lists a part of no rule, and one that refused a fix, always. A part
//! of one rule it lists when the run was asked about that rule, or about a
//! rule that judges directives (which may name any rule). Of another rule it
//! lists a part that leaves it open what the fixes bring: one of no file, of
//! a file they change or that refers to one, or of a rule that reads the
//! project.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use lighthouse_model::{Incomplete, ucm::Model};

use super::{super::propose::Proposal, Orchestrator, blame::Blame, reads};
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
        part.reason
    )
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

impl<'e> Orchestrator<'e> {
    /// The incomplete parts the run lists, of those its checks gathered;
    /// `outcome` is the last check, and the fixes changed the files `written`
    /// and left previews of others.
    pub(super) fn listed(&mut self, outcome: &Outcome, written: &[PathBuf]) -> Vec<Incomplete> {
        let previewed = self.previews.iter().flat_map(|fix| &fix.preview.files);
        let changed: Vec<PathBuf> = written
            .iter()
            .cloned()
            .chain(previewed.map(|file| PathBuf::from(&file.path)))
            .collect();
        let asked = self.asked();
        let engine = self.proposer.engine;
        let blame = Blame::new(engine, (outcome, outcome), &changed);
        std::mem::take(&mut self.incomplete)
            .into_iter()
            .filter(|(part, owner)| {
                let (Some(rule), Some(asked)) = (owner, &asked) else {
                    return true;
                };
                asked.contains(rule.as_str())
                    || !changed.is_empty()
                        && part.path.as_ref().is_none_or(|path| {
                            changed.contains(path)
                                || engine
                                    .registry
                                    .rule(rule)
                                    .is_some_and(|rule| rule.reads_project())
                                || !blame.reaching(path).is_empty()
                        })
            })
            .map(|(part, _)| part)
            .collect()
    }

    /// The rules the run was asked about: those it names, else those of the
    /// findings it names. `None` for every rule, which is also what a run asks
    /// about when a finding it names was not found (its rule may be what did
    /// not finish), or when a rule it asks about judges directives.
    fn asked(&self) -> Option<BTreeSet<&'e str>> {
        let (engine, run) = (self.proposer.engine, self.proposer.run);
        let asked: BTreeSet<&str> = if !run.rules.is_empty() {
            run.rules.iter().map(String::as_str).collect()
        } else if run.fingerprints.is_empty() {
            return None;
        } else {
            let found = &run.initial.as_ref()?.diagnostics;
            run.fingerprints
                .iter()
                .map(|prefix| {
                    found
                        .iter()
                        .find(|d| d.fingerprint.as_str().starts_with(prefix))
                        .map(|d| d.rule_id.as_str())
                })
                .collect::<Option<_>>()?
        };
        let judges = |id: &&str| {
            engine
                .registry
                .rule(id)
                .is_some_and(|rule| rule.after_suppression())
        };
        (!asked.iter().any(judges)).then_some(asked)
    }
}
