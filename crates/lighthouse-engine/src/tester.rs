use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs,
    ops::{Add, AddAssign},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use rayon::prelude::*;
use tempfile::TempDir;

use lighthouse_model::{
    Document, Format,
    ucm::{Requirement, Requirements},
};
use lighthouse_plugin::Registry;
use lighthouse_spec::{
    AttributeParams, Catalog, Config, Example, ExampleKind, Files, Fix, Models, Rule,
};
use serde_json::{Map, Value};

use crate::{
    Conflicts, Engine, Environment, FixPlan, FixRun, ModelOptions, Orders, Place, Run, unified_diff,
};

mod cross;
mod matched;
mod witness;

pub use cross::Interference;
use cross::{cross, hits_in, introduced, judge, model_only};
pub use matched::{Hit, Matched, matched};
pub use witness::{
    Alphabet, Arrangement, Basis, Bounded, Cell, Contradiction, Decl, Edge, Flagged, Forced,
    Incomplete, Kind, Language, MAX_BOUND, Oracle, Relation, Scratch, Searched, Shape, Single,
    Unit, Verdict, Visibility, Witness, enumerate,
};

/// The prefix of the ids of the rules an example plants: local rules.
const PLANTED: &str = "local/";

/// Language of examples that need no language provider.
const NEUTRAL: &str = "text";

/// Runs the examples of catalog rules through the whole engine, the way
/// `lighthouse check` would see them. The registry is built per example
/// because an engine owns its registry.
pub struct RuleTester<'a> {
    registry: Box<dyn Fn() -> Registry + Send + Sync + 'a>,
    catalog: &'a Catalog,
    language: Option<String>,
    planting: Option<Planting<'a>>,
    version_files: BTreeMap<String, String>,
    plugin_env: Vec<(String, String)>,
}

/// How an example plants rules of its own, and which of them order
/// declarations.
struct Planting<'a> {
    plant: Plant<'a>,
    orders: Orders,
}

/// Builds the registry and catalog of an example that writes local rules
/// of its own, given their files by file name, so that a rule about
/// rules can be shown on rules of its own: the registry holds their
/// rules and the catalog the rules.
pub type Plant<'a> = Box<dyn Fn(Files) -> Result<Planted, String> + Send + Sync + 'a>;

/// The compiled rules and the catalog an example plants.
pub struct Planted {
    pub registry: Registry,
    pub catalog: Catalog,
}

impl<'a> RuleTester<'a> {
    /// A tester over `catalog` that builds a fresh registry from `registry` for
    /// every example.
    pub fn new(registry: impl Fn() -> Registry + Send + Sync + 'a, catalog: &'a Catalog) -> Self {
        Self {
            registry: Box::new(registry),
            catalog,
            language: None,
            planting: None,
            version_files: BTreeMap::new(),
            plugin_env: Vec::new(),
        }
    }

    /// Lets the examples that write rules of their own run with them, as
    /// `plant` registers them; `orders` says which of them order
    /// declarations, for the search of contradictions among rules.
    pub fn planting(mut self, plant: Plant<'a>, orders: Orders) -> Self {
        self.planting = Some(Planting { plant, orders });
        self
    }

    /// The variables the project's plugins add to the environment of every
    /// program an example runs.
    #[must_use]
    pub fn plugin_env(mut self, vars: Vec<(String, String)>) -> Self {
        self.plugin_env = vars;
        self
    }

    /// Gives every example the project's version files, by root-relative
    /// name, that a version manager's shim reads to choose its toolchain; an
    /// example's own file of the same name wins.
    pub fn version_files(mut self, files: BTreeMap<String, String>) -> Self {
        self.version_files = files;
        self
    }

    /// Runs only the examples written for `language`; a registry usually
    /// holds the provider of one language.
    pub fn language(mut self, language: &str) -> Self {
        self.language = Some(language.to_owned());
        self
    }

    /// Failures of every checked rule; empty when all examples hold. The
    /// rules are checked side by side and their failures put in catalog
    /// order.
    pub fn check_all(&self) -> Vec<String> {
        let rules: Vec<&Rule> = self.catalog.rules().filter(|d| d.automated()).collect();
        let pool = lighthouse_graph::worker_pool()
            .thread_name(|n| format!("lighthouse-check-{n}"))
            .build();
        let failures: Vec<Vec<String>> = match pool {
            Ok(pool) => pool.install(|| rules.par_iter().map(|d| self.check(d)).collect()),
            Err(_) => rules.iter().map(|d| self.check(d)).collect(),
        };
        failures.into_iter().flatten().collect()
    }

    /// Failures of one rule's examples, each prefixed `<id> <example>:`.
    /// With a language filter, a rule that does not apply to that language
    /// has nothing to show; one that does and has no example for it (and no
    /// language-neutral `text` example) is itself a failure: a checked rule
    /// must show what it does in every language it applies to. A command check
    /// that names the `files` it is run for is the exception: it has examples
    /// for the languages of those files only.
    fn check(&self, rule: &Rule) -> Vec<String> {
        self.tested(rule).failures
    }

    /// Like [`check`](Self::check), with the conflicts the examples declare and
    /// still have, which are not failures.
    pub fn tested(&self, rule: &Rule) -> Tested {
        let mut tested = Tested::default();
        if !self.applies(rule) {
            return tested;
        }
        let selected: Vec<&Example> = rule
            .examples
            .iter()
            .filter(|example| self.selects(example))
            .collect();
        if selected.is_empty() && self.language.is_some() {
            let language = self.language.as_deref().unwrap_or_default();
            if !exempt(rule, language) {
                tested.failures.push(format!(
                    "{}: no example for language `{language}`",
                    rule.id()
                ));
            }
            return tested;
        }
        let registry = (self.registry)();
        for example in selected {
            if let Some(reason) = self.unrunnable(rule, example) {
                tested
                    .skipped
                    .push(format!("{} {}: {reason}", rule.id(), example.name));
                continue;
            }
            let lacking = self.lacking(&registry, example);
            if !lacking.is_empty() {
                for plugin in lacking {
                    *tested.lacking.entry(plugin).or_default() += 1;
                }
                continue;
            }
            match self.run(rule, example, &mut tested.spent) {
                Ok(ran) => {
                    for mut conflict in ran.conflicts {
                        rule.id().clone_into(&mut conflict.rule);
                        tested.conflicts.push(conflict.line());
                        tested.interferences.push(conflict);
                    }
                    tested.review.extend(
                        ran.review
                            .map(|line| format!("{} {}: {line}", rule.id(), example.name)),
                    );
                }
                Err(failure) => {
                    tested
                        .failures
                        .push(format!("{} {}: {failure}", rule.id(), example.name))
                }
            }
        }
        tested
    }

    /// The examples of `rule` in a language that lacks an attribute it reads,
    /// one line each: what reads it is not applicable to the subjects of that
    /// language. They are run all the same, for a read may be guarded.
    pub fn not_applicable(&self, rule: &Rule) -> Vec<String> {
        self.unrun(rule, Self::not_applicable_for)
    }

    /// One line for each selected example of `rule` that `why` says
    /// cannot run.
    fn unrun(
        &self,
        rule: &Rule,
        why: impl Fn(&Self, &Rule, &Example) -> Option<String>,
    ) -> Vec<String> {
        if !self.applies(rule) {
            return Vec::new();
        }
        rule.examples
            .iter()
            .filter(|example| self.selects(example))
            .filter_map(|example| {
                let reason = why(self, rule, example)?;
                Some(format!("{} {}: {reason}", rule.id(), example.name))
            })
            .collect()
    }

    /// What `rule` reads that the language of `example` has not.
    fn not_applicable_for(&self, rule: &Rule, example: &Example) -> Option<String> {
        let absent = self.catalog.may_not_apply(rule, &example.language);
        (!absent.is_empty()).then(|| {
            format!(
                "may not apply: reads {}, not available in `{}`",
                absent
                    .iter()
                    .map(|a| format!("`{a}`"))
                    .collect::<Vec<_>>()
                    .join(", "),
                example.language
            )
        })
    }

    /// Why the example cannot run here, when it cannot: its command is not
    /// installed.
    fn unrunnable(&self, rule: &Rule, example: &Example) -> Option<String> {
        // Only a program of the check of the example's language is looked up:
        // the sandbox and the models are the project's to decide, not the
        // machine's.
        let program = rule
            .check_requirements(Some(&example.language), None)
            .program()?
            .to_owned();
        let place = Place {
            rule: rule.id(),
            language: None,
        };
        Environment::new(false, &Models::default(), |_| None)
            .installed()
            .satisfies(
                &place,
                &Requirements::default().with(Requirement::Program(program.clone())),
            )
            .err()
            .map(|_| format!("`{program}` is not installed"))
    }

    /// Whether the rule applies to the language under test, always when
    /// there is none.
    pub fn applies(&self, rule: &Rule) -> bool {
        self.language
            .as_deref()
            .is_none_or(|language| rule.applies_to(language))
    }

    fn selects(&self, example: &Example) -> bool {
        self.language
            .as_ref()
            .is_none_or(|language| *language == example.language || example.language == NEUTRAL)
    }

    /// The shareable projects an example of `language` runs extending: those
    /// of the catalog whose injections produce that language, in name order.
    /// What a language is written in is the data of those projects; the
    /// example never sees the injections of the project that runs it.
    fn extends(&self, language: &str) -> Vec<String> {
        self.catalog
            .projects()
            .injecting(language)
            .map(str::to_owned)
            .collect()
    }

    /// The plugins an example needs that `registry` lacks: those the
    /// projects it extends list, directly or through their own `extends`.
    fn lacking(&self, registry: &Registry, example: &Example) -> Vec<String> {
        let extends = self.extends(&example.language);
        if extends.is_empty() {
            return Vec::new();
        }
        let inherited = extending(&extends).and_then(|config| {
            config
                .inheriting(self.catalog.projects())
                .map_err(|e| e.to_string())
        });
        inherited.map_or_else(
            |_| Vec::new(),
            |config| {
                config
                    .plugins()
                    .iter()
                    .filter(|plugin| !registry.has_plugin(&plugin.id))
                    .map(|plugin| plugin.id.clone())
                    .collect()
            },
        )
    }

    /// Runs `example` of `rule`; the conflicts it declares and still has, and
    /// the review line when a model's verdict is left open.
    fn run(&self, rule: &Rule, example: &Example, spent: &mut Spent) -> Result<Ran, String> {
        let fix = rule.fix_in(&example.language);
        let wants_fix = example.kind == ExampleKind::Invalid && !example.fixed.is_empty();
        if wants_fix && fix.is_none() {
            return Err(format!(
                "`fixed` expects a fix, and the rule has none for language `{}`",
                example.language
            ));
        }
        let fixing = fix.is_some_and(Fix::deterministic) && wants_fix;
        // A fix is judged by every rule of its engine, so the other rules
        // have an engine of their own there.
        let others = if example.kind == ExampleKind::Valid || fixing {
            self.others(rule, example)
        } else {
            Vec::new()
        };
        let started = Instant::now();
        let (registry, own) = self.built(example)?;
        let catalog = own.as_ref().unwrap_or(self.catalog);
        let shared: &[&Rule] = if fixing { &[] } else { &others };
        let config = self.configuration(&registry, own.as_ref(), (rule, shared), example)?;
        // A valid example is checked once for its own rule and the others,
        // and the findings are told apart by their rule.
        let mut rules = vec![rule.id().to_owned()];
        if example.kind == ExampleKind::Valid {
            rules.extend(others.iter().map(|d| d.id().to_owned()));
        }
        let (mut together, engine, dir) = ExampleRun {
            registry,
            config: config.with_plugin_env(self.plugin_env.clone()),
            catalog,
            models: ModelOptions::candidates_only(),
            version_files: self.version_files.clone(),
            conflicts: self
                .planting
                .as_ref()
                .zip(own.as_ref())
                .map(|(p, own)| Conflicts::new(Arc::new(own.clone()), Arc::clone(&p.orders))),
        }
        .run_rules(&rules, example)?;
        // What stops the others from running does not stop the rule: an
        // incomplete run is asked again for the rule alone.
        let (outcome, hits) = if together.incomplete.is_empty() {
            let hits = hits_in(&together, example, |id| id != rule.id());
            together.diagnostics.retain(|d| d.rule_id == rule.id());
            (together, Some(hits))
        } else if rules.len() > 1 {
            let own = engine.check(&[], &rules[..1]).map_err(|e| e.to_string())?;
            (own, None)
        } else {
            (together, None)
        };
        spent.check += started.elapsed();
        if !outcome.incomplete.is_empty() {
            return Err(format!("analysis incomplete: {:?}", outcome.incomplete));
        }
        let candidates_meet =
            example.kind == ExampleKind::Invalid && model_only_in(&engine, rule, example);
        let met = matched(example, rule.id(), &outcome, candidates_meet);
        let review = |unchecked: &[&str]| review_line(rule.id(), &met.candidate_lines, unchecked);
        match example.kind {
            ExampleKind::Valid if met.findings.is_empty() => {
                let hits = timed(&mut spent.crossing, || {
                    hits.map_or_else(|| cross(&engine, &others, example), Ok)
                });
                Ok(Ran {
                    conflicts: judge(example, &hits?)?,
                    review: review(&[]),
                })
            }
            ExampleKind::Valid => Err(format!("expected no diagnostics, got {}", met.describe())),
            ExampleKind::Invalid => {
                if let Some(failure) = met.failure() {
                    return Err(failure);
                }
                // A line a model's verdict decides: the fix of a subject no
                // model failed has nothing to fix.
                let conflicts = if !met.met_by_candidate.is_empty() {
                    // A line only a model decides: no finding stands to cross
                    // with another rule's, so its declared conflicts are not
                    // verified, and the review line says so.
                    Vec::new()
                } else if fixing {
                    self.fixed(rule, example, (&engine, &others, dir.path()), spent)?
                } else {
                    judge(example, &[])?
                };
                Ok(Ran {
                    conflicts,
                    review: review(&unchecked(
                        example,
                        wants_fix && !met.met_by_candidate.is_empty(),
                        !met.met_by_candidate.is_empty(),
                    )),
                })
            }
        }
    }

    /// The conflicts the fix of `rule` introduces in `example`, when it makes
    /// the example's `fixed` files.
    fn fixed(
        &self,
        rule: &Rule,
        example: &Example,
        (engine, others, dir): (&Engine, &[&Rule], &Path),
        spent: &mut Spent,
    ) -> Result<Vec<Interference>, String> {
        let (crossing, before) = timed(&mut spent.crossing, || {
            let crossing = self.crossing(others, example, dir)?;
            let before = cross(&crossing, others, example)?;
            Ok::<_, String>((crossing, before))
        })?;
        timed(&mut spent.fix, || {
            self.check_fix(engine, rule, example, dir)
        })?;
        let after = timed(&mut spent.crossing, || cross(&crossing, others, example))?;
        judge(example, &introduced(example, dir, &before, after))
    }

    /// The configuration an example runs under: the rule with the params the
    /// example sets, the rules that share its engine, and the rules it plants.
    fn configuration(
        &self,
        registry: &Registry,
        own: Option<&Catalog>,
        (rule, shared): (&Rule, &[&Rule]),
        example: &Example,
    ) -> Result<Config, String> {
        let mut configured: Vec<(&Rule, Option<&Map<String, Value>>)> =
            vec![(rule, Some(&example.params))];
        configured.extend(shared.iter().map(|other| (*other, None)));
        configured.extend(
            own.iter()
                .flat_map(|catalog| catalog.rules())
                .filter(|d| d.id().starts_with(PLANTED))
                .map(|d| (d, None)),
        );
        rules_config(
            registry,
            &configured,
            &self.extends(&example.language),
            &example.attributes,
        )
    }

    /// The registry an example runs with, and the catalog it plants when it
    /// writes rules of its own.
    fn built(&self, example: &Example) -> Result<(Registry, Option<Catalog>), String> {
        let files = local_rules(example);
        let planted = match (&self.planting, files.is_empty()) {
            (Some(planting), false) => Some((planting.plant)(files)?),
            _ => None,
        };
        Ok(planted.map_or_else(
            || ((self.registry)(), None),
            |planted| (planted.registry, Some(planted.catalog)),
        ))
    }

    /// Applies the rule's fix to the written example and holds it to the
    /// example's `fixed` files: the text is exactly that, the rule no longer
    /// fires, and a second application changes nothing.
    fn check_fix(
        &self,
        engine: &Engine,
        rule: &Rule,
        example: &Example,
        dir: &Path,
    ) -> Result<(), String> {
        let plan = FixPlan::from_catalog(self.catalog);
        let run = FixRun {
            rules: vec![rule.id().to_owned()],
            unsafe_fixes: Some(true),
            ..FixRun::default()
        };
        let report = engine.fix(&plan, &run).map_err(|e| format!("fix: {e}"))?;
        if report.applied.is_empty() {
            let why: Vec<String> = report.declined.iter().map(|d| d.reason.clone()).collect();
            return Err(format!("fix applied nothing ({})", why.join("; ")));
        }
        for file in &example.files {
            let want = example
                .fixed
                .iter()
                .find(|f| f.path == file.path)
                .map_or_else(|| file.text(), |f| f.text());
            let got = fs::read_to_string(dir.join(&file.path)).map_err(|e| e.to_string())?;
            // A final newline is the formatter's business, not the fix's.
            if got.trim_end_matches('\n') != want.trim_end_matches('\n') {
                return Err(format!(
                    "fix of `{}` is not what `fixed` says:\n{}",
                    file.path,
                    unified_diff(Path::new(&file.path), want, &got)
                ));
            }
        }
        let again = engine
            .check(&[], &[rule.id().to_owned()])
            .map_err(|e| e.to_string())?;
        if !again.diagnostics.is_empty() {
            return Err(format!(
                "the rule still fires after the fix: {}",
                matched::describe(&found(&again), &[])
            ));
        }
        let second = engine
            .fix(&plan, &run)
            .map_err(|e| format!("fix again: {e}"))?;
        if !second.applied.is_empty() || !second.changes.is_empty() {
            return Err(
                "the fix is not idempotent: applying it again changed the files".to_owned(),
            );
        }
        Ok(())
    }
}

/// What the examples of a rule came to.
#[derive(Debug, Default)]
pub struct Tested {
    /// One line for each example that does not hold.
    pub failures: Vec<String>,
    /// One line for each conflict with another rule that an example
    /// declares and still has.
    pub conflicts: Vec<String>,
    /// The same conflicts, as the records the lines tell.
    pub interferences: Vec<Interference>,
    /// Where the time of its examples went.
    pub spent: Spent,
    /// One line, `<rule> <example>: <reason>`, for each example that was not
    /// run because the program its command check names is not installed: the
    /// tool is the user's to install, so it is not a failure.
    pub skipped: Vec<String>,
    /// The plugins its examples need and the registry lacks, each with how
    /// many examples are not run for that.
    pub lacking: BTreeMap<String, usize>,
    /// One line, `<rule> <example>: <what>`, for each example the rule has a
    /// candidate on: the check selected the subject, which was asserted, and
    /// no model was asked. Neither a pass nor a failure; `rule eval`
    /// measures their verdicts.
    pub review: Vec<String>,
}

/// Where the time of running examples went, summed over them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Spent {
    /// Building the registry and engine of the example and checking it.
    pub check: Duration,
    /// Applying the rule's fix and judging the result.
    pub fix: Duration,
    /// Checking the example against the other rules.
    pub crossing: Duration,
}

impl Spent {
    /// Everything together.
    pub fn total(&self) -> Duration {
        self.check + self.fix + self.crossing
    }
}

impl Add for Spent {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self {
            check: self.check + other.check,
            fix: self.fix + other.fix,
            crossing: self.crossing + other.crossing,
        }
    }
}

impl AddAssign for Spent {
    fn add_assign(&mut self, other: Self) {
        *self = *self + other;
    }
}

/// What an example is run with: the project's own configuration and plugins,
/// so that a rule bound to a model asks it.
pub struct ExampleRun<'a> {
    pub registry: Registry,
    pub config: Config,
    pub catalog: &'a Catalog,
    pub models: ModelOptions,
    /// The files, by root-relative name, a version manager reads to choose its
    /// toolchain, which every example directory holds unless the example has
    /// a file of that name.
    pub version_files: BTreeMap<String, String>,
    /// The search for contradictions between rules, when the example is
    /// about them.
    pub conflicts: Option<Conflicts>,
}

impl ExampleRun<'_> {
    /// Checks the files of `example` in a directory of their own, with the
    /// rule `rule` only.
    pub fn run(self, rule: &str, example: &Example) -> Result<Run, String> {
        self.run_in(rule, example).map(|(run, ..)| run)
    }

    /// Like [`run`](Self::run), keeping the engine and the directory, for a
    /// caller that goes on to fix the files.
    fn run_in(self, rule: &str, example: &Example) -> Result<(Run, Engine, TempDir), String> {
        self.run_rules(&[rule.to_owned()], example)
    }

    /// Like [`run_in`](Self::run_in), with several rules.
    fn run_rules(
        self,
        rules: &[String],
        example: &Example,
    ) -> Result<(Run, Engine, TempDir), String> {
        let dir = materialize(example, &self.version_files)?;
        let mut engine = Engine::new(self.registry, self.config, self.catalog, dir.path())
            .map_err(|e| e.to_string())?
            .with_models(self.models);
        if let Some(conflicts) = self.conflicts {
            engine = engine.with_conflicts(conflicts);
        }
        let run = engine.check(&[], rules).map_err(|e| e.to_string())?;
        Ok((run, engine, dir))
    }
}

/// What an example came to: the conflicts it declares and still has, and the
/// line of the review it is counted in when a model's verdict is left open.
struct Ran {
    conflicts: Vec<Interference>,
    review: Option<String>,
}

/// The files of the example that write local rules, by file name.
pub fn local_rules(example: &Example) -> Files {
    example
        .files
        .iter()
        .filter_map(|file| {
            let path = Path::new(&file.path);
            let format = Format::of_path(path)?;
            let (documents, _) = Document::list(format, path, file.text());
            let writes = documents
                .iter()
                .any(|d| d.kind == "Rule" && d.name.starts_with(PLANTED));
            let name = path.file_name()?.to_string_lossy().into_owned();
            writes.then(|| (name, file.text().to_owned()))
        })
        .collect()
}

/// A directory holding the files of `example` and, for each of the
/// `version_files` it has none of, that one.
fn materialize(
    example: &Example,
    version_files: &BTreeMap<String, String>,
) -> Result<TempDir, String> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let own = example.files.iter().map(|f| (f.path.as_str(), f.text()));
    let inherited = version_files
        .iter()
        .filter(|(name, _)| example.files.iter().all(|f| f.path != **name))
        .map(|(name, text)| (name.as_str(), text.as_str()));
    for (name, text) in own.chain(inherited) {
        let path = dir.path().join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::write(&path, text).map_err(|e| e.to_string())?;
    }
    Ok(dir)
}

/// Runs `work`, adding the time it takes to `slot`.
fn timed<R>(slot: &mut Duration, work: impl FnOnce() -> R) -> R {
    let started = Instant::now();
    let done = work();
    *slot += started.elapsed();
    done
}

/// The line and message of each finding of the run.
fn found(run: &Run) -> Vec<(u32, String)> {
    run.diagnostics
        .iter()
        .map(|d| (d.span.start.line, d.message.clone()))
        .collect()
}

/// What a line a model decides leaves unchecked: the fix, when the example
/// wants one, and the conflicts the example declares.
fn unchecked(example: &Example, fix: bool, decided_by_model: bool) -> Vec<&'static str> {
    let mut notes = Vec::new();
    if fix {
        notes.push("fix not checked");
    }
    if decided_by_model && !example.conflicts.is_empty() {
        notes.push("conflicts not verified");
    }
    notes
}

/// The review line of an example whose rule has candidates at `lines`: they
/// were selected and asserted, and no model was asked.
/// Each of `unchecked` is told after them.
fn review_line(rule: &str, lines: &[u32], unchecked: &[&str]) -> Option<String> {
    let at = |lines: &[u32]| {
        lines
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut line = match lines {
        [] => return None,
        [only] => format!("candidate at line {only}; its verdict needs a model"),
        many => format!(
            "{} candidate(s) at lines {}; their verdicts need a model",
            many.len(),
            at(many)
        ),
    };
    let _ = write!(
        line,
        " (bind a model, then `lighthouse rule eval {rule}` grades the verdict; it checks neither conflicts nor the fix)"
    );
    for note in unchecked {
        let _ = write!(line, "; {note}");
    }
    Some(line)
}

/// A configuration that enables each of `rules` at its rule's severity,
/// with the options of the example it is given, else the rule's own, and
/// the params the example sets for attributes.
fn rules_config(
    registry: &Registry,
    rules: &[(&Rule, Option<&Map<String, Value>>)],
    extends: &[String],
    attributes: &AttributeParams,
) -> Result<Config, String> {
    let mut table = toml::Table::new();
    let mut set = |id: &str, level: String, options: toml::Table| {
        let rule = table
            .entry(id.to_owned())
            .or_insert_with(|| toml::Table::new().into())
            .as_table_mut()
            .expect("a rule is a table");
        rule.insert("level".to_owned(), level.into());
        if !options.is_empty() {
            let own = rule
                .entry("params".to_owned())
                .or_insert_with(|| toml::Table::new().into())
                .as_table_mut()
                .expect("params are a table");
            own.extend(options);
        }
    };
    for (rule, example) in rules {
        let level = rule
            .severity
            .ok_or_else(|| "a rule without severity has no level".to_owned())?;
        let mut own = toml::Table::new();
        for (key, value) in example.iter().flat_map(|options| options.iter()) {
            own.insert(key.clone(), toml_value(value)?);
        }
        set(rule.id(), level.to_string(), own);
    }
    let plugins: Vec<toml::Value> = registry
        .manifests()
        .iter()
        .map(|plugin| toml::Value::String(plugin.id.clone()))
        .collect();
    let mut root = toml::Table::new();
    root.insert("plugins".to_owned(), plugins.into());
    root.insert("rules".to_owned(), table.into());
    if !attributes.is_empty() {
        let mut set = toml::Table::new();
        for (id, params) in attributes {
            let mut setting = toml::Table::new();
            let values = params
                .iter()
                .map(|(key, value)| Ok((key.clone(), toml_value(value)?)))
                .collect::<Result<toml::Table, String>>()?;
            setting.insert("params".to_owned(), values.into());
            set.insert(id.clone(), setting.into());
        }
        root.insert("attributes".to_owned(), set.into());
    }
    if !extends.is_empty() {
        root.insert(
            "extends".to_owned(),
            toml::Value::try_from(extends).map_err(|e| e.to_string())?,
        );
    }
    Config::parse_inline(&root.to_string()).map_err(|e| e.to_string())
}

fn toml_value(value: &Value) -> Result<toml::Value, String> {
    toml::Value::try_from(value).map_err(|e| e.to_string())
}

/// Whether `rule` needs no example in `language`: its check there names the
/// files it is run for, or it has no check for the language.
fn exempt(rule: &Rule, language: &str) -> bool {
    match rule.check_in(language) {
        Some(check) => check.kind.block().names_files(),
        None => rule.has_check(),
    }
}

/// Whether the check of every file of `example` is one only a model makes:
/// the block of a file is chosen by the language the run analyzed it as,
/// which an injection may make another than its provider's.
fn model_only_in(engine: &Engine, rule: &Rule, example: &Example) -> bool {
    let Ok(project) = engine.project() else {
        return false;
    };
    analysis_languages(&project, example)
        .iter()
        .all(|language| model_only(rule, language))
}

/// The languages the files of `example` were analyzed as, the language of the
/// example when it has none.
fn analysis_languages<'a>(
    project: &'a dyn lighthouse_model::ucm::Model,
    example: &'a Example,
) -> Vec<&'a str> {
    let mut languages: Vec<&str> = example
        .files
        .iter()
        .map(|file| {
            project
                .file(Path::new(&file.path))
                .map_or(example.language.as_str(), |file| file.analysis_language())
        })
        .collect();
    if languages.is_empty() {
        languages.push(&example.language);
    }
    languages
}

/// A configuration that extends `projects` and sets nothing else.
fn extending(projects: &[String]) -> Result<Config, String> {
    let list = toml::Value::try_from(projects).map_err(|e| e.to_string())?;
    Config::parse_inline(&format!("extends = {list}")).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use lighthouse_spec::ExampleFile;

    use super::*;

    const VERSION_FILE: &str = ".go-version";

    fn example(files: Vec<ExampleFile>) -> Example {
        Example {
            name: "e".to_owned(),
            language: NEUTRAL.to_owned(),
            kind: ExampleKind::Valid,
            files,
            canonical: false,
            expect: Vec::new(),
            params: Map::new(),
            attributes: Default::default(),
            fixed: Vec::new(),
            conflicts: Vec::new(),
        }
    }

    fn version_files() -> BTreeMap<String, String> {
        BTreeMap::from([(VERSION_FILE.to_owned(), "1.22\n".to_owned())])
    }

    #[test]
    fn an_example_without_the_version_file_gets_it() {
        let own = example(vec![ExampleFile::inline("a.txt", "x")]);

        let dir = materialize(&own, &version_files()).unwrap();

        let read = |name: &str| fs::read_to_string(dir.path().join(name)).unwrap();
        assert_eq!(read(VERSION_FILE), "1.22\n");
        assert_eq!(read("a.txt"), "x");
    }

    #[test]
    fn an_example_keeps_the_version_file_it_writes() {
        let own = example(vec![ExampleFile::inline(VERSION_FILE, "3.9\n")]);

        let dir = materialize(&own, &version_files()).unwrap();

        let text = fs::read_to_string(dir.path().join(VERSION_FILE)).unwrap();
        assert_eq!(text, "3.9\n");
    }

    #[test]
    fn a_markdown_file_with_a_go_fence_is_analyzed_as_go() {
        let doc = lighthouse_model::ucm::File {
            path: "doc.md".into(),
            lang: "markdown".to_owned(),
            analysis_language: Some("go".to_owned()),
            ..Default::default()
        };
        let project = lighthouse_model::ucm::Project::merge([lighthouse_model::ucm::Fragment {
            files: vec![doc],
            ..Default::default()
        }]);
        let mut own = example(vec![ExampleFile::inline("doc.md", "```go\n```\n")]);
        own.language = "markdown".to_owned();

        assert_eq!(analysis_languages(&project, &own), ["go"]);
    }

    #[test]
    fn the_config_of_a_run_carries_the_params_the_example_sets_for_attributes() {
        let params = BTreeMap::from([(
            "local/size".to_owned(),
            Map::from_iter([("scale".to_owned(), serde_json::json!(3))]),
        )]);

        let config = rules_config(&Registry::default(), &[], &[], &params).unwrap();

        let set = config
            .attribute_params(
                Path::new("a.txt"),
                NEUTRAL,
                &lighthouse_spec::Projects::default(),
            )
            .unwrap();
        assert_eq!(set, params);
    }
}
