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
use lighthouse_rpc::StartOptions;
use lighthouse_spec::{Example, ExampleKind, Rule, SubjectKind};
use schemars::JsonSchema;
use serde::Serialize;

use crate::{
    CheckRequest, Result, Session, active_rules, check::check_owning, examples, rules::hermetic_go,
};

/// The fewest subjects a comparison says something about.
const MIN_SUBJECTS: usize = 5;

/// How many witnesses are told.
const WITNESSES: usize = 3;

/// What a comparison found, and what of it could not run.
#[derive(Debug, Default)]
pub(crate) struct Comparison {
    pub(crate) compared: Vec<Compared>,
    /// Whether the rule reported anywhere.
    pub(crate) reports: bool,
    pub(crate) unfinished: Vec<String>,
}

/// Two sets of findings on the same subjects, in one language.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Compared {
    /// The other rule, or the rule itself for the version in force.
    pub with: String,
    pub language: String,
    /// How many subjects were compared: those this rule reports on, or for
    /// a changed rule those either version does.
    pub subjects: usize,
    /// How many of `subjects` only one of the two reports; none where the
    /// other rule reports them all.
    pub differing: usize,
    /// Where only this rule reports, the first few.
    pub only_here: Vec<String>,
    /// Where only the other one does, the first few.
    pub only_there: Vec<String>,
}

impl Compared {
    /// The line that says `with` reports every subject of `rule`.
    pub fn implied_line(&self, rule: &str) -> String {
        let n = self.subjects;
        format!(
            "implied by {} [{}]: it reports all {n} subject(s) of {rule}; no witness in {n} subject(s){}",
            self.with,
            self.language,
            self.floor()
        )
    }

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
        match (n, witnesses.is_empty()) {
            (0, _) => format!("changed [{language}]: no subject to compare"),
            (_, true) => format!(
                "changed [{language}]: no witness of a change in {n} subject(s){}",
                self.floor()
            ),
            (_, false) => format!(
                "changed [{language}]: {} of {n} subject(s) differ: {}",
                self.differing,
                witnesses.join(", ")
            ),
        }
    }

    fn floor(&self) -> &'static str {
        if self.subjects < MIN_SUBJECTS {
            "; too few to tell"
        } else {
            ""
        }
    }
}

/// Where rules report, by language and rule.
#[derive(Default)]
struct Reported {
    found: BTreeMap<(String, String), Places>,
    unfinished: Vec<String>,
}

impl Reported {
    /// Adds the findings of `run`, before suppression, on the subjects of
    /// `scope`: the project, or one example.
    fn add(
        &mut self,
        run: &Run,
        scope: &str,
        key: Key,
        language: impl Fn(&Path) -> Option<String>,
    ) {
        let allowed = run.suppressed.iter().map(|s| &s.diagnostic);
        for finding in run.diagnostics.iter().chain(allowed) {
            let Some(language) = language(&finding.file) else {
                continue;
            };
            let place = format!("{}:{}", finding.file.display(), finding.span.start.line);
            let place = match scope {
                "" => place,
                name => format!("example {name} {place}"),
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

/// What a finding is told apart by.
type Key = fn(&Diagnostic) -> String;

/// The rules in force that report every subject the rule `id` of `session`
/// does, in each language it reports in.
pub(crate) fn implied_by(session: &Session, id: &str) -> Result<Comparison> {
    let rule = known(session, id)?;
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
    let reported = reported(session, &ids, &examples, key)?;
    let mut comparison = Comparison {
        unfinished: reported.unfinished.clone(),
        ..Comparison::default()
    };
    let languages = reported.found.keys().filter(|(_, rule)| rule == id);
    for (language, _) in languages {
        let mine = reported.places(language, id);
        comparison.reports = true;
        for other in others.iter().filter(|d| comparable(rule, d, language)) {
            let theirs = reported.places(language, other.id());
            if mine.keys().all(|key| theirs.contains_key(key)) {
                comparison.compared.push(Compared {
                    with: other.id().to_owned(),
                    language: language.clone(),
                    subjects: mine.len(),
                    differing: 0,
                    only_here: Vec::new(),
                    only_there: witnesses(&theirs, &mine),
                });
            }
        }
    }
    comparison
        .compared
        .sort_by(|a, b| (&a.language, &a.with).cmp(&(&b.language, &b.with)));
    Ok(comparison)
}

/// How what the rule `id` reports differs between `before`, the version the
/// project has, and `after`, in each language either has an example or a
/// finding in.
pub(crate) fn changed(before: &Session, after: &Session, id: &str) -> Result<Comparison> {
    let versions = [known(before, id)?, known(after, id)?];
    let mut seen = BTreeSet::new();
    let examples: Vec<&Example> = versions
        .iter()
        .rev()
        .flat_map(|rule| &rule.examples)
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
    let was = reported(before, &ids, &examples, key)?;
    let is = reported(after, &ids, &examples, key)?;
    let mut comparison = Comparison::default();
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
    for language in languages {
        let (old, new) = (was.places(language, id), is.places(language, id));
        let subjects = old.keys().chain(new.keys()).collect::<BTreeSet<_>>().len();
        let both = old.keys().filter(|k| new.contains_key(*k)).count();
        comparison.reports |= subjects > 0;
        comparison.compared.push(Compared {
            with: id.to_owned(),
            language: language.to_owned(),
            subjects,
            differing: subjects - both,
            only_here: witnesses(&new, &old),
            only_there: witnesses(&old, &new),
        });
    }
    comparison.unfinished = was.unfinished.into_iter().chain(is.unfinished).collect();
    comparison.unfinished.dedup();
    Ok(comparison)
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

/// Where the rules `ids` report over a run of the project of `session` and
/// over `examples`, each rule at the params the project sets.
fn reported(
    session: &Session,
    ids: &[String],
    examples: &[&Example],
    key: Key,
) -> Result<Reported> {
    let mut reported = Reported::default();
    let request = CheckRequest {
        rules: ids.to_vec(),
        ..CheckRequest::unremembered(&session.root, Overlays::new())
    };
    let (checked, engine) = check_owning(session, &request)?;
    let language = |file: &Path| engine.language_of(file).map(str::to_owned);
    reported.add(&checked.run, "", key, language);
    if let Some(part) = checked.run.incomplete.first() {
        reported.unfinished.push(format!(
            "the run of the project to compare rules did not finish ({} part(s) not analyzed, e.g. {})",
            checked.run.incomplete.len(),
            part.message()
        ));
    }
    let env = hermetic_go();
    let options = StartOptions {
        cache: None,
        env: &env,
    };
    let plugins = [session.start_plugins(&options)?.1];
    examples::testing(session, &session.catalog, &plugins, |tester, _| {
        let tester = tester();
        for example in examples {
            on_example(session, &tester, ids, example, key, &mut reported)?;
        }
        Ok(())
    })?;
    Ok(reported)
}

/// Adds where the rules `ids` that can judge `example` report on it.
fn on_example(
    session: &Session,
    tester: &lighthouse_engine::RuleTester<'_>,
    ids: &[String],
    example: &Example,
    key: Key,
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
    let ran = tester.reported(&rules, example);
    let language = |_: &Path| Some(example.language.clone());
    match ran {
        Ok(Some(run)) => {
            if let Some(part) = run.incomplete.first() {
                reported.unfinished.push(format!(
                    "example {} could not be compared in full: {}",
                    example.name,
                    part.message()
                ));
            }
            reported.add(&run, &example.name, key, language);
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

fn known<'a>(session: &'a Session, id: &str) -> Result<&'a Rule> {
    session
        .catalog
        .rule(id)
        .ok_or_else(|| format!("unknown rule `{id}`").into())
}

/// Whether two rules are about the same kind of subject and both apply to
/// `language`.
fn comparable(a: &Rule, b: &Rule, language: &str) -> bool {
    kind(a, Some(language)) == kind(b, Some(language)) && overlap(a, b, Some(language))
}

/// What a rule selects in `language` (in any, for the rule as a whole): its
/// check's `select`, else its scope's subject.
fn kind(rule: &Rule, language: Option<&str>) -> SubjectKind {
    selected(rule, language).unwrap_or(rule.scope.subject)
}

/// Whether two rules both apply to `language`, or with none given, to a
/// language in common.
fn overlap(a: &Rule, b: &Rule, language: Option<&str>) -> bool {
    match language {
        Some(language) => a.applies_to(language) && b.applies_to(language),
        None => {
            a.languages.is_empty()
                || b.languages.is_empty()
                || a.languages.keys().any(|l| b.languages.contains_key(l))
        }
    }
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
