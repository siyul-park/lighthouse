//! Applying the rules as queries of the graph: what each rule is to judge in
//! each file, as the configuration sets it, and the pull of the findings of
//! every (rule, file) pair side by side.
//!
//! A rule whose findings are a node (`findings`) is pulled; one that is not
//! (a rule that reads the directives, one whose models are asked this run, one
//! about the project's own documents, a command that reads more than the files)
//! is judged here every run, through the same function.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use lighthouse_graph::{Durability, Error as GraphError, Graph};
use lighthouse_model::ucm::{Applicability, Unmet};
use lighthouse_plugin::{
    Asked, BATCH, COMMAND, CheckConfig, FINDINGS, Findings, Judging, Key, PROJECT_STATE, READS,
    Reads, Runtime, TOOL, judge, run_batches, set_check_config,
};
use lighthouse_protocol::hash::Hasher;
use lighthouse_spec::AttributeParams;

use super::{
    phases::{answered, in_pool},
    *,
};
use crate::tools;

/// What a phase of a run is to judge, and what was noted while choosing.
#[derive(Default)]
pub(super) struct Plan<'s> {
    files: Vec<FilePlan<'s>>,
    project: Vec<Task<'s>>,
    gathered: Gathered,
}

/// What is to be judged in one file.
pub(super) struct FilePlan<'s> {
    input: &'s Input,
    resolved: Arc<lighthouse_spec::Rules>,
    tasks: Vec<Task<'s>>,
}

/// One rule over one file (the project when there is none).
pub(super) struct Task<'r> {
    rule: &'r dyn Checker,
    level: Severity,
    config: CheckConfig,
    variant: String,
    /// The findings are a node of the graph.
    node: bool,
}

/// What is known of a run that every rule is judged with.
#[derive(Clone, Copy)]
pub(super) struct Judgment<'a> {
    pub rules: &'a [&'a dyn Checker],
    pub inputs: &'a [&'a Input],
    pub project: &'a Stated,
    pub models: &'a dyn lighthouse_plugin::Models,
    /// Whether texts stand in place of files.
    pub overlaid: bool,
}

impl Plan<'_> {
    /// The findings nodes the plan is made of: the tasks of the rules that are
    /// not nodes read the files and the index, which the run's state holds.
    pub(super) fn nodes(&self) -> Vec<(String, String, String)> {
        let key = |task: &Task, file: &str| {
            (
                task.rule.manifest().id.clone(),
                file.to_owned(),
                task.variant.clone(),
            )
        };
        let mut keys = Vec::new();
        for file in &self.files {
            let name = file.input.file.path.to_string_lossy();
            keys.extend(file.tasks.iter().filter(|t| t.node).map(|t| key(t, &name)));
        }
        keys.extend(self.project.iter().filter(|t| t.node).map(|t| key(t, "")));
        keys
    }

    /// Keeps the tasks of `nodes` and no other.
    fn retain(&mut self, nodes: &BTreeSet<(String, String, String)>) {
        let kept = |task: &Task, file: &str| {
            task.node && {
                let id = task.rule.manifest().id.clone();
                nodes.contains(&(id, file.to_owned(), task.variant.clone()))
            }
        };
        for planned in &mut self.files {
            let name = planned.input.file.path.to_string_lossy();
            planned.tasks.retain(|task| kept(task, &name));
        }
        self.project.retain(|task| kept(task, ""));
    }
}

impl Engine {
    /// Chooses, for each file and the project, the rules to judge and how:
    /// the rules that read the directives (`after`), or those that do not.
    pub(super) fn plan<'s>(&self, run: &Judgment<'s>, after: bool) -> Result<Plan<'s>, Error> {
        let files: Vec<Result<(FilePlan<'s>, Gathered), Error>> = in_pool(|| {
            run.inputs
                .par_iter()
                .map(|input| self.plan_file(run, input, after))
                .collect()
        });
        let mut plan = Plan::default();
        for planned in files {
            let (file, gathered) = planned?;
            plan.gathered.merge(gathered);
            plan.files.push(file);
        }
        if !after {
            plan.project = self.plan_project(run, &mut plan.gathered)?;
        }
        Ok(plan)
    }

    fn plan_file<'s>(
        &self,
        run: &Judgment<'s>,
        input: &'s Input,
        after: bool,
    ) -> Result<(FilePlan<'s>, Gathered), Error> {
        let mut gathered = Gathered::default();
        let resolved =
            self.config
                .resolve(&input.file.path, &input.file.language, &self.projects)?;
        // What the merged model says of the file: a provider may know it is
        // generated where the host, reading it, did not.
        let file = run.project.file(&input.file.path).unwrap_or(&input.file);
        let configured =
            self.config
                .attribute_params(&input.file.path, &input.file.language, &self.projects)?;
        let mut tasks = Vec::new();
        for rule in run.rules.iter().filter(|r| {
            r.manifest().scope == RunScope::File
                && if after {
                    r.after_suppression()
                } else {
                    r.before_suppression()
                }
        }) {
            let Some((params, level, applies)) =
                self.judged(run.project, *rule, &resolved, file, &mut gathered)
            else {
                continue;
            };
            let read =
                self.resolved_params(&rule.attributes(), &configured, file.analysis_language())?;
            tasks.push(self.task(run, *rule, (params, level, applies), read));
        }
        Ok((
            FilePlan {
                input,
                resolved,
                tasks,
            },
            gathered,
        ))
    }

    fn plan_project<'s>(
        &self,
        run: &Judgment<'s>,
        gathered: &mut Gathered,
    ) -> Result<Vec<Task<'s>>, Error> {
        let languages: BTreeSet<usize> = run.inputs.iter().map(|i| i.language).collect();
        let resolved = self.config.resolve(Path::new(""), "", &self.projects)?;
        let mut tasks = Vec::new();
        for rule in run
            .rules
            .iter()
            .filter(|r| r.manifest().scope == RunScope::Project)
        {
            let meta = rule.manifest();
            let Some(config) = resolved.get(&meta.id) else {
                continue;
            };
            let Some(level) = config.level else { continue };
            let missing = languages.iter().find_map(|&l| {
                let language = &self.provider(l).manifest().id;
                let unmet = self.gate(*rule, language).err()?;
                Unmet::first_capability(&unmet)
            });
            if let Some(missing) = missing {
                gathered.notices.insert(format!(
                    "{}: skipped, missing capability {missing}",
                    meta.id
                ));
                gathered.unsettled.insert((meta.id.clone(), None));
                continue;
            }
            let applies = self.applies(&meta.applicability, config);
            tasks.push(self.task(
                run,
                *rule,
                (&config.params, level, applies),
                BTreeMap::new(),
            ));
        }
        Ok(tasks)
    }

    fn task<'s>(
        &self,
        run: &Judgment<'s>,
        rule: &'s dyn Checker,
        (params, level, applies): (&Params, Severity, Applicability),
        attributes: BTreeMap<String, Params>,
    ) -> Task<'s> {
        let meta = rule.manifest();
        let config =
            CheckConfig::of(params, applies, self.rule_setting(rule)).with_attributes(attributes);
        let node = meta.digest.is_some()
            // Texts that stand in place of files are not in the state of the
            // project, and a node would read the files of one file alone.
            && !(run.overlaid && rule.reads_project())
            && !self.documented.contains(&meta.id)
            && !(rule.reviews() && run.models.asks(&meta.id));
        Task {
            rule,
            level,
            variant: config.variant(),
            config,
            node,
        }
    }

    /// The params of the attributes `ids`, at a file of `language` where the
    /// project configures `configured`: the defaults, the language's values
    /// and the configured ones, as the witness resolves them.
    fn resolved_params(
        &self,
        ids: &[impl AsRef<str>],
        configured: &AttributeParams,
        language: &str,
    ) -> Result<AttributeParams, Error> {
        let none = Params::new();
        ids.iter()
            .map(|id| {
                let id = id.as_ref();
                let attribute =
                    self.attributes
                        .get(id)
                        .ok_or_else(|| lighthouse_spec::Error::Invalid {
                            id: id.to_owned(),
                            reason: "the catalog has no such attribute".to_owned(),
                        })?;
                let params = attribute
                    .resolve_params(configured.get(id).unwrap_or(&none), Some(language))?;
                Ok((id.to_owned(), params))
            })
            .collect()
    }

    /// What the way `rule` judges depends on besides the code: the plugins,
    /// how the languages are configured, and the checker's digest. The
    /// build is the `binary` version, which every node reads.
    pub(super) fn rule_setting(&self, rule: &dyn Checker) -> String {
        let mut hasher = Hasher::new();
        hasher.update(self.setting());
        hasher.update(rule.manifest().digest.as_deref().unwrap_or_default());
        hasher.hex()
    }

    /// What every rule and fix depends on besides the code: the plugins and
    /// how the languages are configured.
    pub(crate) fn setting(&self) -> String {
        let mut hasher = Hasher::new();
        for plugin in self.registry.manifests() {
            hasher.update(&plugin.id);
            hasher.update(&plugin.version);
        }
        // What the plugins add to the environment of every program.
        for (name, value) in &self.ws.sandbox.plugin_env {
            hasher.update(name);
            hasher.update(value);
        }
        // Maps of sorted keys: the same configuration is the same text.
        let maps = [
            serde_json::to_string(&self.ws.languages),
            serde_json::to_string(&self.ws.test_naming),
        ];
        for map in maps {
            hasher.update(map.unwrap_or_default());
        }
        hasher.hex()
    }

    /// Asks the rules of `asked` again, at the files it names and no other:
    /// whether each said what it said there.
    pub(super) fn ask_again(
        &self,
        graph: &mut Graph,
        run: &Judgment,
        asked: &Asked,
        timings: &mut Timings,
    ) -> Result<bool, Error> {
        let rules: Vec<&dyn Checker> = run
            .rules
            .iter()
            .copied()
            .filter(|rule| asked.keys().any(|node| node.0 == rule.manifest().id))
            .collect();
        let files: BTreeSet<&str> = asked.keys().map(|node| node.1.as_str()).collect();
        let inputs: Vec<&Input> = run
            .inputs
            .iter()
            .copied()
            .filter(|input| files.contains(&*input.file.path.to_string_lossy()))
            .collect();
        let some = Judgment {
            rules: &rules,
            inputs: &inputs,
            ..*run
        };
        let mut plan = self.plan(&some, false)?;
        plan.retain(&asked.keys().cloned().collect());
        let nodes = plan.nodes();
        if nodes.len() != asked.len() {
            return Ok(false);
        }
        self.judging_inputs(graph, &plan, run)?;
        // What each said, a failure too, is in the runtime.
        in_pool(|| graph.par_map(nodes, |graph, node| drop(graph.query(&FINDINGS, node))));
        timings.findings_run += findings_run(graph);
        Ok(Runtime::of(graph)?.answers() == *asked)
    }

    /// Sets what the nodes of the plan read: how each rule is configured, the
    /// programs they run, and the files each program is run over together.
    pub(super) fn judging_inputs(
        &self,
        graph: &mut Graph,
        plan: &Plan,
        run: &Judgment,
    ) -> Result<(), Error> {
        let mut seen = BTreeSet::new();
        let mut batching = false;
        let mut programs = BTreeSet::new();
        let tasks = plan
            .files
            .iter()
            .flat_map(|file| &file.tasks)
            .chain(&plan.project)
            .filter(|task| task.node);
        for task in tasks {
            let id = &task.rule.manifest().id;
            if seen.insert((id.clone(), task.variant.clone())) {
                set_check_config(graph, id, task.config.clone())?;
            }
            batching |= task.rule.batches();
            programs.extend(task.rule.manifest().tools.iter().cloned());
        }
        self.params_in_force(graph, run)?;
        self.program_reads(graph, plan, run)?;
        COMMAND.register(graph)?;
        let tools: Vec<String> = programs.into_iter().collect();
        for (tool, identity) in
            tools::identities(graph, &self.ws.root, run.project.files(), &tools)?
        {
            graph.set_input(&TOOL, &tool, identity, Durability::Stable)?;
        }
        if batching {
            self.set_batches(graph, run)?;
            run_batches(graph, batches_of(graph, plan)?)?;
        }
        Ok(())
    }

    /// Sets what the programs of the plan that say what they read are kept by:
    /// the listed files their globs match and what the providers say they
    /// read. Texts that stand in place of files are not on the disk a program
    /// reads, so then it is kept as one that says nothing.
    fn program_reads(&self, graph: &mut Graph, plan: &Plan, run: &Judgment) -> Result<(), Error> {
        let tasks = plan.files.iter().flat_map(|file| &file.tasks);
        let wanted: BTreeSet<Vec<String>> = tasks
            .chain(&plan.project)
            .flat_map(|task| task.rule.program_reads())
            .collect();
        if wanted.is_empty() {
            return Ok(());
        }
        let listed = graph.query(&lighthouse_spec::FILES, &())?;
        let mut stated = BTreeSet::new();
        for unit in lighthouse_graph::keys(graph, &crate::graph::FRAGMENT) {
            let stored = graph.input(&crate::graph::FRAGMENT, &unit)?;
            let reads = stored.iter().flat_map(|stored| &stored.reads);
            stated.extend(reads.map(|read| (read.path.clone(), read.hash.clone())));
        }
        // What a stated directory holds is read too: what a package embeds
        // lies in one, and only its name is in the hash of the directory.
        let root = self.ws.root.canonicalize().unwrap_or(self.ws.root.clone());
        let inside = |path: &str| {
            Path::new(path)
                .strip_prefix(&root)
                .ok()
                .map(lighthouse_spec::key)
        };
        let held: BTreeSet<String> = stated.iter().filter_map(|(path, _)| inside(path)).collect();
        for reads in wanted {
            let globs = lighthouse_spec::glob_set(&reads)?;
            let mut hasher = Hasher::new();
            hasher.update(&self.setup);
            let read = |path: &&String| {
                let directory = Path::new(path).parent().unwrap_or(Path::new(""));
                globs.is_match(path) || held.contains(&lighthouse_spec::key(directory))
            };
            for path in listed.iter().filter(read) {
                hasher.part(path);
                hasher.part(graph.query(&lighthouse_spec::CONTENT, path)?.blake3);
            }
            for (path, hash) in &stated {
                hasher.part(path);
                hasher.part(hash);
            }
            let mut state = hasher.hex();
            if run.overlaid {
                let project = graph.input(&PROJECT_STATE, &())?;
                state = project.map(|state| state.as_ref().clone()).unwrap_or(state);
            }
            let key = serde_json::to_string(&reads)
                .map_err(|e| lighthouse_graph::Error::Encode(e.to_string()))?;
            graph.set_input(&READS, &key, state, Durability::Volatile)?;
        }
        Ok(())
    }

    /// Sets the params of every attribute at every file, judged or not: a
    /// relation of a subject may lead to any, and an attribute there takes the
    /// params in force there.
    fn params_in_force(&self, graph: &mut Graph, run: &Judgment) -> Result<(), Error> {
        let Some(attribute_source) = self.registry.attribute_source() else {
            return Ok(());
        };
        // Whatever the run selects, so that what it keeps does not depend on
        // the selection.
        let configurable: Vec<&String> = self
            .attributes
            .iter()
            .filter(|(_, attribute)| attribute.params.is_some())
            .map(|(id, _)| id)
            .collect();
        // Files of one language under one configuration share their params.
        let mut groups: BTreeMap<(String, &str), (AttributeParams, Vec<&Path>)> = BTreeMap::new();
        for file in run.project.files() {
            let configured =
                self.config
                    .attribute_params(&file.path, &file.language, &self.projects)?;
            let text = serde_json::to_string(&configured).map_err(|e| {
                lighthouse_spec::Error::Config(format!("the attribute params: {e}"))
            })?;
            groups
                .entry((text, file.analysis_language()))
                .or_insert_with(|| (configured, Vec::new()))
                .1
                .push(&file.path);
        }
        for ((_, language), (configured, files)) in groups {
            let params = self.resolved_params(&configurable, &configured, language)?;
            attribute_source.attribute_params(graph, &files, params)?;
        }
        Ok(())
    }

    /// For each file, the files of its batch: those of its unit when its
    /// language has units, else those of its directory.
    fn set_batches(&self, graph: &mut Graph, run: &Judgment) -> Result<(), Error> {
        let mut by_directory: BTreeMap<(&str, &Path), Vec<String>> = BTreeMap::new();
        for input in run.inputs {
            let path = input.file.path.as_path();
            by_directory
                .entry((&input.file.language, path.parent().unwrap_or(Path::new(""))))
                .or_default()
                .push(path.to_string_lossy().into_owned());
        }
        let languages: BTreeSet<&str> = run
            .inputs
            .iter()
            .map(|i| i.file.language.as_str())
            .collect();
        let mut units: BTreeMap<(&str, String), Vec<String>> = BTreeMap::new();
        for language in languages {
            for unit in graph
                .query(&crate::graph::UNITS, &language.to_owned())?
                .iter()
            {
                for file in &unit.files {
                    units.insert((language, file.clone()), unit.files.clone());
                }
            }
        }
        for input in run.inputs {
            let path = input.file.path.as_path();
            let name = path.to_string_lossy().into_owned();
            let batch = units
                .get(&(input.file.language.as_str(), name.clone()))
                .or_else(|| {
                    by_directory.get(&(
                        input.file.language.as_str(),
                        path.parent().unwrap_or(Path::new("")),
                    ))
                })
                .cloned()
                .unwrap_or_else(|| vec![name.clone()]);
            graph.set_input(&BATCH, &name, batch, Durability::Volatile)?;
        }
        Ok(())
    }

    /// Judges what the plan holds: the nodes are pulled side by side through
    /// the graph, the rest are judged here; what they found comes back in a
    /// fixed order: the findings of each file in file order, rule by rule,
    /// then those of the project rules in rule order.
    pub(super) fn judge_plan(
        &self,
        scene: &Scene,
        mut plan: Plan,
        timings: &mut Timings,
    ) -> Result<Gathered, Error> {
        let graph = scene.graph;
        let key = |task: &Task, file: &str| {
            (
                task.rule.manifest().id.clone(),
                file.to_owned(),
                task.variant.clone(),
            )
        };
        let mut keys = Vec::new();
        for file in &plan.files {
            let name = file.input.file.path.to_string_lossy();
            keys.extend(file.tasks.iter().filter(|t| t.node).map(|t| key(t, &name)));
        }
        keys.extend(plan.project.iter().filter(|t| t.node).map(|t| key(t, "")));
        let pulled = keys.len();
        let releases = Arc::new(releases(&plan));
        let registry = self.registry.clone();
        let mut nodes = in_pool(|| {
            graph.par_map(keys, move |graph, key| {
                let found = graph.query(&FINDINGS, key);
                if let (Some((left, reads)), Some(attribute_source)) =
                    (releases.get(&key.1), registry.attribute_source())
                    && left.fetch_sub(1, Ordering::AcqRel) == 1
                {
                    for (kind, reads) in reads {
                        attribute_source.release(graph, (kind, reads), &key.1)?;
                    }
                }
                found
            })
        })
        .into_iter();
        let direct: Vec<Result<Direct, Error>> = in_pool(|| {
            plan.files
                .par_iter()
                .map(|file| self.judge_directly(scene, file))
                .collect()
        });
        let mut all = std::mem::take(&mut plan.gathered);
        for (file, direct) in plan.files.iter().zip(direct) {
            let mut direct = direct?;
            let path = Some(file.input.file.path.as_path());
            for (at, task) in file.tasks.iter().enumerate() {
                let result = if task.node {
                    nodes.next().expect("a result for each node")
                } else {
                    direct.results.remove(&at).expect("a result for each task")
                };
                all.settle((&task.rule.manifest().id, task.level), path, result)?;
            }
            all.answer(direct.answered);
        }
        for task in &plan.project {
            let result = if task.node {
                nodes.next().expect("a result for each node")
            } else {
                self.judge_task(scene, task, "")
            };
            all.settle((&task.rule.manifest().id, task.level), None, result)?;
        }
        let run = findings_run(graph);
        timings.findings_run += run;
        timings.findings_green += pulled.saturating_sub(run);
        let runtime = Runtime::of(graph)?;
        all.times = runtime.take_times();
        timings.add_attributes(runtime.take_attributes());
        Ok(all)
    }

    /// Judges the tasks of a file that are no node, and settles the models
    /// they queued.
    fn judge_directly(&self, scene: &Scene, file: &FilePlan) -> Result<Direct, Error> {
        let name = file.input.file.path.to_string_lossy().into_owned();
        let mut direct = Direct::default();
        for (at, task) in file.tasks.iter().enumerate().filter(|(_, t)| !t.node) {
            direct
                .results
                .insert(at, self.judge_task(scene, task, &name));
        }
        if direct.results.is_empty() {
            return Ok(direct);
        }
        // Settle the models queued by this phase with the same resolved levels.
        for (rule, found) in scene.models.flush(&name) {
            let Some(level) = file.resolved.get(&rule).and_then(|config| config.level) else {
                continue;
            };
            direct
                .answered
                .extend(found.into_iter().map(|d| answered(d, level)));
        }
        Ok(direct)
    }

    fn judge_task(
        &self,
        scene: &Scene,
        task: &Task,
        file: &str,
    ) -> Result<Arc<Findings>, GraphError> {
        let judging = Judging {
            models: scene.models,
            directives: scene.directives,
            workspace: Some(scene.workspace),
            documents: scene.stated.documents(),
        };
        judge(
            scene.graph,
            &task.rule.manifest().id,
            file,
            &task.config,
            &judging,
        )
        .map(Arc::new)
    }

    /// Judges the rules that read the directives (`said`), which the engine
    /// knows once the other rules' findings are: the rules judge each file that
    /// has a directive. What they find is not itself suppressed.
    pub(super) fn judge_directives(
        &self,
        scene: &Scene,
        inputs: &[&Input],
        timings: &mut Timings,
    ) -> Result<Gathered, Error> {
        let run = Judgment {
            rules: scene.rules,
            overlaid: !scene.workspace.overlays.is_empty(),
            inputs,
            project: scene.stated,
            models: scene.models,
        };
        let plan = self.plan(&run, true)?;
        self.judge_plan(scene, plan, timings)
    }
}

/// What the tasks of a file that are no node found.
#[derive(Default)]
struct Direct {
    results: BTreeMap<usize, Result<Arc<Findings>, GraphError>>,
    answered: Vec<Diagnostic>,
}

/// What the nodes of one file read of its subjects, and how many of them are
/// still to run: the last drops the subjects, which nothing else holds.
type Releases = HashMap<String, (AtomicUsize, Vec<(&'static str, Reads)>)>;

/// The findings nodes the graph ran since it was last asked.
fn findings_run(graph: &Graph) -> usize {
    let executed = graph.take_executed();
    executed
        .iter()
        .filter(|label| label.starts_with("findings("))
        .count()
}

/// The files whose subjects can be dropped once their nodes ran: those whose
/// tasks that read subjects are all nodes.
fn releases(plan: &Plan) -> Releases {
    let mut releases = Releases::new();
    for file in &plan.files {
        let reading = |t: &&Task| t.rule.reads().is_some();
        if file.tasks.iter().filter(reading).any(|t| !t.node) {
            continue;
        }
        let reads = file.tasks.iter().filter_map(|t| t.rule.reads()).collect();
        let nodes = file.tasks.iter().filter(|t| t.node).count();
        let name = file.input.file.path.to_string_lossy().into_owned();
        releases.insert(name, (AtomicUsize::new(nodes), reads));
    }
    releases
}

/// The batches the nodes of the plan read: of each rule that runs a program
/// over a batch, the files of the batch of each file it judges.
fn batches_of(graph: &Graph, plan: &Plan) -> Result<Vec<Key>, GraphError> {
    let mut batches = BTreeSet::new();
    for file in &plan.files {
        let name = file.input.file.path.to_string_lossy().into_owned();
        let Some(files) = graph.input(&BATCH, &name)? else {
            continue;
        };
        for task in file.tasks.iter().filter(|t| t.node && t.rule.batches()) {
            let id = task.rule.manifest().id.clone();
            batches.insert((id, task.variant.clone(), files.as_ref().clone()));
        }
    }
    Ok(batches.into_iter().collect())
}
