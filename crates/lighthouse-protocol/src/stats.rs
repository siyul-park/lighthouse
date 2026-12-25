//! The statistics a learned model and the host that grades it share: the
//! folds of a cross-validation, the Wilson interval of a proportion and the
//! area under the ROC curve. They live in the protocol because plugins import
//! nothing else, and the fold of a group must be the same on both sides.

use std::collections::BTreeSet;

use crate::hash::Hasher;

/// The number of folds, when there are groups enough.
pub const FOLDS: usize = 5;

/// z for a 95% interval.
const Z: f64 = 1.959_963_984_540_054;

/// The fold of a group: the first 4 bytes of its SHA-256, modulo `folds`.
/// Subjects of one group, one file, are never split between the part a model
/// is fitted on and the part it is judged on.
pub fn fold(group: &str, folds: usize) -> usize {
    let mut hasher = Hasher::new();
    hasher.update(group);
    let digest = hasher.finish();
    u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) as usize % folds
}

/// The fold of each of `groups`, in order: by [`fold`] into [`FOLDS`] folds
/// and, when there are fewer distinct groups than that, one fold a group
/// (numbered by the order of the groups).
pub fn assign(groups: &[&str]) -> Vec<usize> {
    let distinct: BTreeSet<&str> = groups.iter().copied().collect();
    if distinct.len() >= FOLDS {
        return groups.iter().map(|group| fold(group, FOLDS)).collect();
    }
    groups
        .iter()
        .map(|group| distinct.iter().position(|d| d == group).unwrap_or(0))
        .collect()
}

/// The 95% Wilson score interval of `hits` out of `of` (weights are fine:
/// they need not be whole numbers); `of` must be above zero.
pub fn wilson(hits: f64, of: f64) -> (f64, f64) {
    let p = hits / of;
    let z2 = Z * Z;
    let centre = (p + z2 / (2.0 * of)) / (1.0 + z2 / of);
    let half = Z * (p * (1.0 - p) / of + z2 / (4.0 * of * of)).sqrt() / (1.0 + z2 / of);
    ((centre - half).max(0.0), (centre + half).min(1.0))
}

/// The area under the ROC curve: the probability that a positive (`true`) is
/// scored above a negative, ties counting half, which is the Mann-Whitney U
/// over the pairs, from the ranks in O(n log n); `None` when a class is
/// missing.
pub fn auroc(scored: &[(bool, f64)]) -> Option<f64> {
    let mut sorted = scored.to_vec();
    sorted.sort_by(|(_, a), (_, b)| a.total_cmp(b));
    // Twice the pairs won, so that a tie counts one and a win two.
    let (mut twice, mut positives, mut negatives) = (0u64, 0u64, 0u64);
    for tie in sorted.chunk_by(|(_, a), (_, b)| a.total_cmp(b).is_eq()) {
        let found = tie.iter().filter(|(positive, _)| *positive).count() as u64;
        let others = tie.len() as u64 - found;
        twice += found * (2 * negatives + others);
        positives += found;
        negatives += others;
    }
    (positives > 0 && negatives > 0).then(|| twice as f64 / (2 * positives * negatives) as f64)
}
