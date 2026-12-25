//! What a trained model's out-of-fold probabilities say about it: the band
//! in which they can be trusted, and how well they rank.

use lighthouse_protocol::stats::wilson;
use serde::Serialize;

use crate::rows::Line;

/// The decimals a probability is given in.
const DECIMALS: f64 = 1e4;

/// The band a card records, not applied by the host: from `upper` up a fail
/// is as precise as `precision` asks, from `lower` down a pass is. `None`
/// when no threshold reaches it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Band {
    pub(crate) upper: Option<f64>,
    pub(crate) lower: Option<f64>,
    pub(crate) precision: f64,
}

/// The band of probabilities `p` of `rows` failing: the smallest threshold
/// from which the weighted precision of a fail has a Wilson 95% lower bound
/// of at least `precision`, and likewise, from the other side, of a pass.
pub(crate) fn band(p: &[f64], rows: &[&Line], precision: f64) -> Band {
    let scored: Vec<(f64, &Line)> = p
        .iter()
        .map(|p| rounded(*p))
        .zip(rows.iter().copied())
        .collect();
    let mut thresholds: Vec<f64> = scored.iter().map(|(p, _)| *p).collect();
    thresholds.sort_by(f64::total_cmp);
    thresholds.dedup();
    let reached = |inside: fn(f64, f64) -> bool, hit: fn(&Line) -> f64, t: f64| {
        let (hits, of) = scored
            .iter()
            .filter(|(p, _)| inside(*p, t))
            .fold((0.0, 0.0), |(hits, of), (_, row)| {
                (hits + row.weight * hit(row), of + row.weight)
            });
        of > 0.0 && wilson(hits, of).0 >= precision
    };
    Band {
        upper: thresholds
            .iter()
            .copied()
            .find(|&t| reached(|p, t| p >= t, |row| row.label, t)),
        lower: thresholds
            .iter()
            .rev()
            .copied()
            .find(|&t| reached(|p, t| p <= t, |row| 1.0 - row.label, t)),
        precision,
    }
}

/// The probability that a fail is given a higher probability than a pass,
/// ties counting half; `None` when a class is missing.
pub(crate) fn auroc(p: &[f64], rows: &[&Line]) -> Option<f64> {
    let of = |label: f64| -> Vec<f64> {
        p.iter()
            .zip(rows)
            .filter(|(_, r)| r.label == label)
            .map(|(p, _)| *p)
            .collect()
    };
    let (fails, passes) = (of(1.0), of(0.0));
    if fails.is_empty() || passes.is_empty() {
        return None;
    }
    let wins: f64 = fails
        .iter()
        .flat_map(|f| passes.iter().map(move |p| (f, p)))
        .map(|(f, p)| match f.total_cmp(p) {
            std::cmp::Ordering::Greater => 1.0,
            std::cmp::Ordering::Equal => 0.5,
            std::cmp::Ordering::Less => 0.0,
        })
        .sum();
    Some(wins / (fails.len() * passes.len()) as f64)
}

/// `p` to four decimals.
pub(crate) fn rounded(p: f64) -> f64 {
    (p * DECIMALS).round() / DECIMALS
}

#[cfg(test)]
mod tests;
