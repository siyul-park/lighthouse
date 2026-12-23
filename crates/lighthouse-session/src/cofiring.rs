//! The co-firing of two rules over the findings of a run: of the subjects
//! one rule reports on, how many the other reports on too. Empirical and
//! never a finding: `rule check` tells it as `likelyImpliedBy`, a lead for
//! a person, not a proof of redundancy.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use lighthouse_model::Diagnostic;
use lighthouse_spec::{Catalog, Rule, SubjectKind};
use serde::Serialize;

/// The least share of `N`'s subjects that `S` also reports on (percent) for
/// `S` to be a likely implier. Set at the scale of design §4 E4's example (the
/// design gave no number); with a high share a miss is the exception to be
/// looked at, not the rule.
pub const MIN_SHARE: usize = 90;

/// The fewest subjects `N` must have for its share to count: fewer is too
/// few to tell a pattern from coincidence (Agrawal et al. 1993 ask a support
/// before a confidence, and this repository's smallest rules have a score of
/// subjects).
pub const MIN_SUBJECTS: usize = 20;

/// How much of the subjects of a rule another reports on too in one
/// language, over one run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Cofire {
    /// The language of the files the subjects are in.
    pub language: String,
    /// The rule `N` whose subjects are counted.
    pub rule: String,
    /// The rule `S` that reports on some of them.
    pub by: String,
    /// How many subjects `N` reports on.
    pub subjects: usize,
    /// How many of them `S` reports on too.
    pub shared: usize,
}

impl Cofire {
    /// The share of `N`'s subjects `S` reports on, in percent.
    pub fn percent(&self) -> f64 {
        if self.subjects == 0 {
            return 0.0;
        }
        self.shared as f64 * 100.0 / self.subjects as f64
    }

    /// Whether `S` likely implies `N`: the share and the number of subjects
    /// both reach their thresholds.
    pub fn likely(&self) -> bool {
        self.subjects >= MIN_SUBJECTS && self.shared * 100 >= self.subjects * MIN_SHARE
    }
}

/// The co-firing of every ordered pair of rules of the same kind, in each
/// language both apply to, that both have findings in; sorted by rule,
/// language, descending share, then the other rule. `language` says
/// which language a file is of.
pub fn cofiring(
    catalog: &Catalog,
    findings: &[Diagnostic],
    language: &dyn Fn(&Path) -> Option<String>,
) -> Vec<Cofire> {
    let mut subjects: BTreeMap<(&str, String), BTreeSet<String>> = BTreeMap::new();
    for finding in findings {
        if let Some(tongue) = language(&finding.file) {
            subjects
                .entry((finding.rule_id.as_str(), tongue))
                .or_default()
                .insert(subject(finding));
        }
    }
    let mut found = Vec::new();
    for ((id, tongue), mine) in &subjects {
        let Some(rule) = catalog.rule(id) else {
            continue;
        };
        for ((other, there), theirs) in &subjects {
            let comparable = there == tongue
                && other != id
                && catalog
                    .rule(other)
                    .is_some_and(|d| comparable(rule, d, tongue));
            if comparable {
                found.push(Cofire {
                    language: tongue.clone(),
                    rule: (*id).to_owned(),
                    by: (*other).to_owned(),
                    subjects: mine.len(),
                    shared: mine.intersection(theirs).count(),
                });
            }
        }
    }
    found.sort_by(|a, b| {
        (&a.rule, &a.language, std::cmp::Reverse(a.shared), &a.by).cmp(&(
            &b.rule,
            &b.language,
            std::cmp::Reverse(b.shared),
            &b.by,
        ))
    });
    found
}

/// The rules that likely imply `rule` over `findings`, each in a
/// language: those that report on at least [`MIN_SHARE`] percent of its
/// subjects there, when it has at least [`MIN_SUBJECTS`] there. What
/// `rule check` tells as `likelyImpliedBy`.
pub fn likely_implied_by(
    catalog: &Catalog,
    findings: &[Diagnostic],
    language: &dyn Fn(&Path) -> Option<String>,
    rule: &str,
) -> Vec<Cofire> {
    cofiring(catalog, findings, language)
        .into_iter()
        .filter(|c| c.rule == rule && c.likely())
        .collect()
}

/// Whether two rules both apply to `language`, or with none given, to a
/// language in common.
pub(crate) fn overlap(a: &Rule, b: &Rule, language: Option<&str>) -> bool {
    match language {
        Some(language) => a.applies_to(language) && b.applies_to(language),
        None => {
            a.languages.is_empty()
                || b.languages.is_empty()
                || a.languages.keys().any(|l| b.languages.contains_key(l))
        }
    }
}

/// Whether two rules select the same kind of subject in some language both
/// apply to (in any, when neither names a language).
pub(crate) fn share_a_kind(a: &Rule, b: &Rule) -> bool {
    let languages: BTreeSet<&str> = a
        .languages
        .keys()
        .chain(b.languages.keys())
        .map(String::as_str)
        .collect();
    if languages.is_empty() {
        return kind(a, None) == kind(b, None);
    }
    languages.into_iter().any(|language| {
        overlap(a, b, Some(language)) && kind(a, Some(language)) == kind(b, Some(language))
    })
}

/// What a rule selects in `language` (in any, for the rule as a whole): its
/// check's `select`, else its scope's subject.
pub(crate) fn kind(rule: &Rule, language: Option<&str>) -> SubjectKind {
    selected(rule, language).unwrap_or(rule.scope.subject)
}

/// The `select` of the check of `rule` in `language` (of the rule as a whole
/// without one); `None` for a command, which selects nothing.
pub(crate) fn selected(rule: &Rule, language: Option<&str>) -> Option<SubjectKind> {
    // Without a language, `primary_check()` stands for the rule as a whole.
    let check = match language {
        Some(language) => rule.check_in(language),
        None => rule.primary_check(),
    };
    check.and_then(|c| c.kind.block().select(rule.scope.subject))
}

/// What a finding is about: the value its rule selected, as the rule
/// identifies it; for a finding of a rule that selects none (a command or a
/// model), the symbol it names, else its file.
fn subject(finding: &Diagnostic) -> String {
    finding.subject.clone().unwrap_or_else(|| {
        finding
            .symbol
            .clone()
            .unwrap_or_else(|| finding.file.to_string_lossy().into_owned())
    })
}

/// Whether two rules are about the same kind of subject and both apply to
/// `language`.
fn comparable(a: &Rule, b: &Rule, language: &str) -> bool {
    kind(a, Some(language)) == kind(b, Some(language)) && overlap(a, b, Some(language))
}
