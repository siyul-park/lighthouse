//! The subjects the examples of a rule show: each example is written to a
//! directory and checked the way `lighthouse rule test` checks it, with
//! the project's own configuration, so a rule bound to a model asks it. An
//! invalid example is `fail` where it says it expects a diagnostic; a valid
//! one is `pass` wherever the check looked.

use lighthouse_engine::{ExampleRun, ModelOptions, Run, matched};
use lighthouse_ml::{labels::Sample, metrics::Outcome};
use lighthouse_model::{Diagnostic, Judgment};
use lighthouse_rpc::StartOptions;
use lighthouse_spec::{Example, ExampleKind, Rule};

use super::attached;
use crate::{Result, Session};

/// What the examples of a rule show, checked by `checker` (the rule's own
/// rule, or a candidate's) under `models`.
pub(super) fn labels(
    session: &Session,
    rule: &Rule,
    checker: &str,
    models: &ModelOptions,
) -> Result<Vec<Sample>> {
    let models = ModelOptions {
        attached: attached(&session.root, &session.catalog)?,
        collect: true,
        ..models.clone()
    };
    let version_files = session.version_files()?;
    let level = rule
        .severity
        .ok_or_else(|| format!("{} has no severity", rule.id()))?;
    let mut all = Vec::new();
    for example in &rule.examples {
        let (registry, _) = session.start_plugins(&StartOptions::default())?;
        let injecting: Vec<String> = session
            .catalog
            .projects()
            .injecting(&example.language)
            .map(str::to_owned)
            .collect();
        let config = session
            .enabled_in(&registry)
            .with_extends(&injecting)
            .with_rule_params(checker, level, &example.params)
            .with_attribute_params(&example.attributes);
        let run = ExampleRun {
            registry,
            config,
            catalog: &session.catalog,
            models: models.clone(),
            version_files: version_files.clone(),
            search: None,
        }
        .run(checker, example)
        .map_err(|e| format!("{} {}: {e}", rule.id(), example.name))?;
        all.extend(of_example(rule.id(), checker, example, &run));
    }
    Ok(all)
}

fn of_example(rule: &str, checker: &str, example: &Example, run: &Run) -> Vec<Sample> {
    let prefix = format!("example:{rule}:{}", example.name);
    let label =
        |key, judgment, outcome, subject| Sample::example(rule, key, judgment, outcome, subject);
    match example.kind {
        ExampleKind::Invalid => {
            let met = matched(example, checker, run, true);
            example
                .expect
                .iter()
                .zip(&met.hits)
                .map(|(expect, hit)| {
                    let outcome = hit.as_ref().map_or(Outcome::NotApplicable, |hit| {
                        if hit.candidate {
                            Outcome::Review
                        } else {
                            Outcome::Fail
                        }
                    });
                    let subject = hit
                        .as_ref()
                        .and_then(|hit| run.questions.get(&hit.fingerprint).cloned());
                    let at = expect
                        .path
                        .as_ref()
                        .map_or(String::new(), |path| format!("{path}:"));
                    label(
                        format!("{prefix}:{at}{}", expect.line),
                        Judgment::Fail,
                        outcome,
                        subject,
                    )
                })
                .collect()
        }
        ExampleKind::Valid => {
            let state = |fingerprint: &str| {
                let is = |d: &Diagnostic| d.fingerprint.as_str() == fingerprint;
                if run.diagnostics.iter().any(is) {
                    Outcome::Fail
                } else if run.reviews.iter().any(is) {
                    Outcome::Review
                } else {
                    Outcome::Pass
                }
            };
            let asked = run.questions.iter().map(|(fingerprint, subject)| {
                label(
                    format!("{prefix}:{fingerprint}"),
                    Judgment::Pass,
                    state(fingerprint),
                    Some(subject.clone()),
                )
            });
            let flagged = run
                .diagnostics
                .iter()
                .filter(|d| !run.questions.contains_key(d.fingerprint.as_str()))
                .map(|d| {
                    label(
                        format!("{prefix}:{}", d.fingerprint.as_str()),
                        Judgment::Pass,
                        Outcome::Fail,
                        None,
                    )
                });
            asked.chain(flagged).collect()
        }
    }
}
