//! The chain of runs of an agent, applied one at a time. Each run is judged
//! over the state the runs before it left, and undone by itself: when the
//! commands of `[fix] verify` fail, the newest run goes first, and then the
//! one before it, until they pass. What a run was applied over is checked
//! before it is, because it was made over the texts the earlier runs left.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
    time::Instant,
};

use lighthouse_model::Fingerprint;
use lighthouse_protocol::hash;

use super::{
    super::model::{Class, Event},
    super::propose::Proposal,
    super::{DeclinedFix, FixedBy, PreviewedFix},
    Orchestrator, Previewable,
};
use crate::{Outcome, Overlays};

/// The state of a run at a point: its texts, the first text of every file it
/// changed, its rounds and how many fixes it had applied.
pub(super) struct Mark {
    pub(super) overlays: Overlays,
    pub(super) original: BTreeMap<PathBuf, (String, String)>,
    pub(super) rounds: usize,
    applied: usize,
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
        self.applied.iter().any(|a| a.fixer == FixedBy::Model)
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
        let root = &self.proposer.engine.ws.root;
        p.bases.iter().find_map(|(file, base)| {
            let now = self
                .overlays
                .get(file)
                .cloned()
                .or_else(|| fs::read_to_string(root.join(file)).ok());
            now.is_none_or(|text| hash::sha256(&text) != *base)
                .then(|| file.display().to_string())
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
            .filter(|a| a.fixer == FixedBy::Model)
            .filter_map(|a| links.get(&a.fingerprint))
            .max()
            .copied();
        let Some((newest, mark)) = newest.and_then(|n| Some((n, marks.get(&n)?))) else {
            return false;
        };
        self.overlays.clone_from(&mark.overlays);
        self.original.clone_from(&mark.original);
        let (undone, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.applied)
            .into_iter()
            .partition(|a| a.fixer == FixedBy::Model && links.get(&a.fingerprint) == Some(&newest));
        self.applied = rest;
        self.forget_follow_ups(mark.applied);
        let reason = format!("rolled back: {why}");
        for fix in &undone {
            self.previewable.remove(&fix.fingerprint);
            self.proposer
                .note_model(&fix.rule_id, Event::Declined(Class::RolledBack));
            if let Some(finding) = outcome
                .diagnostics
                .iter()
                .find(|d| d.fingerprint == fix.fingerprint)
            {
                self.declined.insert(
                    fix.fingerprint.clone(),
                    DeclinedFix {
                        fingerprint: fix.fingerprint.clone(),
                        rule_id: fix.rule_id.clone(),
                        file: finding.file.clone(),
                        line: finding.span.start.line,
                        reason: reason.clone(),
                    },
                );
            }
        }
        let files: Vec<String> = undone
            .iter()
            .flat_map(|fix| &fix.files)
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
            at <= applied || !a.follow_up
        });
    }

    /// Puts the run back as it was at `mark`, before the fixes the run may not
    /// write, and moves every fix applied since from applied to previews: the
    /// texts that made them applied are gone. A fix of which no preview could
    /// be made is declined: a fix that was verified is applied, previewed or
    /// declined, never lost, and never applied over texts that are not there.
    pub(super) fn withdraw(&mut self, mark: Mark) {
        self.forget_follow_ups(mark.applied);
        (self.overlays, self.original, self.rounds) = (mark.overlays, mark.original, mark.rounds);
        let withheld = self.applied.split_off(mark.applied);
        // The findings each change is for.
        let mut shared: BTreeMap<Fingerprint, Vec<Fingerprint>> = BTreeMap::new();
        for fix in &withheld {
            let findings = shared.entry(fix.fix.clone()).or_default();
            findings.push(fix.fingerprint.clone());
        }
        for fix in withheld {
            let model = fix.fixer == FixedBy::Model;
            match self.previewable.remove(&fix.fingerprint) {
                Some(Previewable {
                    proposal,
                    shown: Ok(preview),
                }) => {
                    if model {
                        self.proposer.note_model(&fix.rule_id, Event::Previewed);
                    }
                    self.proposer.keep(&proposal);
                    let Some(preview) = preview else { continue };
                    let findings = &shared[&fix.fix];
                    // The application names them all, as that of a run does.
                    let mut batch = proposal.batch;
                    let others = findings.iter().filter(|f| !batch.contains(f));
                    batch.extend(others.cloned().collect::<Vec<_>>());
                    self.previews.push(PreviewedFix {
                        findings: findings.len(),
                        rule_id: fix.rule_id,
                        fixer: fix.fixer,
                        preview,
                        bases: proposal.bases,
                        batch,
                    });
                }
                Some(Previewable {
                    shown: Err(declined),
                    ..
                }) => {
                    if model {
                        self.proposer
                            .note_model(&declined.rule_id, Event::Declined(Class::RolledBack));
                    }
                    self.declined.insert(declined.fingerprint.clone(), declined);
                }
                None => {
                    self.declined.insert(
                        fix.fingerprint.clone(),
                        DeclinedFix {
                            fingerprint: fix.fingerprint,
                            rule_id: fix.rule_id,
                            file: fix.files.first().cloned().unwrap_or_default(),
                            line: 0,
                            reason: "left for review: the run does not write it".to_owned(),
                        },
                    );
                }
            }
        }
    }
}
