//! Rules compared by running them, at the params of the project and before
//! suppression: what implies a rule, on a run of the project; how it differs
//! from the version the project has, on that and on the examples of both. An
//! answer is a witness, a place in code, or none among the subjects looked
//! at: never a proof, and never a finding.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use lighthouse_engine::{Overlays, Run};
use lighthouse_model::Diagnostic;
use lighthouse_rpc::StartOptions;
use lighthouse_spec::{Example, Rule, SubjectKind};
use schemars::JsonSchema;
use serde::Serialize;

use crate::{
    CheckRequest, Result, Session, active_rules, check::check_owning, examples, rules::hermetic_go,
};

/// The fewest subjects a comparison says something about.
const MIN_SUBJECTS: usize = 5;

/// How many witnesses are told.
const WITNESSES: usize = 3;

/// A rule in force that reports every subject another does, in one language.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Implied {
    pub with: String,
    pub language: String,
    /// How many subjects the other rule reports, all of them `with` too.
    pub subjects: usize,
    /// Where only `with` reports, the first few.
    pub only_there: Vec<String>,
}

impl Implied {
    /// The line that says `with` reports every subject of `rule`.
    pub fn implied_line(&self, rule: &str) -> String {
        let n = self.subjects;
        format!(
            "implied by {} [{}]: it reports all {n} subject(s) of {rule}; no witness in {n} subject(s)",
            self.with, self.language
        )
    }
}

/// How a rule and the version in force differ in one language.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Changed {
    pub language: String,
    /// How many subjects either version reports.
    pub subjects: usize,
    /// How many of them only one of the two does.
    pub differing: usize,
    /// Where only the new version reports, the first few.
    pub only_here: Vec<String>,
    /// Where only the version in force does, the first few.
    pub only_there: Vec<String>,
}

impl Changed {
    /// The line that says how the rule differs from the version in force.
    pub fn changed_line(&self) -> String {
        let (n, language) = (self.subjects, &self.language);
        let witnesses: Vec<String> = [
            (&self.only_here, "only now"),
            (&self.only_there, "no longer"),
        ]
        .into_iter()
        .flat_map(|(places, how)| places.iter().map(move |place| format!("{place} {how}")))
        .collect();
        let floor = if n < MIN_SUBJECTS {
            "; too few to tell"
        } else {
            ""
        };
        match (n, witnesses.is_empty()) {
            (0, _) => format!("changed [{language}]: no subject to compare"),
            (_, true) => {
                format!("changed [{language}]: no witness of a change in {n} subject(s){floor}")
            }
            (_, false) => format!(
                "changed [{language}]: {} of {n} subject(s) differ: {}",
                self.differing,
                witnesses.join(", ")
            ),
        }
    }
}

/// What a run of the project reports for some rules before suppression, each
/// finding with its language, and what could not run.
pub(crate) struct ProjectRun {
    found: Vec<(String, Diagnostic)>,
    pub(crate) unfinished: Vec<String>,
}

impl ProjectRun {
    /// Whether `rule` reports anywhere.
    pub(crate) fn reports(&self, rule: &str) -> bool {
        self.found.iter().any(|(_, d)| d.rule_id == rule)
    }
}

/// The subjects a rule reports, each by its file and name, and where.
type Sites<'a> = BTreeMap<(&'a Path, String), String>;

/// Where a version reports in each language: the number of the example, 0 for
/// the project, as two examples may share a name, and the place. Two versions
/// may name their subjects differently: the places are what is compared.
type Places = BTreeMap<String, BTreeSet<(usize, String)>>;

/// The rules in force that report every subject the rule `id` of `session`
/// does on the project, in each language it reports on enough of them, and
/// the run that says so.
pub(crate) fn implied_by(session: &Session, id: &str) -> Result<(Vec<Implied>, ProjectRun)> {
    let rule = session.rule(id)?;
    let active = active_rules(session)?;
    let others: Vec<&Rule> = session
        .catalog
        .rules()
        .filter(|d| d.id() != id && active.contains(d.id()) && d.automated())
        .filter(|d| share_a_kind(rule, d))
        .collect();
    let mut ids = vec![id.to_owned()];
    ids.extend(others.iter().map(|d| d.id().to_owned()));
    let ran = project_run(session, ids)?;
    // The subjects each rule reports in each language, and where.
    let mut at: BTreeMap<(&str, &str), Sites<'_>> = BTreeMap::new();
    for (language, finding) in &ran.found {
        at.entry((language, &finding.rule_id))
            .or_default()
            .insert((&finding.file, subject(finding)), place(finding));
    }
    let mut implied = Vec::new();
    for (&(language, _), mine) in at
        .iter()
        .filter(|((_, rule), mine)| *rule == id && mine.len() >= MIN_SUBJECTS)
    {
        for other in others.iter().filter(|d| comparable(rule, d, language)) {
            let Some(theirs) = at.get(&(language, other.id())) else {
                continue;
            };
            if mine.keys().all(|subject| theirs.contains_key(subject)) {
                let only_there = theirs
                    .iter()
                    .filter(|(subject, _)| !mine.contains_key(*subject))
                    .map(|(_, place)| place.clone());
                implied.push(Implied {
                    with: other.id().to_owned(),
                    language: language.to_owned(),
                    subjects: mine.len(),
                    only_there: only_there.take(WITNESSES).collect(),
                });
            }
        }
    }
    Ok((implied, ran))
}

/// How what the rule `id` reports differs between `before`, the version the
/// project has, and `after`, in each language either has an example or a
/// finding in, and what could not be compared. `ran` is the run of `after`
/// when one is at hand.
pub(crate) fn changed(
    before: &Session,
    after: &Session,
    id: &str,
    ran: Option<ProjectRun>,
) -> Result<(Vec<Changed>, Vec<String>)> {
    let mut seen = BTreeSet::new();
    let examples: Vec<&Example> = after
        .rule(id)?
        .examples
        .iter()
        .chain(&before.rule(id)?.examples)
        .filter(|e| {
            let files: Vec<(&str, &str)> = e
                .files
                .iter()
                .map(|f| (f.path.as_str(), f.text()))
                .collect();
            seen.insert((e.language.clone(), format!("{files:?}{:?}", e.attributes)))
        })
        .collect();
    let ran = match ran {
        Some(ran) => ran,
        None => project_run(after, vec![id.to_owned()])?,
    };
    let before_ran = project_run(before, vec![id.to_owned()])?;
    let mut lacking = BTreeSet::new();
    let (is, mut unfinished) = places(after, id, ran, &examples, &mut lacking)?;
    let (was, unfinished_before) = places(before, id, before_ran, &examples, &mut lacking)?;
    unfinished.extend(unfinished_before);
    if !lacking.is_empty() {
        unfinished.push(format!(
            "{} example(s) need a plugin the project lacks and were not compared",
            lacking.len()
        ));
    }
    let languages: BTreeSet<&String> = examples
        .iter()
        .map(|e| &e.language)
        .chain(was.keys())
        .chain(is.keys())
        .collect();
    let none = BTreeSet::new();
    let witnesses = |some: &BTreeSet<(usize, String)>, other| {
        let only = some.difference(other).map(|(_, place)| place.clone());
        only.take(WITNESSES).collect()
    };
    let changed = languages
        .into_iter()
        .map(|language| {
            let old = was.get(language).unwrap_or(&none);
            let new = is.get(language).unwrap_or(&none);
            Changed {
                language: language.clone(),
                subjects: old.union(new).count(),
                differing: old.symmetric_difference(new).count(),
                only_here: witnesses(new, old),
                only_there: witnesses(old, new),
            }
        })
        .collect();
    Ok((changed, unfinished))
}

/// Whether two rules select the same kind of subject in some language both
/// apply to (in any, when neither names a language).
pub(crate) fn share_a_kind(a: &Rule, b: &Rule) -> bool {
    let mut languages = a.languages.keys().chain(b.languages.keys()).peekable();
    match languages.peek() {
        None => comparable(a, b, ""),
        Some(_) => languages.any(|language| comparable(a, b, language)),
    }
}

/// The `select` of the check of `rule` in `language`; `None` for a command,
/// which selects nothing.
pub(crate) fn selected(rule: &Rule, language: &str) -> Option<SubjectKind> {
    let check = rule.check_in(language)?;
    check.kind.block().select(rule.scope.subject)
}

/// What a run of the project of `session` reports for the rules `ids`, each
/// at the params the project sets.
fn project_run(session: &Session, ids: Vec<String>) -> Result<ProjectRun> {
    let request = CheckRequest {
        rules: ids,
        ..CheckRequest::unremembered(&session.root, Overlays::new())
    };
    let (checked, engine) = check_owning(session, &request)?;
    let found = findings(&checked.run)
        .filter_map(|d| Some((engine.language_of(&d.file)?.to_owned(), d.clone())))
        .collect();
    let unfinished = checked.run.incomplete.first().map(|part| {
        format!(
            "the run of the project to compare rules did not finish ({} part(s) not analyzed, e.g. {})",
            checked.run.incomplete.len(),
            part.message()
        )
    });
    Ok(ProjectRun {
        found,
        unfinished: unfinished.into_iter().collect(),
    })
}

/// Where the rule `id` of `session` reports: what `ran` found in the project
/// and what it finds on `examples`, and what could not run. The examples that
/// need a plugin the project lacks go to `lacking`, by their number.
fn places(
    session: &Session,
    id: &str,
    ran: ProjectRun,
    examples: &[&Example],
    lacking: &mut BTreeSet<usize>,
) -> Result<(Places, Vec<String>)> {
    let (mut places, mut unfinished) = (Places::new(), ran.unfinished);
    for (language, finding) in ran.found.iter().filter(|(_, d)| d.rule_id == id) {
        let at = places.entry(language.clone()).or_default();
        at.insert((0, place(finding)));
    }
    let rule = session.rule(id)?;
    let env = hermetic_go();
    let options = StartOptions {
        cache: None,
        env: &env,
    };
    let plugins = [session.start_plugins(&options)?.1];
    examples::testing(session, &session.catalog, &plugins, |tester, _| {
        let tester = tester();
        for (n, example) in examples.iter().enumerate() {
            let params = session.config.resolve(
                Path::new(""),
                &example.language,
                session.catalog.projects(),
            )?;
            let params = params.get(id).map(|set| &set.params);
            match tester.reported(rule, params, example) {
                Ok(Some(run)) => {
                    if let Some(part) = run.incomplete.first() {
                        unfinished.push(format!(
                            "example {} could not be compared in full: {}",
                            example.name,
                            part.message()
                        ));
                    }
                    for finding in findings(&run).filter(|d| d.rule_id == id) {
                        let place = format!("example {} {}", example.name, place(finding));
                        let at = places.entry(example.language.clone()).or_default();
                        at.insert((n + 1, place));
                    }
                }
                Ok(None) => {
                    lacking.insert(n);
                }
                Err(why) => unfinished.push(format!(
                    "example {} could not be compared: {why}",
                    example.name
                )),
            }
        }
        Ok(())
    })?;
    Ok((places, unfinished))
}

/// Where a finding is.
fn place(finding: &Diagnostic) -> String {
    format!("{}:{}", finding.file.display(), finding.span.start.line)
}

/// The findings of `run` before suppression.
fn findings(run: &Run) -> impl Iterator<Item = &Diagnostic> {
    let allowed = run.suppressed.iter().map(|s| &s.diagnostic);
    run.diagnostics.iter().chain(allowed)
}

/// Whether two rules select the same kind of subject in `language`, which
/// both apply to.
fn comparable(a: &Rule, b: &Rule, language: &str) -> bool {
    let kind = |rule: &Rule| selected(rule, language).unwrap_or(rule.scope.subject);
    a.applies_to(language) && b.applies_to(language) && kind(a) == kind(b)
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
