//! Looking at rules and running their examples.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    fs,
    num::NonZeroUsize,
    thread,
    time::{Duration, Instant},
};

use lighthouse_engine::{Bounded, Conflict, Contradicted};
use lighthouse_plugin::NEUTRAL;
use lighthouse_plugin::Registry;
use lighthouse_report::docs::rule_markdown;
use lighthouse_rpc::{StartOptions, Started};
use lighthouse_spec::{Catalog, Rule, authored_severity};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{Value, json};

use crate::{Result, RuleSet, Session, config_file, examples};

/// How many of the slowest rules the timings name.
const SLOWEST: usize = 10;

/// Most starts of the plugins a run makes, one for each worker up to this
/// many: a started plugin answers one request at a time.
const MAX_STARTS: usize = 4;

/// One line of a rule listing.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct RuleRow {
    pub id: String,
    pub status: Implementation,
    pub severity: String,
    pub title: String,
}

/// How far a rule is carried out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Implementation {
    /// Its status is not accepted: written down, tested, not enforced.
    NotEnforced,
    /// A program checks it.
    Implemented,
    /// Agent review checks it.
    Judged,
    /// A check is named but nothing registers it.
    Unimplemented,
    /// It has no check.
    Doc,
}

lighthouse_model::vocabulary!(Implementation, "implementation" {
    NotEnforced => "not-enforced",
    Implemented => "implemented",
    Judged => "judged",
    Unimplemented => "unimplemented",
    Doc => "doc",
});

/// The outcome of running examples.
#[derive(Debug, Default, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RuleTest {
    pub rules: usize,
    pub languages: usize,
    pub runs: usize,
    /// One line per failing example; empty when every example holds.
    pub failures: Vec<String>,
    /// One line per example that was not run because the program its command
    /// check names is not installed, and one per plugin that
    /// examples need and is not available, with how many examples that keeps
    /// from running; none of them is a failure.
    pub skipped: Vec<String>,
    /// One line per example whose outcome needs a model's verdict: the check
    /// selected the subject, which was asserted, and no model was asked.
    /// Neither a failure nor a pass; `rule eval` measures these verdicts on
    /// the same examples.
    pub review: Vec<String>,
    /// One line per example in a language that lacks an attribute the rule
    /// reads: what reads it is not applicable there. Information; the
    /// example is run all the same.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub not_applicable: Vec<String>,
    /// One line per conflict with another rule that an example declares
    /// and still has: a candidate for a contradiction, not a failure.
    pub conflicts: Vec<String>,
    /// One line per search for contradictions among the rules that could
    /// not be done in full, with why; the search found no contradiction there,
    /// and says nothing of what it did not search. Not a failure.
    pub incomplete: Vec<String>,
    /// Where the time went; reported on request.
    #[serde(skip)]
    pub timings: TestTimings,
}

/// What a rule test learned that its report does not carry: the
/// structured form of what `rule check` tells.
#[derive(Default)]
pub(crate) struct Analysis {
    /// The processes the examples ran on, for what runs them again.
    pub(crate) plugins: Vec<Started>,
    /// What each example of each rule reported, by rule and example, before
    /// suppression.
    pub(crate) reported: crate::compare::Findings,
    /// The conflicts the examples declare and still have, by language.
    pub(crate) declared: Vec<(String, Vec<Conflict>)>,
    /// The contradictions found among the rules, settled or not.
    pub(crate) contradicted: Vec<Contradicted>,
    /// The failure lines among a rule test's that tell the contradictions
    /// no rule settles, and not an example.
    pub(crate) contradictions: Vec<String>,
    /// What the searches done in full covered, by language.
    pub(crate) bounded: Vec<(String, Bounded)>,
}

/// Where the time of a rule test went, in seconds. The phases are summed
/// over all examples (and, when examples run side by side, over all workers).
#[derive(Debug, Clone, Default, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TestTimings {
    /// Starting the plugins.
    pub(crate) plugin_start: f64,
    /// Building each example's engine and checking it.
    pub(crate) check: f64,
    /// Applying the fixes and judging them.
    pub(crate) fix: f64,
    /// Checking the examples against the other rules.
    pub(crate) crossing: f64,
    /// The rules that took longest, with the language they ran in.
    pub(crate) slowest: Vec<SlowRule>,
}

/// A rule and the time its examples took in one language.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub(crate) struct SlowRule {
    pub(crate) rule: String,
    pub(crate) language: String,
    pub(crate) seconds: f64,
}

impl TestTimings {
    /// The lines of the breakdown.
    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![
            format!("timings: plugin start {:.1}s", self.plugin_start),
            format!("timings: check {:.1}s (summed over examples)", self.check),
            format!("timings: fix {:.1}s (summed over examples)", self.fix),
            format!(
                "timings: crossing {:.1}s (summed over examples)",
                self.crossing
            ),
        ];
        out.extend(self.slowest.iter().map(|slow| {
            format!(
                "timings: slowest {} [{}] {:.1}s",
                slow.rule, slow.language, slow.seconds
            )
        }));
        out
    }
}

/// The rules the registry has a rule for, with their catalog titles; with
/// `all`, every catalog rule too, implemented or not.
pub fn rule_rows(session: &Session, registry: &Registry, all: bool) -> Vec<RuleRow> {
    let catalog = &session.catalog;
    let mut rows = Vec::new();
    if all {
        for rule in catalog.rules() {
            rows.push(RuleRow {
                id: rule.id().to_owned(),
                status: status(rule, registry),
                severity: rule
                    .severity
                    .map_or_else(|| "-".to_owned(), |s| s.to_string()),
                title: rule.title.clone(),
            });
        }
    }
    for rule in registry.checkers() {
        let meta = rule.manifest();
        if all && catalog.rule(&meta.id).is_some() {
            continue;
        }
        rows.push(RuleRow {
            id: meta.id.clone(),
            status: Implementation::Implemented,
            severity: meta.severity.to_string(),
            title: meta.description.clone(),
        });
    }
    rows
}

/// The rules the project's configuration enables for at least one file: the
/// projects it extends and the entries it sets, resolved over the catalog.
pub fn active_rules(session: &Session) -> Result<BTreeSet<String>> {
    session.require_extended_packs()?;
    Ok(lighthouse_engine::active(
        &session.config,
        session.catalog.projects(),
    )?)
}

/// The enabled rules a model decides some part of, among those `wanted`
/// accepts, by id: what an answer about the rules in force does not cover.
pub(crate) fn left_to_models(
    session: &Session,
    wanted: impl Fn(&Rule) -> bool,
) -> Result<Vec<String>> {
    let active = active_rules(session)?;
    let mut ids: Vec<String> = session
        .catalog
        .rules()
        .filter(|d| active.contains(d.id()) && d.model_decides() && wanted(d))
        .map(|d| d.id().to_owned())
        .collect();
    ids.sort_unstable();
    Ok(ids)
}

/// The effective configuration of the project: its root, the plugins and
/// projects it names, the rules in force and the text of its file.
pub fn config_summary(session: &Session) -> Result<Value> {
    let plugins: Vec<&str> = session
        .config
        .plugins()
        .iter()
        .map(|p| p.id.as_str())
        .collect();
    let file = config_file(&session.root).and_then(|path| fs::read_to_string(path).ok());
    Ok(json!({
        "root": session.root.display().to_string(),
        "plugins": plugins,
        "extends": session.config.extends(),
        "activeRules": active_rules(session)?,
        "file": file,
    }))
}

/// The index of the project's catalog, one rule per line: id, authored
/// severity, status and title, tab-separated.
pub fn catalog_index(session: &Session) -> Result<String> {
    let mut out = String::new();
    for rule in session.catalog.rules() {
        let severity = rule.severity.map_or_else(
            || "doc".to_owned(),
            |s| authored_severity(s, Some(rule)).to_string(),
        );
        let _ = writeln!(
            out,
            "{}\t{severity}\t{}\t{}",
            rule.id(),
            rule.status,
            rule.title
        );
    }
    Ok(out)
}

/// One rule of the project's catalog rendered as Markdown.
pub fn rule_text(session: &Session, id: &str) -> Result<String> {
    let rule = session
        .catalog
        .rule(id)
        .ok_or_else(|| format!("unknown rule `{id}`"))?;
    Ok(rule_markdown(rule))
}

/// The text that explains a rule: context, requirement, examples and
/// status, then the rule's capabilities.
pub fn explain(catalog: &Catalog, registry: &Registry, id: &str) -> Result<String> {
    let rule = catalog.rule(id);
    let runtime = registry.checker(id);
    let mut out = String::new();
    match (rule, runtime) {
        (Some(rule), _) => {
            out.push_str(&rule_markdown(rule));
            let _ = writeln!(out, "Status: {}", status(rule, registry));
            may_not_apply(&mut out, catalog, rule);
        }
        (None, Some(runtime)) => {
            let meta = runtime.manifest();
            let _ = writeln!(
                out,
                "{}  (default: {})\n\n{}\n\n{}",
                meta.id, meta.severity, meta.description, meta.docs
            );
            let _ = writeln!(out, "Scope: {:?}", meta.scope);
        }
        (None, None) => return Err(format!("unknown rule `{id}`").into()),
    }
    if let Some(runtime) = runtime {
        let meta = runtime.manifest();
        if !meta.capabilities.is_empty() {
            let caps: Vec<_> = meta.capabilities.iter().map(ToString::to_string).collect();
            let _ = writeln!(out, "Capabilities: {}", caps.join(", "));
        }
    }
    Ok(out)
}

/// Runs the examples of the checked rules named by `ids` (all when
/// empty) in every language the project's plugins provide, or in `language`,
/// on `jobs` workers (the available parallelism when `None`, one meaning in
/// turn). What is reported does not depend on `jobs`.
pub fn test_rules(
    session: &Session,
    ids: &[String],
    language: Option<&str>,
    jobs: Option<usize>,
) -> Result<RuleTest> {
    test_catalog(session, &session.catalog, ids, language, jobs).map(|(test, _)| test)
}

/// Like [`test_rules`], over `catalog` instead of the project's own.
pub(crate) fn test_catalog(
    session: &Session,
    catalog: &Catalog,
    ids: &[String],
    language: Option<&str>,
    jobs: Option<usize>,
) -> Result<(RuleTest, Analysis)> {
    let rules = selected(catalog, ids)?;
    let jobs = jobs.unwrap_or_else(available).max(1);
    let started = Instant::now();
    let env = hermetic_go();
    let options = StartOptions {
        cache: None,
        env: &env,
    };
    let plugins = (0..jobs.min(MAX_STARTS))
        .map(|_| Ok(session.start_plugins(&options)?.1))
        .collect::<Result<Vec<_>>>()?;
    if let Some(part) = plugins.iter().find_map(|p| p.registered.incomplete.first()) {
        return Err(format!("a language plugin did not start: {}", part.reason).into());
    }
    let registered = registered_languages(session, &plugins)?;
    let start = started.elapsed();
    let languages = match language {
        Some(language) => BTreeSet::from([language.to_owned()]),
        None => registered.clone(),
    };
    let languages = if languages.is_empty() {
        BTreeSet::from([NEUTRAL.to_owned()])
    } else {
        languages
    };
    let mut found = examples::run(session, catalog, &plugins, &languages, &rules, jobs)?;
    let mut lacking: BTreeMap<String, usize> = BTreeMap::new();
    let unserved = unserved(&rules, language, &registered);
    for (plugin, examples) in std::mem::take(&mut found.lacking)
        .into_iter()
        .chain(unserved)
    {
        *lacking.entry(plugin).or_default() += examples;
    }
    let mut skipped = std::mem::take(&mut found.skipped);
    skipped.extend(lacking.iter().map(|(plugin, examples)| {
        format!("plugin `{plugin}` is not available: {examples} example(s) not run")
    }));
    let mut analysis = found.analysis;
    analysis.plugins = plugins;
    let test = RuleTest {
        rules: rules.len(),
        languages: languages.len(),
        runs: found.per_unit.len(),
        failures: found.failures,
        skipped,
        review: found.review,
        not_applicable: found.not_applicable,
        conflicts: found.conflicts,
        incomplete: found.incomplete,
        timings: TestTimings {
            plugin_start: start.as_secs_f64(),
            check: found.spent.check.as_secs_f64(),
            fix: found.spent.fix.as_secs_f64(),
            crossing: found.spent.crossing.as_secs_f64(),
            slowest: slowest(found.per_unit),
        },
    };
    Ok((test, analysis))
}

/// What the Go tool is told in every plugin process of a rule test, so
/// that an example is judged the same on any machine: modules are read as the
/// example's `go.mod` says, and nothing is fetched. The build cache is the
/// user's own, which is shared by every example and keyed by content.
fn hermetic_go() -> Vec<(String, String)> {
    vec![
        ("GOFLAGS".to_owned(), "-mod=mod".to_owned()),
        ("GOPROXY".to_owned(), "off".to_owned()),
    ]
}

/// The languages the registry of the started plugins provides.
fn registered_languages(session: &Session, plugins: &[Started]) -> Result<BTreeSet<String>> {
    let Some(first) = plugins.first() else {
        return Ok(BTreeSet::new());
    };
    let probe = session.registry(Some(first))?;
    Ok(probe
        .languages()
        .iter()
        .map(|l| l.provider.manifest().id.clone())
        .filter(|l| l != NEUTRAL)
        .collect())
}

/// The workers of a run unless it says: as many as the machine runs at once.
fn available() -> usize {
    thread::available_parallelism().map_or(1, NonZeroUsize::get)
}

/// The slowest of `spent`, longest first, ties by rule and language.
fn slowest(mut spent: Vec<(String, String, Duration)>) -> Vec<SlowRule> {
    spent.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| (&a.0, &a.1).cmp(&(&b.0, &b.1))));
    spent.truncate(SLOWEST);
    spent
        .into_iter()
        .map(|(rule, language, spent)| SlowRule {
            rule,
            language,
            seconds: spent.as_secs_f64(),
        })
        .collect()
}

/// How many examples are written in a language no registered provider
/// serves, by the plugin that would: the language `go` is served by `lang-go`.
/// Only the language asked for counts, else every language; the
/// language-neutral `text` needs none.
fn unserved(
    rules: &[&Rule],
    asked: Option<&str>,
    registered: &BTreeSet<String>,
) -> BTreeMap<String, usize> {
    let mut lacking = BTreeMap::new();
    let examples = rules.iter().flat_map(|d| &d.examples);
    for example in examples {
        let language = &example.language;
        if language != NEUTRAL
            && asked.is_none_or(|asked| asked == language)
            && !registered.contains(language)
        {
            *lacking.entry(format!("lang-{language}")).or_default() += 1;
        }
    }
    lacking
}

/// What the rule reads that some language it is checked in has not, one line
/// for each: where it reads one it is not applicable, and nothing is refused.
fn may_not_apply(out: &mut String, catalog: &Catalog, rule: &Rule) {
    let mut by_attribute: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
    let languages: BTreeSet<&str> = rule
        .examples
        .iter()
        .map(|e| e.language.as_str())
        .chain(rule.languages.keys().map(String::as_str))
        .collect();
    for language in languages {
        for attribute in catalog.may_not_apply(rule, language) {
            by_attribute.entry(attribute).or_default().insert(language);
        }
    }
    for (attribute, languages) in by_attribute {
        let languages: Vec<&str> = languages.into_iter().collect();
        let _ = writeln!(
            out,
            "May not apply: reads `{attribute}`, not available in {}",
            languages.join(", ")
        );
    }
}

fn status(rule: &Rule, registry: &Registry) -> Implementation {
    if rule.has_check() && !rule.status.enforced() {
        Implementation::NotEnforced
    } else if registry.checker(rule.id()).is_some() && rule.has_check() == rule.automated() {
        // A model check has a rule too, but a model judges it: it stays `judged`.
        Implementation::Implemented
    } else if !rule.has_check() {
        Implementation::Doc
    } else if !rule.automated() {
        Implementation::Judged
    } else {
        Implementation::Unimplemented
    }
}

fn selected<'c>(catalog: &'c Catalog, ids: &[String]) -> Result<Vec<&'c Rule>> {
    if ids.is_empty() {
        return Ok(catalog.rules().filter(|d| d.has_check()).collect());
    }
    let named = ids;
    let ids = RuleSet::new(ids)?.expand(catalog.rules().map(Rule::id))?;
    // A pattern (`design/*`) selects the matching rules that have a check.
    ids.iter()
        .map(|id| {
            let rule = catalog
                .rule(id)
                .ok_or_else(|| format!("unknown rule `{id}`"))?;
            if !rule.has_check() && named.contains(id) {
                return Err(format!("`{id}` has no check to test").into());
            }
            Ok(rule)
        })
        .filter(|found| found.as_ref().map_or(true, |d| d.has_check()))
        .collect()
}
