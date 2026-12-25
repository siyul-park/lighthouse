//! The safe fixes that follow a change. Whoever makes a fix, a rule, a command
//! or an agent, the code it leaves can break another rule whose fix is
//! mechanical: an agent places code where it reads best, a reorder moves lines
//! a formatter would break, an order rule is fixed by a reorder and not by a
//! rewrite. So a change is judged on itself plus the safe fixes of the
//! findings it introduced in its files and in the files they are charged to (see
//! [`Blame`]), applied in the order of their
//! priority, in at most [`PASSES`] passes. Those fixes become part of the fix:
//! its edits say the text each of its files ends with, so that a preview shows
//! what the run would write. In a file that several fixes edited they cannot
//! be told apart, so they are reported as fixes of their own, each of its
//! rule, and in a dry run each comes with its preview, over the text the
//! change left. A follow-up that changes none of those files has nothing to
//! report and is not applied. In a dry run its preview is relative to the text
//! the files had before any fix, the difference to what they end with, so that
//! it applies alone as SARIF reads it. A finding that no safe fix clears still
//! counts against the change. The scope of the fix is checked on the program's own
//! diff, before this, so these edits are not held to it.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use lighthouse_model::{Fingerprint, Preview, Safety};

use super::{
    super::edits::{TextEdit, apply, replace_changed},
    super::preview::preview_of,
    super::propose::{Phase, Proposal, Taking},
    super::{AppliedFix, FixedBy},
    Applied, Orchestrator,
    blame::Blame,
    rollback::{close_over, kept_proposals, worse},
};
use crate::{Error, Outcome, Overlays};

/// How many times the safe fixes of the findings a change introduced are
/// applied: the findings those fixes introduce get one more.
const PASSES: usize = 2;

/// The files that joined a round only through the safe fixes that followed
/// it: dependents of the change, with the changed files each is charged to.
#[derive(Default)]
pub(super) struct Joined {
    /// The overlay each had before the fixes, if any.
    pub(super) prior: BTreeMap<PathBuf, Option<String>>,
    /// The text each had before the fixes: the overlay, else the disk.
    pub(super) bases: BTreeMap<PathBuf, String>,
    /// The changed files whose change each one's fixes answer.
    pub(super) causes: BTreeMap<PathBuf, BTreeSet<PathBuf>>,
}

impl Joined {
    /// The rules of the fixes among `kept` and `merged` that edit `file` or
    /// the changed files it answers, as a list.
    pub(super) fn rules_for(
        &self,
        file: &Path,
        (kept, merged): (&[Proposal], &[(Proposal, Fingerprint)]),
    ) -> String {
        let causes = self.causes.get(file);
        let rules: BTreeSet<&str> = kept
            .iter()
            .chain(merged.iter().map(|(p, _)| p))
            .filter(|p| {
                p.files
                    .iter()
                    .any(|f| f == file || causes.is_some_and(|c| c.contains(f)))
            })
            .map(|p| p.rule_id.as_str())
            .collect();
        rules.into_iter().collect::<Vec<_>>().join(", ")
    }

    /// Takes `file` in with the overlay and the text it had, and the changed
    /// files it answers.
    fn admit(
        &mut self,
        file: &Path,
        (prior, base): (Option<String>, String),
        causes: BTreeSet<PathBuf>,
    ) {
        self.causes.insert(file.to_owned(), causes);
        self.bases.insert(file.to_owned(), base);
        self.prior.insert(file.to_owned(), prior);
    }
}

/// A safe fix that followed a change.
pub(super) struct Followed {
    proposal: Proposal,
}

/// Makes the edits of the fixes among `kept` and `merged` say the text each
/// of their files ends with in `texts`, when the safe fixes that followed the
/// change changed it further, so that a preview shows what the run would
/// write. `bases` holds the texts the round started from. A file that several
/// fixes edit keeps their edits: the follow-ups cannot be told apart there,
/// and [`Orchestrator::report_follow_ups`] reports them.
pub(super) fn fold(
    kept: &mut [Proposal],
    merged: &mut [(Proposal, Fingerprint)],
    overlays: &Overlays,
    bases: &BTreeMap<PathBuf, String>,
) {
    for index in 0..kept.len() {
        let fingerprint = kept[index].fingerprint.clone();
        let files = kept[index].files.clone();
        for file in files {
            let alone = editors(kept, &file) == 1;
            let (Some(base), Some(end)) = (bases.get(&file), overlays.get(&file)) else {
                continue;
            };
            if !alone || stands(&kept[index], &file, base, end) {
                continue;
            }
            let model = kept[index].fixer == FixedBy::Model;
            let edit = restated(&file, base, end, model);
            let mut edits = Vec::clone(&kept[index].edits);
            edits.retain(|e| e.file != file);
            edits.extend(edit);
            let edits = Arc::new(edits);
            let sharing = merged
                .iter_mut()
                .filter(|(_, into)| *into == fingerprint)
                .map(|(p, _)| p);
            for p in std::iter::once(&mut kept[index]).chain(sharing) {
                p.edits = Arc::clone(&edits);
            }
        }
    }
}

/// How many of `kept` edit `file`.
fn editors(kept: &[Proposal], file: &Path) -> usize {
    kept.iter()
        .filter(|p| p.files.iter().any(|f| f == file))
        .count()
}

/// Whether the edits of `proposal` in `file` make `end` of `base`.
fn stands(proposal: &Proposal, file: &Path, base: &str, end: &str) -> bool {
    let mine: Vec<&TextEdit> = proposal.edits.iter().filter(|e| e.file == file).collect();
    apply(base, &mine).is_ok_and(|made| made == end)
}

/// The edit that turns `base` into `end`: the whole file for a fix by a
/// model, which is made of whole files, else the lines that differ.
fn restated(file: &Path, base: &str, end: &str, whole: bool) -> Option<TextEdit> {
    if whole {
        return Some(TextEdit {
            file: file.to_owned(),
            range: 0..base.len(),
            text: end.to_owned(),
            rank: 0,
        });
    }
    replace_changed(file, base, end)
}

impl Orchestrator<'_> {
    /// Applies the safe fixes of the findings that the change of `changed`
    /// introduced (those of `after` that `before` did not have), in the order
    /// of their priority, pass after pass; the check of the resulting state.
    /// A pass that makes a file worse, or returns to a state seen, is undone
    /// and ends it. A run that names its own fixer settles nothing. The fixes
    /// that stay applied come with the files each changed. `fixes` are the
    /// fixes of the round that made the change: a follow-up in a file several
    /// of them edit is reported, so one that changes none of them is not
    /// applied.
    pub(super) fn settle(
        &mut self,
        before: &Outcome,
        mut after: Outcome,
        changed: &[PathBuf],
        fixes: &[Proposal],
    ) -> Result<(Outcome, Vec<Followed>, Joined), Error> {
        let mut followed = Vec::new();
        let mut joined = Joined::default();
        if self.proposer.run.fixer.is_some() || changed.is_empty() {
            return Ok((after, followed, joined));
        }
        // The changed files, and the dependents whose fixes were kept.
        let mut scope = changed.to_vec();
        let known: BTreeSet<&Fingerprint> =
            before.diagnostics.iter().map(|d| &d.fingerprint).collect();
        let mut seen = BTreeSet::from([self.state_hash()]);
        for _ in 0..PASSES {
            let dependents =
                Blame::new(self.proposer.engine, (before, &after), &scope).dependents();
            let mut taken = scope.clone();
            taken.extend(dependents.keys().cloned());
            let introduced: BTreeSet<Fingerprint> = after
                .diagnostics
                .iter()
                .filter(|d| taken.contains(&d.file) && !known.contains(&d.fingerprint))
                .map(|d| d.fingerprint.clone())
                .collect();
            if introduced.is_empty() {
                break;
            }
            let taking = Taking::Introduced {
                files: &taken,
                findings: &introduced,
            };
            let (found, _) = self.proposals(&after, Phase::Rules, taking)?;
            let mut safe: Vec<Proposal> = found
                .into_iter()
                .filter(|p| p.safety == Safety::Safe && p.files.iter().all(|f| taken.contains(f)))
                .collect();
            safe.sort_by_key(|p| Reverse(p.priority));
            let safe = Self::reportable(safe, fixes, |file| self.standing_text(file));
            let (kept, merged, _) = kept_proposals(safe);
            let round = self.round(&kept, &after);
            if round.texts.is_empty() {
                break;
            }
            let mut made = followed_in((&kept, &merged), &round.texts);
            let mut prior: Vec<(PathBuf, Option<String>)> = round
                .texts
                .into_iter()
                .map(|(file, text)| (file.clone(), self.overlays.insert(file, text)))
                .collect();
            if seen.contains(&self.state_hash()) {
                // The texts are as they were at an earlier state: a pass that
                // goes round is undone whatever its check would say, so it is
                // not checked.
                for (file, text) in prior {
                    self.restore_text(&file, text);
                }
                break;
            }
            let mut next = self.recheck()?;
            // What this pass edited is judged like the changed files.
            let mut judged = scope.clone();
            judged.extend(prior.iter().map(|(file, _)| file.clone()));
            let mut bad = worse(&Blame::new(self.proposer.engine, (&after, &next), &judged));
            if !bad.is_empty() && !seen.contains(&self.state_hash()) {
                let undone = self.undo_files(&mut prior, close_over(&kept, &dependents, bad));
                made.retain(|f| {
                    !f.proposal
                        .files
                        .iter()
                        .any(|file| undone.contains_key(file))
                });
                bad = undone;
                if !prior.is_empty() && !seen.contains(&self.state_hash()) {
                    next = self.recheck()?;
                    bad = worse(&Blame::new(self.proposer.engine, (&after, &next), &judged));
                }
            }
            if bad.is_empty() && seen.insert(self.state_hash()) {
                for (file, text) in prior {
                    if scope.contains(&file) {
                        continue;
                    }
                    let base = text.clone().or_else(|| self.disk_text(&file));
                    let causes = dependents.get(&file).cloned().unwrap_or_default();
                    joined.admit(&file, (text, base.unwrap_or_default()), causes);
                    scope.push(file);
                }
                after = next;
                followed.extend(made);
                continue;
            }
            for (file, text) in prior {
                self.restore_text(&file, text);
            }
            break;
        }
        Ok((after, followed, joined))
    }

    /// Puts back the overlay `file` had: none removes it.
    pub(super) fn restore_text(&mut self, file: &Path, text: Option<String>) {
        match text {
            Some(text) => self.overlays.insert(file.to_owned(), text),
            None => self.overlays.remove(file),
        };
    }

    /// The text `file` has on disk.
    fn disk_text(&self, file: &Path) -> Option<String> {
        fs::read_to_string(self.proposer.engine.ws.root.join(file)).ok()
    }

    /// Puts back the texts `prior` holds of the files in `undone`, and keeps
    /// the rest in `prior`: the follow-ups of the files that got worse are
    /// undone, those of the others stay, so a file that cannot be improved does
    /// not undo the formatting of another. `undone`, as it was given.
    fn undo_files(
        &mut self,
        prior: &mut Vec<(PathBuf, Option<String>)>,
        undone: BTreeMap<PathBuf, String>,
    ) -> BTreeMap<PathBuf, String> {
        for (file, text) in std::mem::take(prior) {
            if !undone.contains_key(&file) {
                prior.push((file, text));
                continue;
            }
            self.restore_text(&file, text);
        }
        undone
    }

    /// The `safe` fixes that change something in each file that several of
    /// `fixes` edit, over the text `standing` gives: one that changes none of them
    /// has nothing to report there, and what it wrote would stay unreported.
    fn reportable(
        safe: Vec<Proposal>,
        fixes: &[Proposal],
        standing: impl Fn(&Path) -> Option<String>,
    ) -> Vec<Proposal> {
        safe.into_iter()
            .filter(|p| {
                let shared: Vec<PathBuf> = p
                    .files
                    .iter()
                    .filter(|f| editors(fixes, f) > 1)
                    .cloned()
                    .collect();
                shared.is_empty()
                    || preview_of(
                        &Proposal {
                            files: shared,
                            ..p.clone()
                        },
                        &standing,
                    )
                    .is_some()
            })
            .collect()
    }

    /// Reports the safe fixes `followed` that stay applied in the files that
    /// several of the `kept` fixes of the round edit, or that only `joined` the
    /// round, and are not rolled back:
    /// what they wrote there belongs to no one of those fixes, so each is an
    /// applied fix of its own rule, marked as a follow-up.
    pub(super) fn report_follow_ups(
        &mut self,
        followed: Vec<Followed>,
        (kept, joined): (&[Proposal], &Joined),
        rolled: &BTreeMap<PathBuf, String>,
        round: usize,
    ) {
        for Followed { proposal: p } in followed {
            let files: Vec<PathBuf> = p
                .files
                .iter()
                .filter(|f| {
                    (editors(kept, f) > 1 || joined.prior.contains_key(*f))
                        && !rolled.contains_key(*f)
                })
                .cloned()
                .collect();
            if files.is_empty() {
                continue;
            }
            let preview = if self.proposer.run.dry_run {
                self.composed_preview(&p, &files)
            } else {
                None
            };
            self.changes += 1;
            self.applied.push(Applied {
                report: AppliedFix {
                    fix: self.changes,
                    fingerprint: p.fingerprint.clone(),
                    rule_id: p.rule_id.clone(),
                    fixer: p.fixer.clone(),
                    description: p.description.clone(),
                    safety: p.safety,
                    files,
                    round,
                    preview,
                    follow_up: true,
                },
                proposal: p,
            });
        }
    }

    /// What the follow-up `p` makes of `files`, relative to the text they had
    /// before any fix: the difference to what they have now. `None` when they
    /// are as they were.
    fn composed_preview(&self, p: &Proposal, files: &[PathBuf]) -> Option<Preview> {
        let edits: Vec<TextEdit> = files
            .iter()
            .filter_map(|file| {
                let (base, _) = self.original.get(file)?;
                replace_changed(file, base, self.overlays.get(file)?)
            })
            .collect();
        let whole = Proposal {
            files: files.to_vec(),
            edits: edits.into(),
            ..p.clone()
        };
        preview_of(&whole, |file| {
            self.original.get(file).map(|(base, _)| base.clone())
        })
    }
}

/// The fixes among `kept` and `merged`, limited to the files `texts` changed;
/// those that changed none are left out.
fn followed_in(
    (kept, merged): (&[Proposal], &[(Proposal, Fingerprint)]),
    overlays: &Overlays,
) -> Vec<Followed> {
    kept.iter()
        .chain(merged.iter().map(|(p, _)| p))
        .map(|p| Proposal {
            files: p
                .files
                .iter()
                .filter(|f| overlays.contains_key(*f))
                .cloned()
                .collect(),
            ..p.clone()
        })
        .filter(|p| !p.files.is_empty())
        .map(|proposal| Followed { proposal })
        .collect()
}

#[cfg(test)]
mod tests;
