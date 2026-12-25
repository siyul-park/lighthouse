//! Whether a rule holds together with the rules in force: the
//! contradictions among the order rules (proven on every shape of up to
//! two declarations), the conflicts its examples declare, the rules that
//! report everything it does and, for a changed rule, where it reports
//! otherwise than before (both found by running them). Nothing is written and
//! nothing is remembered: a document is laid over the project's rules in
//! memory. Whether its examples pass is `rule test`'s question: a
//! rule whose examples fail is checked all the same.

use lighthouse_engine::{Bounded, Contradicted};
use lighthouse_model::{Severity, exit};
use lighthouse_report::Detail;
use lighthouse_spec::{Catalog, Rule, RuleStatus};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

use crate::{
    Result, Session, active_rules,
    authoring::{complete, layer, local_name},
    compare::{self, Changed, Implied, ProjectRun, share_a_kind},
    rules::{RuleTest, left_to_models, test_catalog},
};

/// What `rule check` checks.
#[derive(Debug, Clone)]
pub enum Target {
    /// A `Rule` document the project does not have (or has in another
    /// version): it is laid over the project's rules, and not written.
    Document(Value),
    /// A rule of the catalog, as the project has it.
    Id(String),
}

/// A rule not written: it makes rules contradict that did not, and no
/// rule settles it. What the check found is in `check`.
#[derive(Debug, Clone, PartialEq)]
pub struct Refused {
    pub check: RuleCheck,
    /// The contradictions the rule introduces.
    pub found: Vec<Contradiction>,
    /// What of the old version could not be searched in full, so that a
    /// contradiction it had may be counted as new.
    pub(crate) old_incomplete: Vec<String>,
}

impl Refused {
    /// The refusal of `check` for the contradictions `found` in it, against
    /// `before`, the check of the rule as it was.
    pub fn new(check: &RuleCheck, found: &[&Contradiction], before: Option<&RuleCheck>) -> Self {
        let old_incomplete = before.map(|b| b.incomplete.clone()).unwrap_or_default();
        let mut check = check.clone();
        if !old_incomplete.is_empty() {
            check
                .incomplete
                .push("the old version could not be searched in full".to_owned());
        }
        Self {
            check,
            found: found.iter().map(|c| (*c).clone()).collect(),
            old_incomplete,
        }
    }
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "`{}` was not written, it contradicts the rules in force:",
            self.check.rule
        )?;
        self.found
            .iter()
            .try_for_each(|c| write!(f, "\n{}", c.told()))?;
        match self.old_incomplete.is_empty() {
            true => Ok(()),
            false => write!(
                f,
                "\nthe old version could not be searched in full ({}): a contradiction it had may be counted as new",
                self.old_incomplete.join("; ")
            ),
        }
    }
}

impl std::error::Error for Refused {}

/// The `RuleCheck` kind: what the rules in force say of one rule.
#[derive(Debug, Clone, Default, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RuleCheck {
    pub rule: String,
    /// The worst of what was found, in this order: `contradicts`,
    /// `incomplete`, `conflicts`, `undecided`, `independent`.
    pub verdict: CheckVerdict,
    /// The sets of rules that cannot hold together with this one, each
    /// with the smallest code that shows it.
    pub contradicts: Vec<Contradiction>,
    /// The rules in force that report every subject this one reports on the
    /// project, when it reports at least 5. Empirical: none reported
    /// otherwise among the subjects counted.
    pub implied_by: Vec<Implied>,
    /// Where the rule reports otherwise than the version the project has, in
    /// each language; only for a document whose id the project has.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub changed: Vec<Changed>,
    /// Why the rule could not be held to the other rules, when the verdict is
    /// `undecided`; `changed` still tells how it differs from the version the
    /// project has.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The conflicts the examples of the rule declare and still have with
    /// other rules.
    pub conflicts: Vec<Conflict>,
    /// The order rules it was held to, in each language searched in full,
    /// that it does not contradict.
    pub independent_of: Vec<String>,
    /// The enabled rules on the same subject and a shared language that a
    /// model decides some part of: they may bear on this one.
    pub undecided: Vec<String>,
    /// What the searches done in full covered: no other contradiction exists
    /// within it. Never "proven consistent". Told only when none was found.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub bounded: Vec<Bound>,
    /// Why an analysis involving this rule could not be done in full.
    /// A line about a comparison that did not finish is told here too, and
    /// does not change the verdict or the exit code.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub incomplete: Vec<String>,
}

/// What the check found, worst first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum CheckVerdict {
    /// A set of rules that includes this one cannot hold together.
    Contradicts,
    /// An analysis involving this rule did not finish.
    Incomplete,
    /// Its examples declare conflicts with other rules.
    Conflicts,
    /// The rule could not be held to the other rules: it was compared and
    /// searched against none.
    Undecided,
    /// Nothing was found.
    #[default]
    Independent,
}

/// A set of rules that cannot hold together.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Contradiction {
    /// The language of the code the contradiction is on.
    pub language: String,
    /// The other rules; this one alone when it flags every order of
    /// some declarations.
    pub with: Vec<String>,
    /// The shape of code, the order each rule forces and, at `--detail
    /// full`, every arrangement and who flags it.
    pub witness: Value,
    /// The rule that supersedes another of the set: the order of the
    /// rules settles the contradiction, and it does not fail the check.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_by: Option<String>,
}

impl Contradiction {
    /// The contradiction in a line: the shape of code that shows it.
    pub fn told(&self) -> String {
        let shape = self.witness["shape"]
            .as_str()
            .unwrap_or("some declarations");
        let settled = self.resolved_by.as_ref().map_or_else(String::new, |by| {
            format!("; settled, {by} supersedes another")
        });
        format!(
            "contradicts [{}] with {}: on code shaped like {shape}, no order satisfies them{settled}",
            self.language,
            self.with.join(", ")
        )
    }
}

/// A conflict with another rule that an example of the rule declares
/// and the code still has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Conflict {
    /// The language of the example.
    pub language: String,
    #[serde(flatten)]
    pub found: lighthouse_engine::Conflict,
}

/// What a search done in full covered, for one language.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Bound {
    pub language: String,
    /// The most declarations of the shapes searched.
    pub declarations: usize,
    pub alphabet: String,
    pub renderer: String,
    /// The rules with the params and digests the search saw.
    pub params: Vec<Assumed>,
}

/// A rule as a search saw it: what it asks, in a digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Assumed {
    pub(crate) rule: String,
    pub(crate) digest: String,
}

impl From<(&(String, Bounded), &Catalog)> for Bound {
    fn from(((language, bounded), catalog): (&(String, Bounded), &Catalog)) -> Self {
        let named = |uid: &str| {
            catalog
                .rules()
                .find(|d| d.key() == uid)
                .map_or_else(|| uid.to_owned(), |d| d.id().to_owned())
        };
        Self {
            language: language.clone(),
            declarations: bounded.declarations,
            alphabet: bounded.alphabet.clone(),
            renderer: bounded.renderer.clone(),
            params: bounded
                .params
                .iter()
                .map(|assumption| Assumed {
                    rule: named(&assumption.uid),
                    digest: assumption.digest.clone(),
                })
                .collect(),
        }
    }
}

impl RuleCheck {
    /// The exit code: 1 a contradiction, 3 an analysis that did not finish,
    /// else 0.
    pub fn code(&self) -> u8 {
        match (self.contradicted(), self.verdict) {
            (true, _) => exit::FOUND,
            (false, CheckVerdict::Incomplete) => exit::INCOMPLETE,
            _ => exit::OK,
        }
    }

    /// Whether a set of rules that includes this one cannot hold
    /// together and no rule settles it.
    pub fn contradicted(&self) -> bool {
        self.contradicts.iter().any(is_open)
    }

    /// The contradictions no rule settles that `before`, the check of
    /// the rule as it was, did not have open (one it had settled and the
    /// update reopens is new): the same rules in the same
    /// language is the same contradiction, however its witness reads.
    pub fn introduced_since(&self, before: Option<&Self>) -> Vec<&Contradiction> {
        let known: Vec<(&str, &[String])> = before
            .iter()
            .flat_map(|b| &b.contradicts)
            .filter(|c| is_open(c))
            .map(|c| (c.language.as_str(), c.with.as_slice()))
            .collect();
        self.contradicts
            .iter()
            .filter(|c| is_open(c) && !known.contains(&(c.language.as_str(), c.with.as_slice())))
            .collect()
    }

    /// What a rule that is written anyway says of how it sits with the
    /// others: what its examples declare, a contradiction a rule
    /// settles, and what could not be searched.
    pub fn notice(&self) -> Option<String> {
        let mut told: Vec<String> = Vec::new();
        told.extend(
            self.contradicts
                .iter()
                .filter(|c| !is_open(c))
                .map(Contradiction::told),
        );
        told.extend(
            self.conflicts
                .iter()
                .map(|i| format!("conflicts with {} ({})", i.found.with, i.found.example)),
        );
        told.extend(
            self.incomplete
                .iter()
                .map(|line| format!("not searched: {line}")),
        );
        told.extend(self.changed.iter().map(Changed::changed_line));
        (!told.is_empty())
            .then(|| format!("checked against the rules in force: {}", told.join("; ")))
    }

    /// Tells why analyses did not run in full, each line once.
    fn unfinished(&mut self, lines: impl IntoIterator<Item = String>) {
        for line in lines {
            if !self.incomplete.contains(&line) {
                self.incomplete.push(line);
            }
        }
    }

    /// The worst of what was found: a contradiction no rule settles,
    /// then an analysis that did not finish, then a conflict, then nothing.
    pub fn worst_verdict(&self) -> CheckVerdict {
        if self.contradicted() {
            CheckVerdict::Contradicts
        } else if !self.incomplete.is_empty() {
            CheckVerdict::Incomplete
        } else if !self.conflicts.is_empty() {
            CheckVerdict::Conflicts
        } else if self.reason.is_some() {
            CheckVerdict::Undecided
        } else {
            CheckVerdict::Independent
        }
    }
}

/// What the rules in force say of `target`, over the project of
/// `session`.
pub fn check_rule(session: &Session, target: Target, detail: Detail) -> Result<RuleCheck> {
    let document = matches!(target, Target::Document(_));
    let (candidate, id) = overlay(session, target)?;
    let (mut check, _, ran) = examine(&candidate, &id, detail, true)?;
    if document && session.catalog.rule(&id).is_some() {
        compare_versions(&mut check, session, &candidate, ran)?;
    }
    Ok(check)
}

/// Tells in `check` where the rule of `candidate` reports otherwise than the
/// version `session` has, or why the two could not be compared: a project
/// that cannot be checked still takes a rule.
pub(crate) fn compare_versions(
    check: &mut RuleCheck,
    session: &Session,
    candidate: &Session,
    ran: Option<ProjectRun>,
) -> Result<()> {
    // What only a model decides is not compared, and two versions that judge
    // alike report alike: the params are the project's for both.
    let (old, new) = (session.rule(&check.rule)?, candidate.rule(&check.rule)?);
    let alike = (&old.check, &old.languages, &old.scope, &old.params)
        == (&new.check, &new.languages, &new.scope, &new.params);
    if alike || !(old.automated() && new.automated()) {
        return Ok(());
    }
    // The version the project has is compared as it would be once accepted.
    let old = Catalog::rule_text(session.rule(&check.rule)?);
    let old = serde_norway::from_str::<Value>(&old)?;
    let (before, _) = overlay(session, Target::Document(old))?;
    match compare::changed(&before, candidate, &check.rule, ran) {
        Ok((changed, unfinished)) => {
            check.changed = changed;
            check.unfinished(unfinished);
        }
        Err(why) => {
            check.unfinished([format!("the version in force could not be compared: {why}")]);
        }
    }
    Ok(())
}

/// The check of the rule `id` of `candidate`, with the test of its
/// examples that it rests on. `compared` runs the rules to find those that
/// imply it, which costs one check of the project; without it only the
/// examples and the search run, and no verdict of `undecided` is given. What
/// a search covered is told only when it found nothing and finished.
pub(crate) fn examine(
    candidate: &Session,
    id: &str,
    detail: Detail,
    compared: bool,
) -> Result<(RuleCheck, RuleTest, Option<ProjectRun>)> {
    let rule = candidate.rule(id)?;
    let mut check = RuleCheck {
        rule: id.to_owned(),
        ..RuleCheck::default()
    };
    check.undecided = undecided(candidate, rule)?;
    if !rule.automated() {
        check.reason = Some(why_undecided(rule).to_owned());
        check.verdict = check.worst_verdict();
        return Ok((check, RuleTest::default(), None));
    }
    let (mut test, analysis) =
        test_catalog(candidate, &candidate.catalog, &[id.to_owned()], None, None)?;
    // A contradiction is the check's to tell, and only a new one is refused.
    test.failures
        .retain(|line| !analysis.contradictions.contains(line));
    check.contradicts = analysis
        .contradicted
        .iter()
        .map(|c| contradiction(c, id, detail))
        .collect();
    check.conflicts = analysis
        .declared
        .into_iter()
        .flat_map(|(language, found)| {
            found.into_iter().map(move |found| Conflict {
                language: language.clone(),
                found,
            })
        })
        .collect();
    check.incomplete = test
        .incomplete
        .iter()
        .chain(&test.skipped)
        .cloned()
        .collect();
    if check.incomplete.is_empty() && !check.contradicted() {
        let covered = analysis.bounded.iter();
        check.bounded = covered
            .map(|b| Bound::from((b, &*candidate.catalog)))
            .collect();
    }
    let searched: Vec<&str> = check.bounded.iter().map(|s| s.language.as_str()).collect();
    check.independent_of = held_to(candidate, rule, &searched);
    check
        .independent_of
        .retain(|id| !check.contradicts.iter().any(|c| c.with.contains(id)));
    let searched =
        !check.bounded.is_empty() || !check.contradicts.is_empty() || !check.conflicts.is_empty();
    let mut ran = None;
    if compared {
        let (implied, found) = compare::implied_by(candidate, id)?;
        if !found.reports(id) && !searched {
            check.reason = Some(why_undecided(rule).to_owned());
        }
        check.implied_by = implied;
        ran = Some(found);
    }
    check.verdict = check.worst_verdict();
    check.unfinished(ran.iter().flat_map(|ran| ran.unfinished.clone()));
    Ok((check, test, ran))
}

/// The session with `target` in it, in memory, enabled at the severity it
/// asks, and the id of the rule.
pub fn overlay(session: &Session, target: Target) -> Result<(Session, String)> {
    let (mut candidate, id) = match target {
        Target::Id(id) => {
            session.rule(&id)?;
            (session.clone(), id)
        }
        Target::Document(mut document) => {
            let (id, name) = local_name(&document)?;
            complete(&mut document);
            // A proposed rule is checked as it would be once accepted.
            if let Some(spec) = document.get_mut("spec").and_then(Value::as_object_mut) {
                spec.insert(
                    "status".to_owned(),
                    serde_json::to_value(RuleStatus::Accepted)?,
                );
            }
            let local = layer(session, &name, &document)?;
            (session.with_local(Some(local))?, id)
        }
    };
    if !active_rules(&candidate)?.contains(&id) {
        let level = candidate
            .catalog
            .rule(&id)
            .and_then(|d| d.severity)
            .unwrap_or(Severity::Warn);
        candidate.config = candidate.config.clone().with_rule(&id, level);
    }
    Ok((candidate, id))
}

/// The enabled rules that a model decides some part of and that select what
/// `rule` selects, in a language both apply to.
pub fn undecided(session: &Session, rule: &Rule) -> Result<Vec<String>> {
    left_to_models(session, |d| d.id() != rule.id() && share_a_kind(rule, d))
}

/// The order rules, other than `rule`, that apply to one of
/// `languages`: the ones the search holds it to there.
pub fn held_to(session: &Session, rule: &Rule, languages: &[&str]) -> Vec<String> {
    let orders = session.orders();
    let mut ids: Vec<String> = session
        .catalog
        .rules()
        .filter(|other| {
            other.id() != rule.id()
                && other.automated()
                && orders(other)
                && languages.iter().any(|language| other.applies_to(language))
        })
        .map(|other| other.id().to_owned())
        .collect();
    ids.sort_unstable();
    ids
}

/// Why a rule that reports nowhere and was searched against nothing is so.
fn why_undecided(rule: &Rule) -> &'static str {
    let partly = rule.model_decides();
    if !rule.has_check() {
        "it has no check"
    } else if rule.checks().all(|c| c.kind.block().model_only()) {
        "only a model decides it"
    } else if partly && !rule.automated() {
        "a model decides part of it, and such a rule is not compared"
    } else if rule.checks().any(|check| check.kind.name() == "command") {
        "a command decides it"
    } else if partly {
        "it reports nothing in the project at the project's params, and a model decides what its check leaves"
    } else {
        "it reports nothing in the project at the project's params"
    }
}

/// Whether the contradiction fails the check: no rule settles it.
fn is_open(c: &Contradiction) -> bool {
    c.resolved_by.is_none()
}

fn contradiction(c: &Contradicted, id: &str, detail: Detail) -> Contradiction {
    let with: Vec<String> = match c.names.len() {
        1 => c.names.clone(),
        _ => c.names.iter().filter(|n| *n != id).cloned().collect(),
    };
    let mut witness = c.witness.clone();
    if let (Detail::Compact, Some(map)) = (detail, witness.as_object_mut()) {
        map.remove("arrangements");
    }
    Contradiction {
        language: c.language.clone(),
        with,
        witness,
        resolved_by: c.resolved_by.clone(),
    }
}
