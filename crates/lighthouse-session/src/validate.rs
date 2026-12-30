//! `lighthouse spec validate`: every spec document under some paths is read
//! against its kind, and what the documents say about each other is checked:
//! a rule's check and fix against the rules the bundled
//! plugins register, a project's rules and the projects it extends against the
//! rules and projects that exist, a rule's CEL against the CEL
//! compiler. Examples are checked for shape with the rule; running them
//! is `rule test` (or `--examples`).

use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use lighthouse_checks::Composition;
use lighthouse_model::{Format, Resource, documents, kind_of, resource};
use lighthouse_plugin::{Registry, plugin_of};
use lighthouse_rpc::{Found, PluginSpec, Registered, StartOptions};
use lighthouse_spec::{Catalog, Config, LOCAL_PACK, ProjectSpec, Rule};
use serde_json::Value;

use crate::{
    Result, Session, contradictions,
    project::{listed_bundled, natives, projects_over, settled, shipped},
    rules::test_catalog,
};

/// The rule that asks rules to be named well.
const RULE_NAMING: &str = "core/rule-naming";

/// What a validation read and found.
#[derive(Debug, Default)]
pub struct Validated {
    pub files: usize,
    pub documents: usize,
    pub problems: Vec<Problem>,
    /// What could not be checked in full, or was checked and is settled: not
    /// a problem, but never left out.
    pub notices: Vec<String>,
    /// One line per example the run of `--examples` left to a model's verdict:
    /// neither a problem nor a pass, and never left out.
    pub review: Vec<String>,
}

/// One thing wrong with one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub path: String,
    pub message: String,
}

/// The started plugins of the project and what starting them left to report,
/// or why they did not start.
type Plugins = std::result::Result<(Arc<Registry>, Registered), String>;

/// The languages the project's plugins provide, or why that is not known.
type Served = std::result::Result<BTreeSet<String>, String>;

/// The documents found, by what is done with them.
#[derive(Default)]
struct Sets {
    /// Catalog files (`Pack`, `Rule`, `SourceMap`) by
    /// the directory they lie in, with their path and text.
    catalogs: BTreeMap<PathBuf, BTreeMap<String, String>>,
    projects: Vec<(String, Resource<ProjectSpec>)>,
    /// Whether a directory holds a pack, so that it is a catalog root.
    packs: BTreeSet<PathBuf>,
}

impl Sets {
    fn add(&mut self, file: &Path, doc: Value, problems: &mut Vec<Problem>) {
        let label = file.display().to_string();
        let Some(kind) = kind_of(&doc).map(str::to_owned) else {
            problems.push(problem(&label, "no `kind`: not a resource"));
            return;
        };
        match kind.as_str() {
            "Project" => match resource::<ProjectSpec>(&label, &doc) {
                Ok(r) => self.projects.push((label, r)),
                Err(e) => problems.push(problem(&label, e)),
            },
            "Preset" | "RuleOverride" => {
                problems.push(problem(&label, format!("`{kind}` is not a kind")))
            }
            "Plugin" => {
                if let Err(e) = resource::<PluginSpec>(&label, &doc) {
                    problems.push(problem(&label, e));
                }
            }
            "Pack" | "Rule" | "Attribute" | "SourceMap" => {
                let dir = file.parent().unwrap_or(Path::new("")).to_owned();
                if kind == "Pack" {
                    self.packs.insert(dir.clone());
                }
                // Catalog loading re-reads the file; keep its text whole.
                if let Ok(text) = fs::read_to_string(file) {
                    self.catalogs
                        .entry(dir)
                        .or_default()
                        .insert(file.display().to_string(), text);
                }
            }
            other => problems.push(problem(&label, format!("unsupported kind `{other}`"))),
        }
    }

    fn check(
        &self,
        session: &Session,
        registry: &Arc<Registry>,
        examples: bool,
        (problems, notices, review): (&mut Vec<Problem>, &mut Vec<String>, &mut Vec<String>),
    ) -> Result<()> {
        let cel = session.comp.cel();
        let bundled: &Catalog = &session.base;
        let mut layered: Vec<(Catalog, Vec<String>)> = Vec::new();
        let known: BTreeSet<String> = session
            .catalog
            .projects()
            .names()
            .map(str::to_owned)
            .chain(self.projects.iter().map(|(_, p)| p.metadata.name.clone()))
            .collect();
        for (path, config) in &self.projects {
            self.project(path, config, &known, (session, registry), problems);
        }
        // Started at the first of the two questions that need them, once.
        let started = OnceCell::new();
        self.contradictions(session, &started, (problems, notices));
        let mut roots = BTreeSet::new();
        let mut named = BTreeSet::new();
        for (dir, files) in &self.catalogs {
            let at = self.catalog_root(dir).unwrap_or_else(|| dir.clone());
            let (loaded, shipped) = match self.catalog_root(dir) {
                Some(root) if !roots.insert(root.clone()) => continue,
                Some(root) => (
                    Catalog::load_over_embedded(&root, cel)
                        .map(|c| (root.display().to_string(), c)),
                    None,
                ),
                None => (
                    Catalog::from_local(by_file_name(files), cel)
                        .and_then(|local| Catalog::overlay(bundled, &local))
                        .map(|c| (dir.display().to_string(), c)),
                    Some(bundled),
                ),
            };
            match loaded {
                Ok((place, catalog)) => {
                    uids(&catalog, &place, problems);
                    let served = served_languages(plugins(session, &started));
                    languages(&catalog, shipped, (&served, &place), problems);
                    if named.insert(at.clone()) {
                        naming((session, registry), &at, problems)?;
                    }
                    let ids = |keep: fn(&Rule) -> bool| {
                        catalog
                            .rules()
                            .filter(|d| keep(d) && bundled.rule(d.id()).is_none())
                            .map(|d| d.id().to_owned())
                            .collect::<Vec<String>>()
                    };
                    built(
                        &session.comp,
                        &catalog,
                        &ids(|d| d.automated()),
                        &place,
                        problems,
                    );
                    // Every rule with a check shows its examples, a model's too.
                    let tested = ids(|d| d.has_check());
                    layered.push((catalog, tested));
                }
                Err(e) => problems.push(problem(&dir.display().to_string(), e)),
            }
        }
        if examples && problems.is_empty() {
            for (catalog, own) in layered.iter().filter(|(_, own)| !own.is_empty()) {
                let (report, _) = test_catalog(session, catalog, own, None, None)?;
                problems.extend(report.failures.iter().map(|f| problem("examples", f)));
                review.extend(report.review.iter().cloned());
            }
        }
        Ok(())
    }

    /// The contradictions the params and overrides of each project make among
    /// the rules in force for the files of the project, found by the
    /// search a run makes. A project that does not load is reported already.
    fn contradictions(
        &self,
        session: &Session,
        started: &OnceCell<Plugins>,
        (problems, notices): (&mut Vec<Problem>, &mut Vec<String>),
    ) {
        for (path, project) in &self.projects {
            let Ok(config) = Config::from_resource(project.clone()) else {
                continue;
            };
            if problems.iter().any(|p| p.path == *path) {
                continue;
            }
            if session.unloaded.is_some() {
                notices.push(format!(
                    "{path}: the search for contradictions was not done: the project does not load"
                ));
                continue;
            }
            let Ok((registry, _)) = plugins(session, started) else {
                notices.push(format!(
                    "{path}: the search for contradictions was not done: the plugins did not start"
                ));
                continue;
            };
            let config = config.enabling(registry.manifests().iter().map(|m| m.id.as_str()));
            let searched = contradictions::in_project(session, registry, config, path);
            problems.extend(
                searched
                    .failures
                    .into_iter()
                    .map(|message| problem(path, message)),
            );
            notices.extend(
                searched
                    .settled
                    .into_iter()
                    .map(|line| format!("{path}: {line}")),
            );
            notices.extend(searched.unsearched);
        }
    }

    /// The root of the catalog a directory belongs to: the parent of the
    /// directory of its pack. `None` when no pack lies above it: the files
    /// are a project's local layer.
    fn catalog_root(&self, dir: &Path) -> Option<PathBuf> {
        dir.ancestors()
            .find(|d| self.packs.contains(*d))
            .map(|pack| pack.parent().unwrap_or(pack).to_owned())
    }

    fn project(
        &self,
        path: &str,
        project: &Resource<ProjectSpec>,
        known: &BTreeSet<String>,
        (session, registry): (&Session, &Registry),
        problems: &mut Vec<Problem>,
    ) {
        let config = match Config::from_resource(project.clone()) {
            Ok(config) => config,
            Err(e) => {
                problems.push(problem(path, e));
                return;
            }
        };
        let bundled = match crate::libraries()
            .and_then(|libs| lighthouse_checks::ids(&session.comp, &libs).map_err(Into::into))
        {
            Ok(ids) => ids,
            Err(e) => {
                problems.push(problem(path, e));
                return;
            }
        };
        problems.extend(listed_bundled(&config, &bundled).map(|why| problem(path, why)));
        let provided = match provided_by(session, &config, path) {
            Ok(provided) => provided,
            Err(why) => {
                problems.push(problem(path, why));
                return;
            }
        };
        let missing = |name: &str| {
            let pack = name.split_once('/')?.0;
            let known = bundled.iter().any(|id| id == pack)
                || pack == LOCAL_PACK
                || config.lists(pack)
                || provided.packs().iter().any(|p| p.id == pack);
            (!known).then(|| session.missing_pack(name, pack))
        };
        let rules = || {
            let overrides = project.spec.overrides.iter();
            let overridden = overrides.flat_map(|o| o.rules.keys());
            project.spec.rules.keys().chain(overridden)
        };
        for name in project.spec.extends.iter().chain(rules()) {
            if let Some(why) = missing(name) {
                problems.push(problem(path, why));
            }
        }
        // What the project's own rules provide is not known when they did not load.
        let unread = |name: &str| session.unloaded.is_some() && plugin_of(name) == LOCAL_PACK;
        for name in project.spec.extends.iter().filter(|n| {
            !known.contains(*n)
                && !unread(n)
                && !provided.projects().names().any(|p| p == n.as_str())
        }) {
            if missing(name).is_none() {
                problems.push(problem(path, format!("extends unknown project `{name}`")));
            }
        }
        known_rules(path, rules(), registry, &provided, problems);
    }
}

/// Validates the documents under `paths` (files or directories).
/// `examples` also runs the examples of the rules found, in the languages
/// the project's plugins provide.
pub fn validate_paths(session: &Session, paths: &[PathBuf], examples: bool) -> Result<Validated> {
    let mut found = Validated::default();
    let mut files = Vec::new();
    for path in paths {
        collect(session, path, &mut files)?;
    }
    files.sort();
    files.dedup();
    // A local rule that does not build is reported with the documents that
    // hold it, not as a failure of validating them, so it is left out.
    let registry = session.registry(None).or_else(|_| {
        lighthouse_checks::registry(&session.comp, crate::libraries()?)
            .map_err(|e| Box::<dyn std::error::Error + Send + Sync>::from(e.to_string()))
    })?;
    let registry = Arc::new(registry);
    let mut sets = Sets::default();
    for file in &files {
        let Some(format) = Format::of_path(file) else {
            continue;
        };
        found.files += 1;
        let label = file.display().to_string();
        let text = fs::read_to_string(file)?;
        match documents(format, &label, &text) {
            Ok(docs) => {
                for doc in docs {
                    found.documents += 1;
                    sets.add(file, doc, &mut found.problems);
                }
            }
            Err(e) => found.problems.push(problem(&label, e)),
        }
    }
    sets.check(
        session,
        &registry,
        examples,
        (&mut found.problems, &mut found.notices, &mut found.review),
    )?;
    // What keeps the project from loading may lie outside `paths`.
    if let Some(why) = &session.unloaded
        && !found.problems.iter().any(|p| why.contains(&p.message))
    {
        let root = session.root.display().to_string();
        let message = format!("the project does not load: {why}");
        found.problems.push(problem(&root, message));
    }
    Ok(found)
}

/// The bundled catalog with the catalogs of the plugins `config` lists, itself
/// or by a project it extends, found from the directory of the document at
/// `path`.
fn provided_by(
    session: &Session,
    config: &Config,
    path: &str,
) -> std::result::Result<Catalog, String> {
    let dir = Path::new(path).parent().unwrap_or(Path::new(""));
    let search = session.plugin_dirs();
    let local = session.local.as_ref();
    // The local layer is not stacked over these catalogs: it may name rules
    // of plugins that `config` does not list.
    let found = crate::compose().and_then(|comp| {
        let load = |listed: &[Found]| {
            let comp = comp.with_natives(natives(listed)?)?;
            let base = shipped(&comp, listed)?;
            Ok((projects_over(&base, local)?, base))
        };
        let projects = projects_over(comp.bundled()?, local)?;
        settled(config, &projects, (dir, &search), load)
    });
    found.map(|(_, _, base)| base).map_err(|e| e.to_string())
}

/// What building the checks and fixes of the rules `own` says is wrong
/// with them: an expression that does not compile, a function that does not
/// exist, a variable a function cannot see.
fn built(
    comp: &Composition,
    catalog: &Catalog,
    own: &[String],
    place: &str,
    problems: &mut Vec<Problem>,
) {
    let packs: BTreeSet<&str> = own
        .iter()
        .filter_map(|id| id.split_once('/').map(|(pack, _)| pack))
        .collect();
    match lighthouse_checks::Checks::all(comp, packs, catalog) {
        Ok(made) => problems.extend(
            made.into_iter()
                .filter_map(|made| made.err())
                .map(|e| problem(place, e)),
        ),
        Err(e) => problems.push(problem(place, e)),
    }
}

fn collect(session: &Session, path: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    if path.is_file() {
        files.push(path.to_owned());
        return Ok(());
    }
    if !path.is_dir() {
        return Err(format!("{}: no such file or directory", path.display()).into());
    }
    let listing = session.project_files(path)?.list();
    files.extend(listing.files.iter().map(|f| path.join(f)));
    Ok(())
}

fn problem(path: &str, message: impl ToString) -> Problem {
    Problem {
        path: path.to_owned(),
        message: message.to_string(),
    }
}

/// The rules written under `root` are named the way `core/rule-naming`
/// asks: the rule runs over them like it does over any project, and each
/// finding is a problem of the file it is in.
fn naming(
    (session, registry): (&Session, &Arc<Registry>),
    root: &Path,
    problems: &mut Vec<Problem>,
) -> Result<()> {
    let config = Config::parse_inline(&format!(
        "plugins = [\"core\"]\n[rules]\n\"{RULE_NAMING}\" = \"warn\"\n"
    ))?;
    let engine =
        session.engine_with(Arc::clone(registry), config, session.comp.bundled()?, root)?;
    let outcome = engine.check(&[], &[RULE_NAMING.to_owned()])?;
    problems.extend(outcome.diagnostics.iter().map(|d| {
        let at = root.join(&d.file);
        problem(
            &format!("{}:{}", at.display(), d.span.start.line),
            &d.message,
        )
    }));
    Ok(())
}

/// A rule named in configuration exists, when its plugin is one that runs in
/// this process; rules of external plugins cannot be known without starting
/// them.
fn known_rules<'a>(
    path: &str,
    rules: impl Iterator<Item = &'a String>,
    registry: &Registry,
    bundled: &Catalog,
    problems: &mut Vec<Problem>,
) {
    for id in rules {
        let in_process = registry.has_plugin(plugin_of(id));
        if in_process && registry.checker(id).is_none() && bundled.rule(id).is_none() {
            problems.push(problem(
                path,
                format!("rule `{id}` is not registered by its plugin"),
            ));
        }
    }
}

fn by_file_name(files: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    files
        .iter()
        .map(|(path, text)| {
            let name = Path::new(path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.clone());
            (name, text.clone())
        })
        .collect()
}

/// The project's plugins, started when `started` holds none yet.
fn plugins<'a>(session: &Session, started: &'a OnceCell<Plugins>) -> &'a Plugins {
    started.get_or_init(|| {
        let (registry, started) = session
            .start_plugins(&StartOptions::default())
            .map_err(|e| e.to_string())?;
        Ok((Arc::new(registry), started.registered))
    })
}

/// The ids of the languages the started plugins provide, or why that is not
/// known.
fn served_languages(plugins: &Plugins) -> Served {
    let (registry, registered) = plugins.as_ref().map_err(Clone::clone)?;
    if let Some(part) = registered.incomplete.first() {
        return Err(format!("a language plugin did not start: {}", part.reason));
    }
    Ok(registry
        .languages()
        .iter()
        .map(|language| language.provider.manifest().id.clone())
        .collect())
}

/// A rule lists only languages a plugin provides, as a rule lists only the
/// languages its linter supports. The rules of `shipped` are not asked,
/// since a project need not run every language they cover.
fn languages(
    catalog: &Catalog,
    shipped: Option<&Catalog>,
    (served, place): (&Served, &str),
    problems: &mut Vec<Problem>,
) {
    let listed = catalog
        .rules()
        .filter(|d| !d.languages.is_empty())
        .filter(|d| shipped.is_none_or(|s| s.rule(d.id()).is_none()))
        .collect::<Vec<_>>();
    if listed.is_empty() {
        return;
    }
    let served = match served {
        Ok(served) => served,
        Err(why) => {
            problems.push(problem(
                place,
                format!("`languages` cannot be checked: {why}"),
            ));
            return;
        }
    };
    for rule in listed {
        for language in rule.languages.keys().filter(|l| !served.contains(*l)) {
            problems.push(problem(
                place,
                format!(
                    "{}: `languages` lists `{language}`, which no plugin of the project provides",
                    rule.id()
                ),
            ));
        }
    }
}

/// Every rule has the `uid` its findings are identified by.
fn uids(catalog: &Catalog, path: &str, problems: &mut Vec<Problem>) {
    for rule in catalog.rules() {
        if rule.uid().is_none() {
            problems.push(problem(
                path,
                format!(
                    "{}: has no `metadata.uid`; add a UUID v4 under `metadata`",
                    rule.id()
                ),
            ));
        }
    }
}
