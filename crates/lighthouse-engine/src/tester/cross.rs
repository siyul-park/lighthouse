//! The cross-check of examples: what an example shows of one rule is held
//! to the others. A `valid` example, and the `fixed` form of an `invalid` one,
//! must not break another rule that applies to its language; a fix must not
//! introduce a finding of another rule on the text it edits. A finding
//! that cannot be avoided is declared on the example (`conflicts`), so it
//! stays tested.

use schemars::JsonSchema;
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    ops::Range,
    path::{Path, PathBuf},
};

use lighthouse_model::ExampleScope;
use lighthouse_spec::{Example, Rule};
use serde_json::{Map, Value};
use similar::TextDiff;

use super::{RuleTester, extends, rules_config};
use crate::{Engine, ModelOptions, Run};

/// A finding of a rule other than the one the example is of.
pub(super) struct Hit {
    rule: String,
    file: PathBuf,
    line: u32,
    message: String,
    /// Whether the fix of the example introduced it, on the text it edited.
    introduced: bool,
}

impl RuleTester<'_> {
    /// The rules that also judge the files of `example`: the enforced
    /// rules with a program that apply to its language, except `rule`.
    /// A rule that only asks a model has no findings here, a command
    /// whose program is not installed cannot run, and one that leaves out
    /// examples (`scope.examples: exclude`) does not judge code that is shown.
    pub(super) fn others(&self, rule: &Rule, example: &Example) -> Vec<&Rule> {
        self.catalog
            .rules()
            .filter(|d| {
                d.id() != rule.id()
                    && d.enforced()
                    && d.automated()
                    && d.severity.is_some()
                    && d.applies_to(&example.language)
                    && d.scope.examples != ExampleScope::Exclude
                    && d.check_in(&example.language).is_some()
                    && !model_only(d, &example.language)
                    && self.unrunnable(d, example).is_none()
            })
            .collect()
    }

    /// An engine over the files in `dir` that checks `others` and nothing else.
    pub(super) fn crossing(
        &self,
        others: &[&Rule],
        example: &Example,
        dir: &Path,
    ) -> Result<Engine, String> {
        let registry = (self.registry)();
        let rules: Vec<(&Rule, Option<&Map<String, Value>>)> =
            others.iter().map(|d| (*d, None)).collect();
        let config = rules_config(
            &registry,
            &rules,
            &extends(self.catalog, &example.language),
            &example.attributes,
        )?;
        Ok(Engine::new(registry, config, self.catalog, dir)
            .map_err(|e| e.to_string())?
            .with_models(ModelOptions::candidates_only()))
    }
}

/// A conflict with another rule that an example declares and still has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Conflict {
    /// The rule whose example it is; set by whoever ran the example, and known
    /// to whoever asked about that rule.
    #[serde(skip)]
    pub rule: String,
    /// The other rule.
    pub with: String,
    /// The example that shows it.
    pub example: String,
    /// Whether the fix of the rule introduces it, rather than the code
    /// having it anyway.
    pub introduced: bool,
    /// Where the other rule reports, as `file:line`.
    pub places: Vec<String>,
    /// What the other rule says there.
    pub message: String,
}

impl Conflict {
    /// The conflict as a line.
    pub fn line(&self) -> String {
        let how = if self.introduced {
            "its fix introduces"
        } else {
            "it also breaks"
        };
        format!(
            "{} {}: {how} {} at {} ({})",
            self.rule,
            self.example,
            self.with,
            self.places.join(", "),
            self.message
        )
    }
}

/// The findings of `others` in the files of `example`, as `engine` sees them.
pub(super) fn cross(
    engine: &Engine,
    others: &[&Rule],
    example: &Example,
) -> Result<Vec<Hit>, String> {
    if others.is_empty() {
        return Ok(Vec::new());
    }
    let only: Vec<String> = others.iter().map(|d| d.id().to_owned()).collect();
    let run = engine.check(&[], &only).map_err(|e| e.to_string())?;
    // A crossing that did not finish found no conflict it can vouch for.
    if !run.incomplete.is_empty() {
        return Err(format!("analysis incomplete: {:?}", run.incomplete));
    }
    Ok(hits_in(&run, example, |_| true))
}

/// The findings in the files of `example` among those of `run` whose rule
/// `wanted` accepts: a run that checked the rule of the example with the
/// others has both, and each is told by its rule.
pub(super) fn hits_in(run: &Run, example: &Example, wanted: impl Fn(&str) -> bool) -> Vec<Hit> {
    let own: BTreeSet<&Path> = example.files.iter().map(|f| Path::new(&f.path)).collect();
    run.diagnostics
        .iter()
        .filter(|d| own.contains(d.file.as_path()) && wanted(&d.rule_id))
        .map(|d| Hit {
            rule: d.rule_id.clone(),
            file: d.file.clone(),
            line: d.span.start.line,
            message: d.message.clone(),
            introduced: false,
        })
        .collect()
}

/// The findings of `after` that the fix of `example` introduced: those that
/// `before` did not have, on the lines it edited. They are marked; the others
/// are findings the example had already. `dir` holds the fixed files.
pub(super) fn introduced(
    example: &Example,
    dir: &Path,
    before: &[Hit],
    mut after: Vec<Hit>,
) -> Vec<Hit> {
    let known: BTreeSet<(&str, &str)> = before
        .iter()
        .map(|h| (h.rule.as_str(), h.message.as_str()))
        .collect();
    let edited: BTreeMap<&Path, Vec<Range<u32>>> = example
        .files
        .iter()
        .map(|f| {
            let now = fs::read_to_string(dir.join(&f.path)).unwrap_or_default();
            (Path::new(&f.path), edited_lines(f.text(), &now))
        })
        .collect();
    for hit in &mut after {
        hit.introduced = !known.contains(&(hit.rule.as_str(), hit.message.as_str()))
            && edited
                .get(hit.file.as_path())
                .is_some_and(|spans| spans.iter().any(|s| s.contains(&hit.line)));
    }
    after
}

/// Holds the `hits` to what `example` declares: a finding of a rule it does
/// not list is a failure, and so is a listed rule that has none. The
/// conflicts that are declared and still found.
pub(super) fn judge(example: &Example, hits: &[Hit]) -> Result<Vec<Conflict>, String> {
    let mut found: BTreeMap<&str, Vec<&Hit>> = BTreeMap::new();
    for hit in hits {
        found.entry(&hit.rule).or_default().push(hit);
    }
    let declared: BTreeSet<&str> = example.conflicts.iter().map(String::as_str).collect();
    let mut wrong = Vec::new();
    let mut known = Vec::new();
    for (rule, group) in &found {
        let first = group[0];
        let places: Vec<String> = group
            .iter()
            .map(|h| format!("{}:{}", h.file.display(), h.line))
            .collect();
        if declared.contains(rule) {
            known.push(Conflict {
                rule: String::new(),
                example: example.name.clone(),
                with: (*rule).to_owned(),
                introduced: group.iter().any(|h| h.introduced),
                places,
                message: first.message.clone(),
            });
        } else {
            let how = if group.iter().any(|h| h.introduced) {
                "its fix introduces"
            } else {
                "it also breaks"
            };
            wrong.push(format!(
                "{how} {rule} at {} ({})",
                places.join(", "),
                first.message
            ));
        }
    }
    for rule in declared.iter().filter(|r| !found.contains_key(*r)) {
        wrong.push(format!(
            "declares a conflict with {rule}, which no longer fires"
        ));
    }
    if wrong.is_empty() {
        Ok(known)
    } else {
        Err(wrong.join("; "))
    }
}

/// Whether the rule's check of `language` never reports without a model.
pub(super) fn model_only(rule: &Rule, language: &str) -> bool {
    rule.check_in(language)
        .is_some_and(|check| check.kind.block().model_only())
}

/// The 1-based lines of `after` that differ from `before`; a removal counts the
/// lines around the place it was made.
fn edited_lines(before: &str, after: &str) -> Vec<Range<u32>> {
    let diff = TextDiff::from_lines(before, after);
    diff.ops()
        .iter()
        .filter(|op| !matches!(op, similar::DiffOp::Equal { .. }))
        .map(|op| {
            let range = op.new_range();
            let (start, end) = (range.start as u32, range.end as u32);
            if start == end {
                start.max(1)..start + 2
            } else {
                start + 1..end + 1
            }
        })
        .collect()
}
