//! Running the examples of rules side by side: one unit of work is the
//! examples of one rule in one language, workers take units in turn, and
//! the results are put back in the order the units were listed in, so that a
//! run reports the same whatever the number of workers.

use std::{collections::BTreeSet, sync::Mutex, time::Duration};

use lighthouse_engine::{Conflict, Plant, Planted, RuleTester, Spent, Tested};

use lighthouse_plugin::Registry;
use lighthouse_rpc::Started;
use lighthouse_spec::{Catalog, Rule};
use rayon::prelude::*;

use crate::{Result, Session, contradictions, rules::Analysis};

/// What running the examples found, in the order of the units.
#[derive(Default)]
pub(crate) struct Found {
    pub(crate) failures: Vec<String>,
    pub(crate) skipped: Vec<String>,
    /// The examples whose outcome needs a model's verdict.
    pub(crate) review: Vec<String>,
    pub(crate) not_applicable: Vec<String>,
    /// The plugins examples need and the registry lacks, with how many
    /// examples each keeps from running.
    pub(crate) lacking: Vec<(String, usize)>,
    pub(crate) conflicts: Vec<String>,
    /// Searches for contradictions that were not done in full.
    pub(crate) incomplete: Vec<String>,
    /// What the examples and the search for contradictions found, apart from
    /// the failure lines.
    pub(crate) analysis: Analysis,
    pub(crate) spent: Spent,
    /// The time of each unit: rule, language and total.
    pub(crate) per_unit: Vec<(String, String, Duration)>,
}

/// The examples of one rule in one language, run.
struct Unit {
    language: String,
    rule: String,
    tested: Tested,
}

/// Runs the examples of `rules` in each of `languages` on `jobs` workers
/// (one means in turn, on the calling thread). Each example gets a registry
/// of its own over the processes `plugins` started; a worker uses the
/// processes of the start its number picks, so that `plugins` holds as many
/// starts as workers should not wait for one another. An example whose
/// registry could not be built runs on the in-process rules, and the run is
/// then an error.
pub(crate) fn run(
    session: &Session,
    catalog: &Catalog,
    plugins: &[Started],
    languages: &BTreeSet<String>,
    rules: &[&Rule],
    jobs: usize,
) -> Result<Found> {
    testing(session, catalog, plugins, |tester, registry| {
        let testers: Vec<(&String, RuleTester<'_>)> = languages
            .iter()
            .map(|language| (language, tester().language(language)))
            .collect();
        let units: Vec<(&String, &RuleTester<'_>, &Rule)> = testers
            .iter()
            .flat_map(|(language, tester)| {
                rules
                    .iter()
                    .copied()
                    .filter(|rule| tester.applies(rule))
                    .map(move |rule| (*language, tester, rule))
            })
            .collect();
        let done: Vec<Unit> = if jobs <= 1 {
            units.iter().map(|(l, t, d)| unit(l, t, d)).collect()
        } else {
            let pool = lighthouse_graph::worker_pool()
                .num_threads(jobs)
                .thread_name(|n| format!("lighthouse-example-{n}"))
                .build()
                .map_err(|e| format!("cannot start the workers: {e}"))?;
            pool.install(|| units.par_iter().map(|(l, t, d)| unit(l, t, d)).collect())
        };
        let mut found = merge(done);
        contradictions::in_catalog(session, catalog, registry(), (languages, rules))
            .report(&mut found);
        Ok(found)
    })
}

/// Runs `work` with what makes testers of the examples of `catalog`, and the
/// registries they run on, over the processes `plugins` started. An example
/// whose registry could not be built runs on the in-process rules, and the
/// work is then an error.
pub(crate) fn testing<T>(
    session: &Session,
    catalog: &Catalog,
    plugins: &[Started],
    work: impl for<'a> FnOnce(&dyn Fn() -> RuleTester<'a>, &dyn Fn() -> Registry) -> Result<T>,
) -> Result<T> {
    let failed = Mutex::new(None);
    let version_files = session.version_files()?;
    // Planted rules are shown without the project's own local rules.
    let bare = session.with_local(None)?;
    let fresh = || registry(session, plugins, &failed);
    let tester = || {
        RuleTester::new(fresh, catalog)
            .planting(plant(&bare, catalog, (plugins, &failed)), session.orders())
            .plugin_env(session.config.sandbox().plugin_env.clone())
            .version_files(version_files.clone())
    };
    let done = work(&tester, &fresh)?;
    if let Some(e) = failed.lock().map_err(|e| e.to_string())?.take() {
        return Err(format!("plugins could not be started for every example: {e}").into());
    }
    Ok(done)
}

/// The examples of `rule` in `language`.
fn unit(language: &str, tester: &RuleTester<'_>, rule: &Rule) -> Unit {
    Unit {
        language: language.to_owned(),
        rule: rule.id().to_owned(),
        tested: tester.tested(rule),
    }
}

/// The units in their order, their lines prefixed with their language.
fn merge(units: Vec<Unit>) -> Found {
    let mut found = Found::default();
    for unit in units {
        let language = &unit.language;
        let prefixed = |lines: Vec<String>| -> Vec<String> {
            lines
                .into_iter()
                .map(|line| format!("[{language}] {line}"))
                .collect()
        };
        found.skipped.extend(prefixed(unit.tested.skipped));
        found
            .not_applicable
            .extend(prefixed(unit.tested.not_applicable));
        found.lacking.extend(unit.tested.lacking);
        found.review.extend(prefixed(unit.tested.review));
        found.spent += unit.tested.spent;
        for (example, findings) in unit.tested.reported {
            let at = (unit.rule.clone(), example);
            found.analysis.reported.insert(at, findings);
        }
        let total = unit.tested.spent.total();
        found.per_unit.push((unit.rule, language.clone(), total));
        found.failures.extend(prefixed(unit.tested.failures));
        let lines = unit.tested.conflicts.iter().map(Conflict::line).collect();
        found.conflicts.extend(prefixed(lines));
        found
            .analysis
            .declared
            .push((language.clone(), unit.tested.conflicts));
    }
    found
}

/// A registry over the processes of the start the calling worker uses; when it
/// cannot be built, the in-process rules alone, and `failed` says why.
fn registry(session: &Session, plugins: &[Started], failed: &Mutex<Option<String>>) -> Registry {
    let lane = rayon::current_thread_index().unwrap_or(0) % plugins.len().max(1);
    let note = |e: String| {
        if let Ok(mut failed) = failed.lock() {
            failed.get_or_insert(e);
        }
    };
    session.registry(plugins.get(lane)).unwrap_or_else(|e| {
        note(e.to_string());
        session.registry(None).unwrap_or_else(|e| {
            note(e.to_string());
            Registry::default()
        })
    })
}

/// The planting of examples: the local rules an example writes are loaded
/// over `catalog` and their rules registered, in a registry over the processes
/// of the start the calling worker uses, of a `session` without local rules,
/// so that a rule about rules is shown on rules of its own.
fn plant<'a>(
    session: &'a Session,
    catalog: &'a Catalog,
    (plugins, failed): (&'a [Started], &'a Mutex<Option<String>>),
) -> Plant<'a> {
    Box::new(move |files| {
        let registry = registry(session, plugins, failed);
        let (registry, catalog) =
            lighthouse_checks::planted(&session.comp, registry, catalog, files)?;
        Ok(Planted { registry, catalog })
    })
}
