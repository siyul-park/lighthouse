//! The chain of runs of an agent, applied one at a time. Each run is judged
//! over the state the runs before it left, and undone by itself: when the
//! commands of `[fix] verify` fail, the newest run goes first, and then the
//! one before it, until they pass. What a run was applied over is checked
//! before it is, because it was made over the texts the earlier runs left.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    time::Instant,
};

use lighthouse_model::Fingerprint;

use super::{
    super::edits::moved,
    super::model::{Class, Event},
    super::propose::{Proposal, declining},
    super::{FixedBy, PreviewedFix},
    Applied, Orchestrator,
};
use crate::{Outcome, Overlays};

/// The state of a run at a point: its texts, the first text of every file it
/// changed, its rounds and how many fixes it had applied.
pub(super) struct Mark {
    pub(super) overlays: Overlays,
    pub(super) original: BTreeMap<PathBuf, String>,
    pub(super) rounds: usize,
    pub(super) applied: usize,
}

/// The fixes of a pass by the link of the chain that made them.
pub(super) type Links = BTreeMap<Fingerprint, usize>;

impl Orchestrator<'_> {
    pub(super) fn mark(&self) -> Mark {
        Mark {
            overlays: self.overlays.clone(),
            original: self.original.clone(),
            rounds: self.rounds,
            applied: self.applied.len(),
        }
    }

    /// Whether a fix by a model stands.
    pub(super) fn has_model_fix(&self) -> bool {
        self.applied
            .iter()
            .any(|a| a.report.fixer == FixedBy::Model)
    }

    /// The proposals of one link of the chain, less those made over texts that
    /// are no longer there, which are declined: an earlier link was not
    /// kept, or the files changed under it.
    pub(super) fn made_over_standing(&mut self, link: Vec<Proposal>) -> Vec<Proposal> {
        let mut fresh = Vec::new();
        for p in link {
            let Some(file) = self.stale_file(&p) else {
                fresh.push(p);
                continue;
            };
            let reason = format!(
                "`{file}` is not as the agent found it: an earlier edit of this pass was not kept"
            );
            self.proposer
                .note_model(&p.rule_id, Event::Declined(Class::Conflict));
            self.decline_proposal(&p, reason);
        }
        fresh
    }

    /// The first file `p` was made over that has another text now.
    fn stale_file(&self, p: &Proposal) -> Option<String> {
        p.bases.iter().find_map(|(file, base)| {
            moved(base, self.standing_text(file).as_deref()).then(|| file.display().to_string())
        })
    }

    /// Undoes the newest link of the chain among the fixes by a model that
    /// stand, and declines its findings with `why`. False when none stands.
    pub(super) fn roll_back_newest(
        &mut self,
        outcome: &Outcome,
        links: &Links,
        marks: &BTreeMap<usize, Mark>,
        why: &str,
    ) -> bool {
        let started = Instant::now();
        let undone = self.undo_newest(outcome, links, marks, why);
        self.timings.rollback += started.elapsed();
        undone
    }

    fn undo_newest(
        &mut self,
        outcome: &Outcome,
        links: &Links,
        marks: &BTreeMap<usize, Mark>,
        why: &str,
    ) -> bool {
        let newest = self
            .applied
            .iter()
            .filter(|a| a.report.fixer == FixedBy::Model)
            .filter_map(|a| links.get(&a.report.fingerprint))
            .max()
            .copied();
        let Some((newest, mark)) = newest.and_then(|n| Some((n, marks.get(&n)?))) else {
            return false;
        };
        self.overlays.clone_from(&mark.overlays);
        self.original.clone_from(&mark.original);
        let (undone, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.applied)
            .into_iter()
            .partition(|a| {
                a.report.fixer == FixedBy::Model
                    && links.get(&a.report.fingerprint) == Some(&newest)
            });
        self.applied = rest;
        self.forget_follow_ups(mark.applied);
        let reason = format!("rolled back: {why}");
        for Applied { report: fix, .. } in &undone {
            self.proposer
                .note_model(&fix.rule_id, Event::Declined(Class::RolledBack));
            if let Some(finding) = outcome
                .diagnostics
                .iter()
                .find(|d| d.fingerprint == fix.fingerprint)
            {
                self.declined
                    .insert(fix.fingerprint.clone(), declining(finding, reason.clone()));
            }
        }
        let files: Vec<String> = undone
            .iter()
            .flat_map(|a| &a.report.files)
            .map(|f| f.display().to_string())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        self.notices
            .push(format!("rolled back {}: {why}", files.join(", ")));
        true
    }

    /// Drops the follow-ups reported after the first `applied` fixes: the
    /// texts they were made over are put back.
    fn forget_follow_ups(&mut self, applied: usize) {
        let mut at = 0;
        self.applied.retain(|a| {
            at += 1;
            at <= applied || !a.report.follow_up
        });
    }

    /// Puts the texts and the applied fixes of the run back as they were at
    /// `mark`; the fixes applied since.
    pub(super) fn restore(&mut self, mark: Mark) -> Vec<Applied> {
        (self.overlays, self.original, self.rounds) = (mark.overlays, mark.original, mark.rounds);
        self.applied.split_off(mark.applied)
    }

    /// Puts the run back as it was at `mark`, before the fixes the run may not
    /// write, and moves every fix applied since from applied to previews: the
    /// texts that made them applied are gone. A fix of which no preview could
    /// be made is declined: a fix that was verified is applied, previewed or
    /// declined, never lost, and never applied over texts that are not there.
    pub(super) fn withdraw(&mut self, mark: Mark) {
        let mut withheld = self.restore(mark);
        withheld.retain(|a| !a.report.follow_up);
        // The findings each change is for, and the changes with a preview.
        let mut shared: BTreeMap<usize, Vec<Fingerprint>> = BTreeMap::new();
        let mut shown = BTreeSet::new();
        for Applied { report, .. } in &withheld {
            let findings = shared.entry(report.fix).or_default();
            findings.push(report.fingerprint.clone());
            if report.preview.is_some() {
                shown.insert(report.fix);
            }
        }
        for Applied { report, proposal } in withheld {
            let model = report.fixer == FixedBy::Model;
            if !shown.contains(&report.fix) {
                if model {
                    self.proposer
                        .note_model(&report.rule_id, Event::Declined(Class::RolledBack));
                }
                self.decline_proposal(
                    &proposal,
                    "left for review: its change could not be shown as a preview".to_owned(),
                );
                continue;
            }
            if model {
                self.proposer.note_model(&report.rule_id, Event::Previewed);
            }
            self.proposer.keep(&proposal);
            let Some(preview) = report.preview else {
                continue;
            };
            self.previews.insert(
                (proposal.file, proposal.line, report.fingerprint),
                PreviewedFix {
                    rule_id: report.rule_id,
                    fixer: report.fixer,
                    preview,
                    bases: proposal.bases,
                    batch: shared[&report.fix].clone(),
                },
            );
        }
    }
}
