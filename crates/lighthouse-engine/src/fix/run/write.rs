//! The text of a round and its landing on disk: the formatted candidates, and
//! the verified result written in two phases.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
    time::Instant,
};

use lighthouse_model::{Fingerprint, write_atomic, write_atomic_guarded};

use lighthouse_protocol::hash;

use super::{
    super::edits::{TextEdit, apply},
    super::lower::Sources,
    super::model::{self, Class, Event},
    super::propose::Proposal,
    super::{AppliedFix, DeclinedFix, EditUsage, FileChange, FixReport, FixedBy},
    Applied, Orchestrator,
};
use crate::{Error, Outcome};

/// What became of the findings given to a model by rule, the requests that
/// went to it, their cost, and the runs of an agent that edits.
type ModelCounts = (
    BTreeMap<String, crate::ModelCounts>,
    lighthouse_model::Usage,
    Option<EditUsage>,
);

/// What a round did to the files its proposals touch.
#[derive(Default)]
pub(super) struct Round {
    /// The new text of every file whose text changed.
    pub(super) texts: BTreeMap<PathBuf, String>,
    /// Their text before the round.
    pub(super) bases: BTreeMap<PathBuf, String>,
    /// Files the edits left as they were.
    pub(super) unchanged: BTreeSet<PathBuf>,
    /// Files whose edits could not be applied.
    pub(super) failed: BTreeMap<PathBuf, String>,
}

impl Orchestrator<'_> {
    /// Writes the changed files after the last round was verified, in two
    /// phases. First every file's hash is checked against what the run read, and
    /// a fix that spans a file that changed is skipped as a whole, before
    /// anything is written. Then each file is written atomically (containment
    /// and the hash are checked again right before the rename); if a write
    /// fails, the files already written are put back and nothing counts as
    /// applied. A dry run writes nothing.
    pub(super) fn write(mut self, outcome: Result<Outcome, Error>) -> Result<FixReport, Error> {
        let outcome = outcome?;
        let started = Instant::now();
        let changed: Vec<PathBuf> = self
            .overlays
            .iter()
            .filter(|(path, text)| {
                self.original
                    .get(*path)
                    .is_some_and(|(first, _)| first != *text)
            })
            .map(|(path, _)| path.clone())
            .collect();
        let mut skipped: BTreeMap<PathBuf, String> = BTreeMap::new();
        if !self.proposer.run.dry_run {
            for path in &changed {
                let (_, hash) = &self.original[path];
                match fs::read_to_string(self.proposer.engine.ws.root.join(path)) {
                    Ok(now) if hash::sha256(&now) == *hash => {}
                    Ok(_) => {
                        skipped.insert(path.clone(), "changed concurrently".to_owned());
                    }
                    Err(e) => {
                        skipped.insert(path.clone(), format!("cannot be read: {e}"));
                    }
                }
            }
            self.skip_whole_fixes(&mut skipped);
            if let Some((failed, why)) = self.write_all(&changed, &skipped, &outcome) {
                for path in &changed {
                    skipped.insert(path.clone(), format!("was not written ({failed}: {why})"));
                }
            }
        }
        let written: Vec<&PathBuf> = changed
            .iter()
            .filter(|p| !skipped.contains_key(*p))
            .collect();
        let changes = written
            .iter()
            .map(|path| FileChange {
                path: (*path).clone(),
                before: self.original[*path].0.clone(),
                after: self.overlays[*path].clone(),
            })
            .collect();
        for (path, why) in &skipped {
            self.notices
                .push(format!("{} was not written: {why}", path.display()));
        }
        let (kept, undone): (Vec<Applied>, Vec<Applied>) = std::mem::take(&mut self.applied)
            .into_iter()
            .partition(|a| !a.report.files.iter().any(|f| skipped.contains_key(f)));
        let kept: Vec<AppliedFix> = kept.into_iter().map(|a| a.report).collect();
        for fix in undone
            .iter()
            .map(|a| &a.report)
            .filter(|a| a.fixer == FixedBy::Model)
        {
            self.proposer
                .note_model(&fix.rule_id, Event::Declined(Class::RolledBack));
        }
        // A finding that could not be asked about is still there.
        let still: BTreeSet<&Fingerprint> = outcome
            .diagnostics
            .iter()
            .chain(model::unasked(&outcome))
            .map(|d| &d.fingerprint)
            .collect();
        self.declined
            .retain(|fingerprint, _| still.contains(fingerprint));
        // A follow-up is not for a finding of the user: nothing is left to decline.
        for Applied {
            report: fix,
            proposal,
        } in undone.into_iter().filter(|a| !a.report.follow_up)
        {
            let why = fix
                .files
                .iter()
                .find_map(|f| skipped.get(f))
                .cloned()
                .unwrap_or_default();
            self.declined.insert(
                fix.fingerprint.clone(),
                DeclinedFix {
                    fingerprint: fix.fingerprint,
                    rule_id: fix.rule_id,
                    file: proposal.file,
                    line: proposal.line,
                    reason: format!("not written: the file {why}"),
                },
            );
        }
        self.note_unasked(&outcome, &changed);
        let (models, edited, model_edits) = self.model_counts(&kept);
        // The classification of every check of the run, and the agent.
        let budget = self.proposer.engine.binding.budget;
        self.notices.extend(self.tally.notices(budget));
        let asked = self.tally.usage();
        let usage = lighthouse_model::Usage {
            calls: asked.calls + edited.calls,
            cost: asked.cost + edited.cost,
        };
        self.notices.extend(self.proposer.finish_kept(&outcome));
        self.incomplete.extend(outcome.incomplete.iter().cloned());
        let proved = !written.is_empty() || !self.previews.is_empty();
        let incomplete = self.listed(proved);
        self.timings.write = started.elapsed();
        self.timings.command = self.proposer.command_time.get();
        Ok(FixReport {
            applied: kept,
            declined: self.declined.into_values().collect(),
            changes,
            rounds: self.rounds,
            notices: self.notices,
            incomplete,
            previews: self.previews,
            models,
            usage,
            model_edits,
            finished: outcome,
            timings: self.timings,
        })
    }

    /// Says how many subjects in the `changed` files no model could be asked
    /// about, of those the first check had an answer for or did not have.
    fn note_unasked(&mut self, outcome: &Outcome, changed: &[PathBuf]) {
        let before = self.unasked.take().unwrap_or_default();
        let new = model::unasked(outcome)
            .filter(|d| changed.contains(&d.file) && !before.contains(&d.fingerprint))
            .count();
        if new > 0 {
            self.notices.push(format!(
                "{new} subject(s) in the files the fix changed could not be asked about and are left to review"
            ));
        }
    }

    /// What became of the findings given to a model, by rule, with the
    /// requests that were made and what they cost, and the runs of an agent
    /// that edits; the fixes in `kept` were written. Empty when no model was
    /// asked.
    fn model_counts(&mut self, kept: &[AppliedFix]) -> ModelCounts {
        for fix in kept.iter().filter(|a| a.fixer == FixedBy::Model) {
            self.proposer.note_model(&fix.rule_id, Event::Applied);
        }
        match &self.proposer.models {
            Some(models) => {
                let (usage, took) = models.usage();
                self.notices.extend(models.finish());
                let edits = Some(EditUsage {
                    runs: usage.calls,
                    seconds: took.as_secs_f64(),
                    batches: models.traces(),
                });
                (models.account.counts(), usage, edits)
            }
            None => Default::default(),
        }
    }

    /// Adds to `skipped` every file of an applied fix that touches a skipped
    /// file: a fix that spans files is written whole or not at all.
    fn skip_whole_fixes(&self, skipped: &mut BTreeMap<PathBuf, String>) {
        loop {
            let mut grew = false;
            for fix in self.applied.iter().map(|a| &a.report) {
                let Some(why) = fix.files.iter().find_map(|f| skipped.get(f)).cloned() else {
                    continue;
                };
                for file in &fix.files {
                    if !skipped.contains_key(file) {
                        skipped.insert(file.clone(), format!("{why}, and a fix spans it"));
                        grew = true;
                    }
                }
            }
            if !grew {
                return;
            }
        }
    }

    /// Writes every changed file that is not skipped. On a failure the files
    /// already written are restored and the failing file and reason returned.
    fn write_all(
        &self,
        changed: &[PathBuf],
        skipped: &BTreeMap<PathBuf, String>,
        outcome: &Outcome,
    ) -> Option<(String, String)> {
        let root = &self.proposer.engine.ws.root;
        let sources = Sources::new(root, &outcome.project, &self.overlays);
        let mut done: Vec<&PathBuf> = Vec::new();
        for path in changed.iter().filter(|p| !skipped.contains_key(*p)) {
            let target = root.join(path);
            let (_, hash) = &self.original[path];
            let guard = || {
                sources.contain(path)?;
                match fs::read_to_string(&target) {
                    Ok(now) if hash::sha256(&now) == *hash => Ok(()),
                    _ => Err("changed concurrently".to_owned()),
                }
            };
            if let Err(e) = write_atomic_guarded(&target, &self.overlays[path], &guard) {
                for written in done {
                    let _ = write_atomic(&root.join(written), &self.original[written].0);
                }
                return Some((path.display().to_string(), e.to_string()));
            }
            done.push(path);
        }
        None
    }

    /// The new text of every file the kept proposals edit. Files whose edits
    /// cannot be applied are `failed`.
    pub(super) fn round(&self, kept: &[Proposal], before: &Outcome) -> Round {
        let sources = Sources::new(
            &self.proposer.engine.ws.root,
            &before.project,
            &self.overlays,
        );
        let mut by_file: BTreeMap<PathBuf, Vec<&TextEdit>> = BTreeMap::new();
        for edit in kept.iter().flat_map(|p| p.edits.iter()) {
            by_file.entry(edit.file.clone()).or_default().push(edit);
        }
        let mut out = Round::default();
        for (file, edits) in &by_file {
            let base = match sources.text(file) {
                Ok(base) => base,
                Err(why) => {
                    out.failed.insert(file.clone(), why);
                    continue;
                }
            };
            let analyzed = before.read.get(file);
            if analyzed.is_some_and(|hash| *hash != hash::sha256(base.as_bytes())) {
                out.failed
                    .insert(file.clone(), "changed concurrently".to_owned());
                continue;
            }
            let next = match apply(&base, edits) {
                Ok(next) if next == *base => {
                    out.unchanged.insert(file.clone());
                    continue;
                }
                Ok(next) => next,
                Err(why) => {
                    out.failed.insert(file.clone(), why);
                    continue;
                }
            };
            out.bases.insert(file.clone(), (*base).clone());
            out.texts.insert(file.clone(), next);
        }
        out
    }
}
