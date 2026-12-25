//! Rules compared by running them: what each reports on the same subjects,
//! those of a run of the project and of the examples of the rule compared,
//! at the params of the project and before suppression. An answer is a
//! witness, a place in code, or none among the subjects looked at: never a
//! proof, and never a finding.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use lighthouse_engine::{Overlays, Run};
use lighthouse_model::{Diagnostic, Params};
use lighthouse_rpc::Started;
use lighthouse_spec::{Example, ExampleKind, Rule, SubjectKind};
use schemars::JsonSchema;
use serde::Serialize;

use crate::{
    CheckRequest, Result, Session, active_rules, check::check_owning, examples, rules::Analysis,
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

/// Where rules report, by language and rule, and what could not run.
#[derive(Default)]
pub(crate) struct Reported {
    found: BTreeMap<(String, String), Places>,
    pub(crate) unfinished: Vec<String>,
}

impl Reported {
    /// Whether `rule` reports anywhere.
    pub(crate) fn reports(&self, rule: &str) -> bool {
        self.found.keys().any(|(_, id)| id == rule)
    }

    /// Adds `findings` on the subjects of the project, or of one example: its
    /// number among those compared, as two may share a name, and its name.
    fn add<'a>(
        &mut self,
        findings: impl Iterator<Item = &'a Diagnostic>,
        example: Option<(usize, &str)>,
        key: Key,
        language: impl Fn(&Path) -> Option<String>,
    ) {
        for finding in findings {
            let Some(language) = language(&finding.file) else {
                continue;
            };
            let place = format!("{}:{}", finding.file.display(), finding.span.start.line);
            let (scope, place) = match example {
                None => (0, place),
                Some((n, name)) => (n + 1, format!("example {name} {place}")),
            };
            self.found
                .entry((language, finding.rule_id.clone()))
                .or_default()
                .insert(format!("{scope}\0{}", key(finding)), place);
        }
    }

    fn places(&self, language: &str, rule: &str) -> Places {
        let at = (language.to_owned(), rule.to_owned());
        self.found.get(&at).cloned().unwrap_or_default()
    }
}

/// Where one rule reports in one language: each subject and its place.
type Places = BTreeMap<String, String>;

/// What each example of each rule reported, by rule and the example's number
/// among the rule's.
pub(crate) type Findings = BTreeMap<(String, usize), Vec<Diagnostic>>;

/// What a finding is told apart by.
type Key = fn(&Diagnostic) -> String;

/// The rules in force that report every subject the rule `id` of `session`
/// does, in each language it reports on enough of them, and where all
/// reported. `analysis` is what the test of its examples left.
pub(crate) fn implied_by(
    session: &Session,
    id: &str,
    analysis: &Analysis,
) -> Result<(Vec<Implied>, Reported)> {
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
    let examples: Vec<&Example> = rule
        .examples
        .iter()
        .filter(|e| e.kind == ExampleKind::Invalid)
        .collect();
    let key: Key = |d| format!("{}\0{}", d.file.display(), subject(d));
    let reported = reported(
        session,
        &ids,
        &examples,
        key,
        &analysis.plugins,
        &analysis.reported,
    )?;
    let mut implied = Vec::new();
    for (language, _) in reported.found.keys().filter(|(_, rule)| rule == id) {
        let mine = reported.places(language, id);
        if mine.len() < MIN_SUBJECTS {
            continue;
        }
        for other in others.iter().filter(|d| comparable(rule, d, language)) {
            let theirs = reported.places(language, other.id());
            if mine.keys().all(|key| theirs.contains_key(key)) {
                implied.push(Implied {
                    with: other.id().to_owned(),
                    language: language.clone(),
                    subjects: mine.len(),
                    only_there: witnesses(&theirs, &mine),
                });
            }
        }
    }
    implied.sort_by(|a, b| (&a.language, &a.with).cmp(&(&b.language, &b.with)));
    Ok((implied, reported))
}

/// How what the rule `id` reports differs between `before`, the version the
/// project has, and `after`, in each language either has an example or a
/// finding in, and what could not be compared.
pub(crate) fn changed(
    before: &Session,
    after: &Session,
    id: &str,
    analysis: &Analysis,
) -> Result<(Vec<Changed>, Vec<String>)> {
    let (old, new) = (before.rule(id)?, after.rule(id)?);
    let mut seen = BTreeSet::new();
    let examples: Vec<&Example> = new
        .examples
        .iter()
        .chain(&old.examples)
        .filter(|e| {
            let files: Vec<(&str, &str)> = e
                .files
                .iter()
                .map(|f| (f.path.as_str(), f.text()))
                .collect();
            seen.insert((e.language.clone(), format!("{files:?}")))
        })
        .collect();
    // Two versions may name their subjects differently: the places are what
    // is compared.
    let key: Key = |d| format!("{}:{}", d.file.display(), d.span.start.line);
    let ids = [id.to_owned()];
    let is = reported(
        after,
        &ids,
        &examples,
        key,
        &analysis.plugins,
        &analysis.reported,
    )?;
    // Two versions that judge alike report alike: the params are the
    // project's for both.
    let same = (&old.check, &old.languages, &old.scope, &old.params)
        == (&new.check, &new.languages, &new.scope, &new.params);
    let was = match same {
        true => None,
        // `analysis` tested the new version: nothing of it is the old one's.
        false => Some(reported(
            before,
            &ids,
            &examples,
            key,
            &analysis.plugins,
            &Findings::new(),
        )?),
    };
    let was = was.as_ref().unwrap_or(&is);
    let languages: BTreeSet<&str> = examples
        .iter()
        .map(|e| e.language.as_str())
        .chain(
            was.found
                .keys()
                .chain(is.found.keys())
                .map(|(language, _)| language.as_str()),
        )
        .collect();
    let changed = languages
        .into_iter()
        .map(|language| {
            let (old, new) = (was.places(language, id), is.places(language, id));
            let subjects = old.keys().chain(new.keys()).collect::<BTreeSet<_>>().len();
            let both = old.keys().filter(|k| new.contains_key(*k)).count();
            Changed {
                language: language.to_owned(),
                subjects,
                differing: subjects - both,
                only_here: witnesses(&new, &old),
                only_there: witnesses(&old, &new),
            }
        })
        .collect();
    let unfinished = was.unfinished.iter().chain(&is.unfinished).cloned();
    Ok((changed, unfinished.collect()))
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

/// Where the rules `ids` report over a run of the project of `session` and
/// over `examples`, each rule at the params the project sets.
fn reported(
    session: &Session,
    ids: &[String],
    examples: &[&Example],
    key: Key,
    plugins: &[Started],
    tested: &Findings,
) -> Result<Reported> {
    let mut reported = Reported::default();
    let request = CheckRequest {
        rules: ids.to_vec(),
        ..CheckRequest::unremembered(&session.root, Overlays::new())
    };
    let (checked, engine) = check_owning(session, &request)?;
    let language = |file: &Path| engine.language_of(file).map(str::to_owned);
    reported.add(findings(&checked.run), None, key, language);
    if let Some(part) = checked.run.incomplete.first() {
        reported.unfinished.push(format!(
            "the run of the project to compare rules did not finish ({} part(s) not analyzed, e.g. {})",
            checked.run.incomplete.len(),
            part.message()
        ));
    }
    examples::testing(session, &session.catalog, plugins, |tester, _| {
        let tester = tester();
        for (n, example) in examples.iter().enumerate() {
            on_example(
                session,
                &tester,
                (ids, (n, example)),
                (key, tested),
                &mut reported,
            )?;
        }
        Ok(())
    })?;
    Ok(reported)
}

/// Adds where the rules `ids` that can judge `example` report on it.
fn on_example(
    session: &Session,
    tester: &lighthouse_engine::RuleTester<'_>,
    (ids, (n, example)): (&[String], (usize, &Example)),
    (key, tested): (Key, &Findings),
    reported: &mut Reported,
) -> Result<()> {
    let params =
        session
            .config
            .resolve(Path::new(""), &example.language, session.catalog.projects())?;
    let rules: Vec<(&Rule, Option<&Params>)> = ids
        .iter()
        .filter_map(|id| session.catalog.rule(id))
        .map(|rule| (rule, params.get(rule.id()).map(|set| &set.params)))
        .collect();
    let language = |_: &Path| Some(example.language.clone());
    // The test of the rule's own example ran it alone, at the params of the
    // example: what it found is what the project's params find when the two
    // are the same.
    if let [(rule, set)] = rules[..]
        && let Some(number) = rule
            .examples
            .iter()
            .position(|own| std::ptr::eq(own, example))
        && set.cloned().unwrap_or_default() == example.params
        && let Some(found) = tested.get(&(rule.id().to_owned(), number))
    {
        reported.add(found.iter(), Some((n, &example.name)), key, language);
        return Ok(());
    }
    let ran = tester.reported(&rules, example);
    match ran {
        Ok(Some(run)) => {
            if let Some(part) = run.incomplete.first() {
                reported.unfinished.push(format!(
                    "example {} could not be compared in full: {}",
                    example.name,
                    part.message()
                ));
            }
            reported.add(findings(&run), Some((n, &example.name)), key, language);
        }
        // A plugin the example needs is missing: its test says so.
        Ok(None) => {}
        Err(why) => reported.unfinished.push(format!(
            "example {} could not be compared: {why}",
            example.name
        )),
    }
    Ok(())
}

/// The first places of `some` that `other` does not have.
fn witnesses(some: &Places, other: &Places) -> Vec<String> {
    some.iter()
        .filter(|(key, _)| !other.contains_key(*key))
        .map(|(_, place)| place.clone())
        .take(WITNESSES)
        .collect()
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
