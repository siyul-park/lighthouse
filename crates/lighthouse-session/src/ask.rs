//! Asking what an edit would do: the project is checked as it is and as it
//! would be with the edit, and the findings are compared. Neither run is
//! remembered.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use lighthouse_engine::Overlays;
use lighthouse_model::{Diagnostic, Fingerprint, Severity, exit, under};
use lighthouse_report::{Briefing, Detail, Format, Incomplete, Report, render, report};
use lighthouse_spec::Catalog;
use schemars::JsonSchema;
use serde::Serialize;

mod verdict;

pub use verdict::AskVerdict;

use crate::{CheckRequest, Checked, Result, Session, active_rules, findings, patch};

/// The `Answer` kind: what the rules say of an edit.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    pub verdict: AskVerdict,
    pub premises: Vec<Premise>,
    /// Findings the edit would add to the files it edits and to `paths`, as
    /// `check` reports them.
    pub fired: Report,
    /// Findings there now that the edit would remove, as `check` reports them.
    pub cleared: Report,
    /// How many findings there are both ways.
    pub unchanged: usize,
    /// The enabled rules that only a model decides: the answer does not
    /// cover them.
    pub undecided: Vec<String>,
    /// Parts of the project not analyzed, as `check` reports them.
    pub incomplete: Vec<Incomplete>,
    /// `fired` and `cleared` as `check` prints them, each under its name; a
    /// side with nothing to say is left out.
    #[serde(skip)]
    pub text: String,
}

impl Answer {
    /// The enabled rules whose check is a model's.
    fn undecided(session: &Session) -> Result<Vec<String>> {
        let active = active_rules(session)?;
        Ok(session
            .catalog
            .rules()
            .filter(|d| active.contains(d.id()))
            .filter(|d| d.asks_model())
            .map(|d| d.id().to_owned())
            .collect())
    }

    /// The exit code: 0 permitted, 1 forbidden, 3 unknown.
    pub fn code(&self) -> u8 {
        match self.verdict {
            AskVerdict::Permitted => exit::OK,
            AskVerdict::Forbidden => exit::FOUND,
            AskVerdict::Unknown => exit::INCOMPLETE,
        }
    }
}

/// A rule that bears on the answer.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Premise {
    pub rule: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) uid: Option<String>,
    /// The first line of its requirement.
    pub(crate) requirement: String,
    /// The severity it fires at here.
    pub severity: Severity,
}

impl Premise {
    /// The rules behind `found`, once each, with the severity they fire at.
    pub(crate) fn all<'a>(
        catalog: &Catalog,
        found: impl Iterator<Item = &'a Diagnostic>,
    ) -> Vec<Premise> {
        let mut out: BTreeMap<&str, Premise> = BTreeMap::new();
        for d in found {
            out.entry(d.rule_id.as_str()).or_insert_with(|| {
                let rule = catalog.rule(&d.rule_id);
                Premise {
                    rule: d.rule_id.clone(),
                    uid: rule.and_then(|d| d.uid()).map(str::to_owned),
                    requirement: rule
                        .and_then(|d| d.requirement.lines().next())
                        .unwrap_or_default()
                        .to_owned(),
                    severity: d.severity,
                }
            });
        }
        out.into_values().collect()
    }
}

/// The question: the edit as a unified diff, and the report scope besides the
/// files it edits.
pub struct WhatIf<'a> {
    pub edit: &'a str,
    /// Files or directories, as `check` takes them.
    pub paths: &'a [PathBuf],
    pub detail: Detail,
}

/// What the rules say of `question`'s edit; `check` runs a request the
/// way the caller runs one (kept warm or not).
pub fn what_if(
    session: &Session,
    question: &WhatIf<'_>,
    check: &mut dyn FnMut(CheckRequest) -> Result<Checked>,
) -> Result<Answer> {
    let overlays = patch::overlays(&session.root, question.edit)?;
    let mut scope: Vec<PathBuf> = overlays.keys().cloned().collect();
    for path in question.paths {
        scope.push(under(&session.root, path)?);
    }
    let mut before = check(CheckRequest::unremembered(&session.root, Overlays::new()))?;
    let mut after = check(CheckRequest::unremembered(&session.root, overlays))?;
    for checked in [&mut before, &mut after] {
        findings::apply_judgments(&session.root, &checked.catalog, &mut checked.run)?;
    }
    let in_scope = |checked: &Checked| -> Vec<Diagnostic> {
        checked
            .run
            .diagnostics
            .iter()
            .filter(|d| scope.iter().any(|s| d.file.starts_with(s)))
            .cloned()
            .collect()
    };
    let (was, is) = (in_scope(&before), in_scope(&after));
    let (appear, vanish) = (only(&is, &was), only(&was, &is));
    let parts: BTreeSet<&lighthouse_model::Incomplete> = before
        .run
        .incomplete
        .iter()
        .chain(&after.run.incomplete)
        .collect();
    let verdict = AskVerdict::of(
        &appear,
        (&before.run.incomplete, &after.run.incomplete),
        (&session.root, &scope),
    );
    let (fired, mut text) = told(("fired", &appear), &after, question.detail);
    let (cleared, gone) = told(("cleared", &vanish), &before, question.detail);
    text += &gone;
    Ok(Answer {
        verdict,
        premises: Premise::all(&session.catalog, appear.iter().chain(&vanish)),
        fired,
        cleared,
        unchanged: is.len() - appear.len(),
        undecided: Answer::undecided(session)?,
        incomplete: parts.into_iter().map(Incomplete::from).collect(),
        text,
    })
}

/// The findings of one side of the answer, of the run that found them: their
/// report, and their text under `name`. The counts of what the whole run kept
/// out are not of this side.
fn told(
    (name, found): (&str, &[Diagnostic]),
    checked: &Checked,
    detail: Detail,
) -> (Report, String) {
    let briefing = Briefing {
        detail,
        suppressed: 0,
        allowed: 0,
        ..checked.briefing(None)
    };
    let incomplete = &checked.run.incomplete;
    let lines = render(Format::Text, found, incomplete, &briefing);
    let text = if lines.is_empty() {
        lines
    } else {
        format!("{name}:\n{lines}")
    };
    (report(found, incomplete, &briefing), text)
}

/// The findings of `some` that `other` does not have, by fingerprint.
fn only(some: &[Diagnostic], other: &[Diagnostic]) -> Vec<Diagnostic> {
    let had: BTreeSet<&Fingerprint> = other.iter().map(|d| &d.fingerprint).collect();
    some.iter()
        .filter(|d| !had.contains(&d.fingerprint))
        .cloned()
        .collect()
}
