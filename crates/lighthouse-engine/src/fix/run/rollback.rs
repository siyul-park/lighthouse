//! A round's verdict: which proposals apply together, which got a file worse
//! and are rolled back whole, and what became of each.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    time::Instant,
};

use super::{
    super::edits::{TextEdit, keeps_declarations, overlap},
    super::model::{Class, Event, Verdict, judge},
    super::preview::preview_of,
    super::propose::{Change, Proposal},
    super::rewrite::standing_text,
    super::{AppliedFix, FixedBy},
    Applied, Orchestrator,
    blame::Blame,
    displaced::{displaced, moved_files, unordered},
    settle::{Joined, fold},
    write::Round,
};
use crate::{Error, Outcome};

impl Orchestrator<'_> {
    /// Applies what does not collide to the texts in memory, verifies them
    /// with a check over overlays, applies the safe fixes of what they
    /// introduced and drops what got worse. The check of the resulting state,
    /// when nothing was dropped.
    pub(super) fn apply_round(
        &mut self,
        before: &Outcome,
        proposals: Vec<Proposal>,
        round: usize,
    ) -> Result<Option<Outcome>, Error> {
        self.round = round;
        let started = Instant::now();
        let applied = self.apply_proposals(before, proposals, round);
        self.timings.apply += started.elapsed();
        applied
    }

    fn apply_proposals(
        &mut self,
        before: &Outcome,
        mut proposals: Vec<Proposal>,
        round: usize,
    ) -> Result<Option<Outcome>, Error> {
        // The higher priority wins a collision, and the order of the findings
        // breaks a tie (the sort is stable). Safety is no key: what the run
        // may not write was set apart before, and takes no span.
        proposals.sort_by_key(|p| Reverse(p.priority));
        let (kept, dropped) = kept_proposals(proposals);
        self.decline_dropped(&dropped);
        let (mut kept, scattered) = keeping_declarations(kept, |file| self.standing_text(file));
        for (proposal, why) in scattered {
            self.decline_proposal(&proposal, why);
        }
        let mut candidates = self.round(&kept, before);
        let mut failed = std::mem::take(&mut candidates.failed);
        let changed: Vec<PathBuf> = candidates.texts.keys().cloned().collect();
        // The candidates stand in for the disk while they are checked; the
        // texts they replace are kept to put back what is rolled back.
        let mut prior: BTreeMap<PathBuf, Option<String>> = std::mem::take(&mut candidates.texts)
            .into_iter()
            .map(|(file, text)| (file.clone(), self.overlays.insert(file, text)))
            .collect();
        let after = if failed.len() == kept.len() && changed.is_empty() {
            None
        } else {
            Some(self.recheck()?)
        };
        let (mut followed, mut joined) = (Vec::new(), Joined::default());
        // The index of the changed texts says what the moves did to their
        // files' symbols, before the safe fixes that follow touch them.
        let displaced = after.as_ref().map_or_else(BTreeMap::new, |run| {
            let projects = (&before.project, &run.project);
            let mut found = displaced(&moved_files(kept.iter().map(|c| &c.proposal)), projects);
            for (file, why) in unordered(&changed, projects) {
                found.entry(file).or_insert(why);
            }
            found
        });
        let after = match after {
            Some(run) => {
                let settled;
                let started = Instant::now();
                let outcome = self.settle(before, run, &changed, &kept);
                self.timings.settle += started.elapsed();
                (settled, followed, joined) = outcome?;
                fold(&mut kept, &self.overlays, &candidates.bases);
                Some(settled)
            }
            None => None,
        };
        let mut verdict = Verdict::default();
        // The files whose fixes answer the change are verified with it.
        let scope: Vec<PathBuf> = changed.iter().chain(joined.prior.keys()).cloned().collect();
        let mut narrowed = false;
        if let Some(after) = &after {
            let blame = Blame::new(self.proposer.engine, (before, after), &scope);
            failed.extend(worse(&blame));
            narrowed = blame.narrowed();
            for (file, why) in displaced {
                failed.entry(file).or_insert(why);
            }
            verdict = judge(&kept, before, after);
            failed.extend(verdict.files.clone());
        }
        prior.extend(joined.prior.clone());
        let (rolled, checked) = self.roll_back(
            before,
            (&scope, prior),
            (&kept, &joined),
            (failed, narrowed),
        )?;
        for (file, reason) in &rolled {
            self.note_rolled(file, reason, &kept, &joined);
        }
        // Before the texts of the round move on: a preview is of them.
        let stood = self.account(&kept, (&rolled, &verdict), &candidates, round);
        candidates.bases.extend(joined.bases.clone());
        for file in scope.iter().filter(|f| !rolled.contains_key(*f)) {
            self.original
                .entry(file.clone())
                .or_insert_with(|| candidates.bases.remove(file).unwrap_or_default());
        }
        if stood {
            self.rounds = round;
        }
        self.report_follow_ups(followed, (&kept, &joined), &rolled, round);
        Ok(if rolled.is_empty() {
            after
        } else {
            checked.filter(|_| stood)
        })
    }

    /// Puts back the texts `prior` holds of the files that got worse, `failed`
    /// and those that answer them. When a charge was narrowed to the nearest
    /// changed files, what is left of `scope` is checked and what that still
    /// charges goes too. What was rolled back and why, and the last such check
    /// that found nothing more.
    fn roll_back(
        &mut self,
        before: &Outcome,
        (scope, mut prior): (&[PathBuf], BTreeMap<PathBuf, Option<String>>),
        (kept, joined): (&[Change], &Joined),
        (mut failed, mut narrowed): (BTreeMap<PathBuf, String>, bool),
    ) -> Result<(BTreeMap<PathBuf, String>, Option<Outcome>), Error> {
        let mut rolled = BTreeMap::new();
        loop {
            for (file, reason) in close_over(kept, &joined.causes, failed) {
                if let Some(text) = prior.remove(&file) {
                    self.restore_text(&file, text);
                }
                rolled.entry(file).or_insert(reason);
            }
            let rest: Vec<PathBuf> = scope
                .iter()
                .filter(|f| !rolled.contains_key(*f))
                .cloned()
                .collect();
            if !narrowed || rest.is_empty() {
                return Ok((rolled, None));
            }
            let after = self.recheck()?;
            let blame = Blame::new(self.proposer.engine, (before, &after), &rest);
            failed = worse(&blame);
            narrowed = blame.narrowed();
            if failed.is_empty() {
                return Ok((rolled, Some(after)));
            }
        }
    }

    /// Says why `file` was rolled back and after the fixes of which rules: those
    /// that edit it, or the changed files it answers.
    fn note_rolled(&mut self, file: &Path, reason: &str, kept: &[Change], joined: &Joined) {
        let by = joined.rules_for(file, kept);
        let file = file.display();
        // A fix that stays is proposed again by the next round.
        let note = format!("rolled back {file}: {reason} (after the fixes of {by})");
        if !self.notices.contains(&note) {
            self.notices.push(note);
        }
    }

    /// Records what became of each proposal of the `kept` changes: applied,
    /// or declined with the reason. A change that the run may not write is
    /// shown once, for the first of its findings that stands, over the text
    /// the round changed, else the one that stands in; in a dry run every
    /// change is, because none is written. True when something stayed applied.
    fn account(
        &mut self,
        kept: &[Change],
        (rolled, verdict): (&BTreeMap<PathBuf, String>, &Verdict),
        round_texts: &Round,
        round: usize,
    ) -> bool {
        let mut any = false;
        for change in kept {
            let files = &change.proposal.files;
            let reason = match files.iter().find(|f| rolled.contains_key(*f)) {
                Some(file) => Some(verdict.own.get(&change.proposal.fingerprint).map_or_else(
                    || (Class::RolledBack, format!("rolled back: {}", rolled[file])),
                    Clone::clone,
                )),
                None if files.iter().all(|f| round_texts.unchanged.contains(f)) => {
                    Some((Class::Unchanged, "the fix changes nothing".to_owned()))
                }
                None => None,
            };
            // Those of them that are applied share the number of the change.
            self.changes += 1;
            let mut shown = false;
            for p in change.all() {
                let model = p.fixer == FixedBy::Model;
                // A finding the edit of a file did not fix is declined while
                // the edit stands for the others.
                let reason = verdict.own.get(&p.fingerprint).or(reason.as_ref());
                if let Some((class, reason)) = reason {
                    if model {
                        self.proposer
                            .note_model(&p.rule_id, Event::Declined(*class));
                    }
                    self.decline_proposal(p, reason.clone());
                    continue;
                }
                if model {
                    self.proposer.note_model(&p.rule_id, Event::Verified);
                }
                any = true;
                let preview = (!shown
                    && (self.proposer.run.dry_run || !self.proposer.permits(p.safety)))
                .then(|| {
                    preview_of(p, |file| {
                        let base = round_texts.bases.get(file).cloned();
                        base.or_else(|| self.standing_text(file))
                    })
                })
                .flatten();
                shown |= preview.is_some();
                self.applied.push(Applied {
                    report: AppliedFix {
                        fingerprint: p.fingerprint.clone(),
                        fix: self.changes,
                        rule_id: p.rule_id.clone(),
                        fixer: p.fixer.clone(),
                        description: p.description.clone(),
                        safety: p.safety,
                        files: files.clone(),
                        round,
                        preview,
                        follow_up: false,
                    },
                    proposal: p.clone(),
                });
            }
        }
        any
    }

    /// Declines the fixes by a model that collided with an earlier one of the
    /// round: they stand for nothing, and the user is told.
    fn decline_dropped(&mut self, dropped: &[Proposal]) {
        for p in dropped.iter().filter(|p| p.fixer == FixedBy::Model) {
            self.proposer
                .note_model(&p.rule_id, Event::Declined(Class::RolledBack));
            self.decline_proposal(
                p,
                "its edit collides with another fix of this round, which was kept".to_owned(),
            );
        }
    }

    /// The text `file` has now: the one that stands in for it, else the
    /// one on disk.
    pub(super) fn standing_text(&self, file: &Path) -> Option<String> {
        standing_text(&self.overlays, &self.proposer.engine.ws.root, file).ok()
    }

    pub(super) fn decline_proposal(&mut self, p: &Proposal, reason: String) {
        self.declined
            .insert(p.fingerprint.clone(), p.declined(reason));
    }
}

/// The files whose edits among `kept` are all of fixes that only move
/// declarations, and together would repeat or drop one, with why.
pub(super) fn scattering(
    kept: &[Change],
    text: impl Fn(&Path) -> Option<String>,
) -> BTreeMap<PathBuf, String> {
    let proposals = || kept.iter().map(|c| &c.proposal);
    let moved = moved_files(proposals());
    let mut by_file: BTreeMap<&PathBuf, Vec<&TextEdit>> = BTreeMap::new();
    for edit in proposals().flat_map(|p| p.edits.iter()) {
        if moved.contains(&edit.file) {
            by_file.entry(&edit.file).or_default().push(edit);
        }
    }
    by_file
        .into_iter()
        .filter_map(|(file, edits)| {
            let before = text(file)?;
            let why = keeps_declarations(&before, &edits).err()?;
            Some((file.clone(), why))
        })
        .collect()
}

/// Proposals in order as changes, dropping those that collide with an earlier
/// one. A proposal with exactly the edits of a kept one is part of its change.
/// The ones that collide are returned second.
pub(super) fn kept_proposals(proposals: Vec<Proposal>) -> (Vec<Change>, Vec<Proposal>) {
    // The order of the edits of each proposal by file and place, found once:
    // two proposals are the same when their edits are, in that order.
    let placed = |p: &Proposal| {
        let mut order: Vec<usize> = (0..p.edits.len()).collect();
        order.sort_by_key(|&n| {
            let e = &p.edits[n];
            (&e.file, e.range.start, e.range.end)
        });
        order
    };
    let mut kept: Vec<(Change, Vec<usize>)> = Vec::new();
    let mut dropped = Vec::new();
    for proposal in proposals {
        // The proposals of one node share their edits, which are equal without
        // being looked at.
        if let Some((same, _)) = kept
            .iter_mut()
            .find(|(k, _)| k.proposal.edits == proposal.edits)
        {
            same.others.push(proposal);
            continue;
        }
        let order = placed(&proposal);
        let same = kept.iter_mut().find(|(k, kept_order)| {
            kept_order.len() == order.len()
                && kept_order
                    .iter()
                    .zip(&order)
                    .all(|(&a, &b)| k.proposal.edits[a] == proposal.edits[b])
        });
        if let Some((same, _)) = same {
            same.others.push(proposal);
            continue;
        }
        let collides = proposal.edits.iter().any(|e| {
            kept.iter()
                .flat_map(|(k, _)| k.proposal.edits.iter())
                .any(|k| k.file == e.file && overlap(&k.range, &e.range))
        });
        if collides {
            dropped.push(proposal);
        } else {
            let change = Change {
                proposal,
                others: Vec::new(),
            };
            kept.push((change, order));
        }
    }
    (
        kept.into_iter().map(|(change, _)| change).collect(),
        dropped,
    )
}

/// The changed files whose check got worse: more findings of error or warn
/// severity for some rule in a file, wherever in it (a finding that moves to
/// another symbol of the file is not new, as `model::verify`'s `introduced`
/// counts it), or a new incomplete part in the analysis. A finding or an incomplete part that is new in
/// a file that was not changed is charged to the changed files it depends on
/// (see [`Blame`]); an incomplete part with no path condemns them all.
pub(super) fn worse(blame: &Blame<'_>) -> BTreeMap<PathBuf, String> {
    let (before, after) = blame.runs();
    let changed = blame.changed();
    let parts: BTreeSet<_> = before.incomplete.iter().collect();
    let mut bad: BTreeMap<PathBuf, String> = BTreeMap::new();
    let grown = blame.grown();
    // What a file owes to its own findings comes before what it is charged.
    for (file, rule) in &grown {
        if changed.iter().any(|c| c == file) {
            bad.entry(file.to_path_buf())
                .or_insert_with(|| format!("it introduced a finding of {rule}"));
        }
    }
    for (file, rule) in &grown {
        if changed.iter().any(|c| c == file) {
            continue;
        }
        for cause in blame.charged(file, rule) {
            bad.entry(cause.clone()).or_insert_with(|| {
                format!("it introduced a finding of {rule} in {}", file.display())
            });
        }
    }
    let mut everyone: Option<String> = None;
    for part in after.incomplete.iter().filter(|g| !parts.contains(g)) {
        match &part.path {
            Some(path) if changed.contains(path) => {
                bad.entry(path.clone()).or_insert_with(|| {
                    format!("the file is no longer fully analyzed: {}", part.message())
                });
            }
            // A file nobody changed is no one's doing but that of the changed
            // files it has a reference to.
            Some(path) => {
                for cause in blame.reaching(path) {
                    bad.entry(cause.clone()).or_insert_with(|| {
                        format!(
                            "the analysis became incomplete: {}: {}",
                            path.display(),
                            part.message()
                        )
                    });
                }
            }
            None => {
                everyone.get_or_insert_with(|| {
                    format!("the analysis became incomplete: {}", part.message())
                });
            }
        }
    }
    if let Some(reason) = everyone {
        for file in changed {
            bad.entry(file.clone()).or_insert_with(|| reason.clone());
        }
    }
    bad
}

/// `failed` plus the files that go with them, and only those: every file that
/// shares a proposal with a failed one (a fix that spans files is undone as a
/// whole), and every dependent of `blamed` (a file only the safe fixes of a
/// change reached, with the changed files it answers) one of whose causes
/// failed. Fixes that share no file and no cause stay.
pub(super) fn close_over(
    kept: &[Change],
    blamed: &BTreeMap<PathBuf, BTreeSet<PathBuf>>,
    mut failed: BTreeMap<PathBuf, String>,
) -> BTreeMap<PathBuf, String> {
    loop {
        let mut grew = false;
        let groups = kept
            .iter()
            .map(|change| (change.proposal.files.as_slice(), None))
            .chain(
                blamed
                    .iter()
                    .map(|(file, causes)| (std::slice::from_ref(file), Some(causes))),
            );
        let mut joins: Vec<(PathBuf, String)> = Vec::new();
        for (files, causes) in groups {
            let reason = match causes {
                None => files.iter().find_map(|f| failed.get(f)),
                Some(causes) => causes.iter().find_map(|c| failed.get(c)),
            };
            let Some(reason) = reason else {
                continue;
            };
            joins.extend(files.iter().map(|f| (f.clone(), reason.clone())));
        }
        for (file, reason) in joins {
            if let std::collections::btree_map::Entry::Vacant(slot) = failed.entry(file) {
                slot.insert(reason);
                grew = true;
            }
        }
        if !grew {
            return failed;
        }
    }
}

/// `kept` without the changes that move declarations in a file whose edits of
/// the round together would not keep its declarations, and the proposals of
/// those, with why.
fn keeping_declarations(
    kept: Vec<Change>,
    text: impl Fn(&Path) -> Option<String>,
) -> (Vec<Change>, Vec<(Proposal, String)>) {
    let broken = scattering(&kept, text);
    let mut gone = Vec::new();
    let mut standing = Vec::new();
    for change in kept {
        match change.proposal.files.iter().find_map(|f| broken.get(f)) {
            Some(why) => gone.extend(change.all().map(|p| (p.clone(), why.clone()))),
            None => standing.push(change),
        }
    }
    (standing, gone)
}

#[cfg(test)]
mod tests;
