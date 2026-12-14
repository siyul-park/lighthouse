//! Whether a rule holds together with the rules in force: the
//! contradictions among the order rules (proven on every shape of up to
//! two declarations), the conflicts its examples declare, and the rules
//! whose findings its own cover (co-firing, empirical). Nothing is written and
//! nothing is remembered: a document is laid over the project's rules in
//! memory. Whether its examples pass is `rule test`'s question: a
//! rule whose examples fail is checked all the same.

use std::path::Path;

use lighthouse_engine::{Bounded, Contradicted, NogoodKind, Overlays};
use lighthouse_logic::Tier;
use lighthouse_model::Severity;
use lighthouse_report::Detail;
use lighthouse_spec::{Catalog, Rule, RuleStatus};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

use crate::{
    CheckRequest, Result, Session, active_rules,
    authoring::{complete, layer, local_name},
    check::check_owning,
    cofiring::{Cofire, likely_implied_by, overlap, sort},
    rules::{RuleTest, test_catalog},
};

/// The exit code of a proven contradiction.
pub const CONTRADICTED: u8 = 1;

/// The exit code of an analysis that did not finish.
pub const UNFINISHED: u8 = 3;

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
    pub old_incomplete: Vec<String>,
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
    /// `incomplete`, `implied`, `interferes`, `independent`. `implied` is
    /// never the verdict yet: proven implication is not computed.
    pub verdict: Verdict,
    /// How far the rule can be reasoned about without running it: `F`
    /// formal, `O` ordering, `T` the rest.
    pub tier: String,
    /// Why it is in that tier.
    pub tier_reason: String,
    /// The sets of rules that cannot hold together with this one, each
    /// with the smallest code that shows it.
    pub contradicts: Vec<Contradiction>,
    /// The rules that provably imply this one or are equivalent to it.
    /// Always empty: proven implication is not computed yet.
    pub implied: Vec<Implied>,
    /// The rules that report on most of the subjects this one reports on,
    /// over the findings of the project's run with this rule enabled. A
    /// lead for a person, never a finding.
    pub likely_implied_by: Vec<LikelyImplied>,
    /// The conflicts the examples of the rule declare and still have with
    /// other rules.
    pub interferes: Vec<Interference>,
    /// The order rules it was held to, in each language searched in full,
    /// that it does not contradict.
    pub independent_of: Vec<String>,
    /// The enabled rules on the same subject and a shared language that
    /// no formal analysis decides (tier `T`): they may bear on this one.
    pub gaps: Vec<String>,
    /// What the searches done in full covered: no other contradiction exists
    /// within it. Never "proven consistent". Told only when none was found.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub bounded: Vec<Scope>,
    /// Why an analysis involving this rule could not be done in full.
    /// A line about the run of the project behind `likelyImpliedBy` is told
    /// here too, and does not change the verdict or the exit code.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub incomplete: Vec<String>,
    /// The weakest basis among the entries; `incomplete` when an analysis did
    /// not finish.
    pub basis: Basis,
}

/// What the check found, worst first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Verdict {
    /// A set of rules that includes this one cannot hold together.
    Contradicts,
    /// An analysis involving this rule did not finish.
    Incomplete,
    /// Other rules provably cover it.
    Implied,
    /// Its examples declare conflicts with other rules.
    Interferes,
    /// Nothing was found.
    #[default]
    Independent,
}

/// How an entry was reached, strongest first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Basis {
    /// Shown by a witness.
    Proven,
    /// No other exists within a stated bound.
    Bounded,
    /// Seen on the code of the project, not shown.
    #[default]
    Empirical,
    /// An analysis did not finish.
    Incomplete,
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
    pub kind: Kind,
    pub basis: Basis,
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

/// What kind of contradiction it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    /// No order of some declarations satisfies the rules.
    Order,
    /// Together the rules flag every subject.
    Covering,
}

/// Rules that provably cover this one.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Implied {
    pub by: Vec<String>,
    pub equivalence: Equivalence,
    pub basis: Basis,
    pub label: String,
}

/// How a set of rules covers one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Equivalence {
    Equivalent,
    Implied,
}

/// A rule that reports on most of the subjects of this one.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LikelyImplied {
    pub by: String,
    pub language: String,
    /// The share of this rule's subjects the other reports on too, in
    /// percent.
    pub cofire: f64,
    /// How many subjects this rule reports on in the language.
    pub subjects: usize,
    pub basis: Basis,
}

/// A conflict with another rule that an example of the rule declares
/// and the code still has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Interference {
    /// The language of the example.
    pub language: String,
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

/// What a search done in full covered, for one language.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Scope {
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
    pub rule: String,
    pub digest: String,
}

impl From<(&(String, Bounded), &Catalog)> for Scope {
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
            (true, _) => CONTRADICTED,
            (false, Verdict::Incomplete) => UNFINISHED,
            _ => 0,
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
            self.interferes
                .iter()
                .map(|i| format!("interferes with {} ({})", i.with, i.example)),
        );
        told.extend(
            self.incomplete
                .iter()
                .map(|line| format!("not searched: {line}")),
        );
        (!told.is_empty())
            .then(|| format!("checked against the rules in force: {}", told.join("; ")))
    }

    /// The worst of what was found: a contradiction no rule settles,
    /// then an analysis that did not finish, then proven implication, then
    /// interference, then nothing.
    pub fn worst_verdict(&self) -> Verdict {
        if self.contradicted() {
            Verdict::Contradicts
        } else if !self.incomplete.is_empty() {
            Verdict::Incomplete
        } else if !self.implied.is_empty() {
            Verdict::Implied
        } else if !self.interferes.is_empty() {
            Verdict::Interferes
        } else {
            Verdict::Independent
        }
    }

    /// The weakest basis among the entries. `bounded` only where a search
    /// finished and found nothing; with no entry at all, `empirical`: the
    /// co-firing over the run of the project is all that was done.
    pub fn weakest_basis(&self) -> Basis {
        let entries = self
            .contradicts
            .iter()
            .map(|c| c.basis)
            .chain(self.implied.iter().map(|i| i.basis))
            .chain(self.likely_implied_by.iter().map(|l| l.basis))
            .chain((!self.bounded.is_empty()).then_some(Basis::Bounded))
            .chain((!self.incomplete.is_empty()).then_some(Basis::Incomplete));
        entries.max().unwrap_or(Basis::Empirical)
    }
}

/// What the rules in force say of `target`, over the project of
/// `session`.
pub fn check_rule(session: &Session, target: Target, detail: Detail) -> Result<RuleCheck> {
    let (candidate, id) = overlay(session, target)?;
    examine(&candidate, &id, detail, true).map(|(check, _)| check)
}

/// The check of the rule `id` of `candidate`, with the test of its
/// examples that it rests on. `cofire` runs the project to find the
/// rules that likely imply it, which costs one check of the project;
/// without it only the formal part is done. What a search covered is told
/// only when it found nothing and finished.
pub(crate) fn examine(
    candidate: &Session,
    id: &str,
    detail: Detail,
    cofire: bool,
) -> Result<(RuleCheck, RuleTest)> {
    let rule = candidate
        .catalog
        .rule(id)
        .ok_or_else(|| format!("unknown rule `{id}`"))?;
    let tier = lighthouse_logic::tier(candidate.comp.cel(), rule);
    let mut check = RuleCheck {
        rule: id.to_owned(),
        tier: tier.tier.as_str().to_owned(),
        tier_reason: tier.tier_reason,
        ..RuleCheck::default()
    };
    if !rule.automated() {
        return Ok((check, RuleTest::default()));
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
    check.interferes = analysis
        .declared
        .into_iter()
        .flat_map(|(language, found)| found.into_iter().map(move |i| interference(&language, i)))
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
            .map(|b| Scope::from((b, &*candidate.catalog)))
            .collect();
    }
    let searched: Vec<&str> = check.bounded.iter().map(|s| s.language.as_str()).collect();
    check.independent_of = held_to(candidate, rule, &searched);
    check
        .independent_of
        .retain(|id| !check.contradicts.iter().any(|c| c.with.contains(id)));
    check.gaps = gaps(candidate, rule)?;
    let (likely, unfinished) = match cofire {
        true => likely_implied(candidate, id)?,
        false => (Vec::new(), None),
    };
    check.likely_implied_by = likely;
    check.verdict = check.worst_verdict();
    check.basis = check.weakest_basis();
    check.incomplete.extend(unfinished);
    Ok((check, test))
}

/// The session with `target` in it, in memory, enabled at the severity it
/// asks, and the id of the rule.
pub fn overlay(session: &Session, target: Target) -> Result<(Session, String)> {
    let (mut candidate, id) = match target {
        Target::Id(id) => {
            if session.catalog.rule(&id).is_none() {
                return Err(format!("unknown rule `{id}`").into());
            }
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
            (session.overlaid(local)?, id)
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

/// The enabled rules of tier `T` that select what `rule` selects, in
/// a language both apply to: as co-firing compares rules.
pub fn gaps(session: &Session, rule: &Rule) -> Result<Vec<String>> {
    let active = active_rules(session)?;
    let mut ids: Vec<String> = session
        .catalog
        .rules()
        .filter(|d| d.id() != rule.id() && active.contains(d.id()))
        .filter(|d| sort(d, None) == sort(rule, None) && overlap(rule, d, None))
        .filter(|d| lighthouse_logic::tier(session.comp.cel(), d).tier == Tier::T)
        .map(|d| d.id().to_owned())
        .collect();
    ids.sort_unstable();
    Ok(ids)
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

/// The rules whose findings cover most of those of `id` over a run of the
/// project with `id` enabled, and a line when that run did not finish: what
/// co-firing counts is then less than the project has.
pub fn likely_implied(session: &Session, id: &str) -> Result<(Vec<LikelyImplied>, Option<String>)> {
    let request = CheckRequest::unremembered(&session.root, Overlays::new());
    let (checked, engine) = check_owning(session, &request)?;
    let language = |file: &Path| engine.language_of(file).map(str::to_owned);
    let likely = likely_implied_by(&session.catalog, &checked.run.diagnostics, &language, id)
        .iter()
        .map(implier)
        .collect();
    let unfinished = checked.run.incomplete.first().map(|gap| {
        format!(
            "the run of the project behind `likelyImpliedBy` did not finish ({} part(s) not analyzed, e.g. {})",
            checked.run.incomplete.len(),
            gap.reason
        )
    });
    Ok((likely, unfinished))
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
        kind: match c.kind {
            NogoodKind::Order => Kind::Order,
            NogoodKind::Covering => Kind::Covering,
        },
        basis: Basis::Proven,
        witness,
        resolved_by: c.resolved_by.clone(),
    }
}

fn implier(c: &Cofire) -> LikelyImplied {
    LikelyImplied {
        by: c.by.clone(),
        language: c.language.clone(),
        cofire: (c.percent() * 10.0).round() / 10.0,
        subjects: c.subjects,
        basis: Basis::Empirical,
    }
}

fn interference(language: &str, found: lighthouse_engine::Interference) -> Interference {
    Interference {
        language: language.to_owned(),
        with: found.with,
        example: found.example,
        introduced: found.introduced,
        places: found.places,
        message: found.message,
    }
}
