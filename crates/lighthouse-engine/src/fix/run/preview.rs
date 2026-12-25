//! The verification of the fixes the run may not write. They are checked over
//! the state the rounds left, in groups whose edits do not overlap, each group
//! by one check of the project. A fix is applied later by itself, so a group
//! is accepted whole only when that cannot differ from its fixes taken one at
//! a time: none of its files is edited by two of its fixes, or all of its
//! fixes stand applied with no safe follow-up reported. A group that is not
//! accepted whole says what it spoiled: the fixes that did not stand and those
//! that edit a file with a follow-up. These are judged by themselves, one fix
//! at a time, and the others, which the trial cannot have spoiled, are tried
//! again as a group; a group that names no fix is halved.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use lighthouse_model::Fingerprint;

use super::{
    super::DeclinedFix,
    super::propose::{Change, Proposal},
    Orchestrator,
    chain::Mark,
    rollback::kept_proposals,
};
use crate::{Error, Outcome};

/// The state of a run before a group is tried, to put back what is not kept.
struct Trial {
    mark: Mark,
    declined: BTreeMap<Fingerprint, DeclinedFix>,
    notices: usize,
}

impl Orchestrator<'_> {
    /// Verifies the `withheld` fixes the run may not write, over the state the
    /// rounds left, and reports those the checks accept as previews. The texts
    /// are left as they were.
    pub(super) fn preview(
        &mut self,
        outcome: &Outcome,
        withheld: Vec<Proposal>,
    ) -> Result<(), Error> {
        for group in layers(withheld) {
            self.preview_group(outcome, group)?;
        }
        Ok(())
    }

    /// Verifies the changes of `group`.
    fn preview_group(&mut self, outcome: &Outcome, group: Vec<Change>) -> Result<(), Error> {
        let trial = self.begin();
        let proposals: Vec<Proposal> = group.iter().flat_map(Change::all).cloned().collect();
        let wanted: BTreeSet<Fingerprint> =
            proposals.iter().map(|p| p.fingerprint.clone()).collect();
        self.apply_round(outcome, proposals, self.rounds + 1)?;
        if files_unshared(&group) || self.standing_whole(&trial, &wanted) {
            self.withdraw(trial.mark);
            return Ok(());
        }
        let implicated = self.implicated(&trial, &group);
        self.rewind(trial);
        // What the trial spoiled is tried by itself; the rest, which it
        // cannot have spoiled, once more as a group. Without a culprit the
        // group is halved.
        let (alone, rest): (Vec<_>, Vec<_>) = group
            .into_iter()
            .partition(|change| change.all().any(|p| implicated.contains(&p.fingerprint)));
        let mut parts = vec![rest];
        parts.extend(alone.into_iter().map(|change| vec![change]));
        if implicated.is_empty() {
            let half = parts[0].len() / 2;
            let second = parts[0].split_off(half);
            parts.push(second);
        }
        for part in parts.into_iter().filter(|part| !part.is_empty()) {
            self.preview_group(outcome, part)?;
        }
        Ok(())
    }

    /// The fixes of `group` the trial since `trial` spoiled: those that did not
    /// stand, and those that edit a file a follow-up was reported in, which
    /// belongs to no one of the fixes that edit it.
    fn implicated(&self, trial: &Trial, group: &[Change]) -> BTreeSet<Fingerprint> {
        let since = &self.applied[trial.mark.applied..];
        let standing: BTreeSet<&Fingerprint> = since
            .iter()
            .filter(|a| !a.report.follow_up)
            .map(|a| &a.report.fingerprint)
            .collect();
        let followed: BTreeSet<&PathBuf> = since
            .iter()
            .filter(|a| a.report.follow_up)
            .flat_map(|a| &a.report.files)
            .collect();
        group
            .iter()
            .flat_map(Change::all)
            .filter(|p| {
                !standing.contains(&p.fingerprint) || p.files.iter().any(|f| followed.contains(f))
            })
            .map(|p| p.fingerprint.clone())
            .collect()
    }

    fn begin(&self) -> Trial {
        Trial {
            mark: self.mark(),
            declined: self.declined.clone(),
            notices: self.notices.len(),
        }
    }

    /// Whether every fix of `wanted` stands applied since `trial`, none of the
    /// reported fixes being a follow-up.
    fn standing_whole(&self, trial: &Trial, wanted: &BTreeSet<Fingerprint>) -> bool {
        let since = &self.applied[trial.mark.applied..];
        since.len() == wanted.len()
            && since
                .iter()
                .all(|a| !a.report.follow_up && wanted.contains(&a.report.fingerprint))
    }

    /// Puts the run back as it was at `trial`, as if the group was not tried.
    fn rewind(&mut self, trial: Trial) {
        self.restore(trial.mark);
        self.notices.truncate(trial.notices);
        self.declined = trial.declined;
    }
}

/// `proposals` in order, in groups of changes in which no edit overlaps
/// another of the group.
fn layers(mut proposals: Vec<Proposal>) -> Vec<Vec<Change>> {
    proposals.sort_by_key(|p| std::cmp::Reverse(p.priority));
    let mut groups = Vec::new();
    while !proposals.is_empty() {
        let (kept, dropped) = kept_proposals(proposals);
        groups.push(kept);
        proposals = dropped;
    }
    groups
}

/// Whether no file is edited by two of `group`.
fn files_unshared(group: &[Change]) -> bool {
    let mut seen = BTreeSet::new();
    group
        .iter()
        .all(|change| change.proposal.files.iter().all(|f| seen.insert(f)))
}

#[cfg(test)]
mod tests;
