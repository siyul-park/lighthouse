//! Findings as queries: `findings(rule, file, variant)` runs the rule over the
//! graph's view of the model for one file (the project when the file is empty)
//! and gives what it found. What the rule reads of the model, of the text of
//! its file and of the commands it runs is recorded as the dependencies of its
//! query, so an edit that moves none of them runs it for no file, and the trace
//! is the key.
//!
//! What the rule was configured with (its params, the code it is to judge, and
//! what its way of judging depends on besides the code) is the input `judged`
//! under the `variant` that tells the configurations of a rule apart.

use std::{
    any::Any,
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{
        Arc, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use lighthouse_graph::{Durability, Error, Graph, Input, Query, VERSION};
use lighthouse_model::{
    AttributeParams, Diagnostic, Params,
    ucm::{Applicability, CodeModel, HOST, Held, Host, View},
};
use serde::{Deserialize, Serialize};

use crate::{
    Batch, Checker, Context, Directives, Documents, Error as PluginError, Models, NO_DOCUMENTS,
    NoModels, Notices, Queries, Runtime, Text, Workspace, queries::NoQueries,
};

/// The kind of the answer of a batch, as a rule pulls it.
pub const BATCHED: &str = "command";

/// The kind of the paths of the project's files, as a rule pulls it: what a
/// rule that reads whatever its program reads depends on.
pub const PATHS: &str = "paths";

/// How a rule judges: set by the host for each configuration of each rule.
/// `Stable`.
pub static CHECK_CONFIG: Input<(String, String), CheckConfig> = Input::new("judged");

/// The state of the project as a program may read it, set by the host: a hash
/// of its files and of the configuration. A rule whose program does not say what
/// it reads pulls it by the name of the input. `Volatile`.
pub static PROJECT_STATE: Input<(), String> = Input::new("project_state");

/// Which run this is, another value for every run, set by the host: a rule
/// whose answer is not to be kept pulls it by the name of the input, so that its
/// node never stands. `Volatile`.
pub static THIS_RUN: Input<(), String> = Input::new("this_run");

/// The digest of what the programs that say what they read are kept by, by
/// their `reads` as JSON, set by the host. `Volatile`.
pub static READS: Input<String, String> = Input::new("program_reads");

/// The files of the batch a file is in, for the rules that run a program over
/// a batch: the files of its unit, or of its directory. `Volatile`.
pub static BATCH: Input<String, Vec<String>> = Input::new("batch");

/// What the program a rule runs is: the file the search path finds, its
/// version and what chooses the version or configures it, by program name.
/// `Stable`.
pub static TOOL: Input<String, String> = Input::new("tool");

/// What one run of the program of the rule over the files told of each
/// (`rule`, `variant`, `files`).
pub static COMMAND: Query<Key, Batched> =
    Query::new("command", command).starting_program(|_, _| true);

/// What the rule `rule` found in the file `file` (the project when empty)
/// judged as `variant` says.
pub static FINDINGS: Query<(String, String, String), Findings> =
    Query::new("findings", findings).starting_program(runs_tools);

/// How one rule judges one configuration of its code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckConfig {
    /// The params the configuration resolved, as JSON of sorted keys.
    pub params: String,
    pub applies: Applicability,
    /// What the way the rule judges depends on besides the code: the build,
    /// the plugins, the conventions of the languages and the checker's
    /// digest. A change moves exactly the findings of the rule.
    pub environment: String,
    /// The params of the attributes the rule reads, as the configuration
    /// resolved them, by attribute id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: AttributeParams,
}

impl CheckConfig {
    /// The configuration `params` and `applies` under `environment`.
    pub fn of(params: &Params, applies: Applicability, environment: String) -> Self {
        Self {
            params: serde_json::to_string(params).unwrap_or_default(),
            applies,
            environment,
            attributes: AttributeParams::new(),
        }
    }

    /// The same configuration with the params of the attributes it reads.
    #[must_use]
    pub fn with_attributes(mut self, attributes: AttributeParams) -> Self {
        self.attributes = attributes;
        self
    }

    /// The name that tells this configuration of a rule from the others: its
    /// params, the code it judges and the params of the attributes it reads
    /// (as JSON), not the environment.
    pub fn variant(&self) -> String {
        let mut hash = lighthouse_protocol::hash::Hasher::new();
        hash.update(self.params.as_bytes());
        hash.update(format!("{:?}", self.applies).as_bytes());
        if !self.attributes.is_empty() {
            let attributes: serde_json::Map<String, serde_json::Value> = self
                .attributes
                .iter()
                .map(|(id, params)| (id.clone(), serde_json::Value::Object(params.clone())))
                .collect();
            hash.update(serde_json::Value::Object(attributes).to_string().as_bytes());
        }
        hash.hex()
    }
}

/// What a rule found in one file, and what it said besides. The findings are
/// kept as JSON (with their subjects, see `lighthouse_model::kept`): a finding
/// carries free-form evidence.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Findings {
    pub found: String,
    pub notices: Vec<String>,
}

impl Findings {
    /// What tells one answer from another.
    fn digest(&self) -> String {
        let mut hasher = lighthouse_protocol::hash::Hasher::new();
        hasher.part(&self.found);
        for notice in &self.notices {
            hasher.part(notice);
        }
        hasher.hex()
    }

    /// The findings the JSON holds.
    pub fn diagnostics(&self) -> Result<Vec<Diagnostic>, serde_json::Error> {
        lighthouse_model::kept::from_str(&self.found)
    }
}

/// What a run adds to the rules it judges when it does not take them from the
/// graph: the models they may ask, the directives they read and the texts the
/// run stands in place of files.
pub struct Judging<'a> {
    pub models: &'a dyn Models,
    pub directives: &'a Directives,
    pub workspace: Option<&'a Workspace>,
    pub documents: &'a Documents,
}

/// What the runs of the programs of a graph's rules are collected and kept
/// with, see [`run_batches`].
#[derive(Default)]
pub(crate) struct Actions {
    collecting: bool,
    pending: Vec<Key>,
    ready: HashMap<Key, Batched>,
}

/// A batch: the rule, the variant of its configuration and the files.
pub type Key = (String, String, Vec<String>);

/// The files of the batch the program of a rule is run over, as it said the
/// findings in each (JSON), and what it said besides.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Batched {
    pub answered: Vec<(String, String)>,
    pub notices: Vec<String>,
}

/// What a rule pulls: the kinds of the plugin that owns its attributes, and the
/// commands the host runs over batches.
struct Pulled<'g> {
    graph: &'g Graph,
    /// Set when the rule that pulls says its answer is not to be kept; none
    /// pulls for a fixer, whose answer never is.
    unkept: Option<&'g AtomicBool>,
    inner: Box<dyn Queries + 'g>,
}

impl Queries for Pulled<'_> {
    fn pull(&self, kind: &str, key: &str) -> Result<Arc<dyn Any + Send + Sync>, PluginError> {
        if kind == PATHS {
            return match self.graph.input(&lighthouse_model::ucm::PATHS, &()) {
                Ok(paths) => Ok(Arc::new(paths.map(|paths| paths.as_ref().clone()))),
                Err(e) => Err(PluginError::Failed(e.to_string())),
            };
        }
        let set = [&PROJECT_STATE, &THIS_RUN]
            .into_iter()
            .find(|input| input.name() == kind);
        if let Some(input) = set {
            if kind == THIS_RUN.name()
                && let Some(unkept) = self.unkept
            {
                unkept.store(true, Ordering::Relaxed);
            }
            return match self.graph.input(input, &()) {
                Ok(state) => Ok(Arc::new(state.map(|state| state.as_ref().clone()))),
                Err(e) => Err(PluginError::Failed(e.to_string())),
            };
        }
        if kind == READS.name() {
            return match self.graph.input(&READS, &key.to_owned()) {
                Ok(state) => Ok(Arc::new(state.map(|state| state.as_ref().clone()))),
                Err(e) => Err(PluginError::Failed(e.to_string())),
            };
        }
        if kind != BATCHED {
            return self.inner.pull(kind, key);
        }
        let key: (String, String, Vec<String>) =
            serde_json::from_str(key).map_err(|e| PluginError::Failed(e.to_string()))?;
        match self.graph.query(&COMMAND, &key) {
            Ok(answer) => Ok(answer),
            Err(Error::Incomplete(reason)) => Err(PluginError::Incomplete(reason)),
            Err(other) => Err(PluginError::Failed(other.to_string())),
        }
    }
}

/// What one run of a program found in each path, and what it said besides.
type BatchRun = (BTreeMap<PathBuf, Vec<Diagnostic>>, Vec<String>);

/// Runs the rule `id` over `file` (the project when empty) as `config` says,
/// through `graph`: the findings of the node, or of a rule that is not one.
///
/// # Errors
///
/// A rule that could not finish is [`Error::Incomplete`].
pub fn judge(
    graph: &Graph,
    id: &str,
    file: &str,
    config: &CheckConfig,
    judging: &Judging,
) -> Result<Findings, Error> {
    let runtime = Runtime::of(graph)?;
    let node = (id.to_owned(), file.to_owned(), config.variant());
    if let Some(why) = runtime.take_failure(&node) {
        return Err(Error::Incomplete(why));
    }
    let unkept = AtomicBool::default();
    let said = judged(graph, (id, file, config), judging, &unkept);
    match &said {
        Ok(found) if unkept.load(Ordering::Relaxed) => runtime.asked(node, Ok(found.digest())),
        Err(Error::Incomplete(why)) => runtime.asked(node, Err(why.clone())),
        _ => {}
    }
    said
}

/// Sets `config` as a configuration of `rule` and returns its variant.
///
/// # Errors
///
/// The graph cannot encode it.
pub fn set_check_config(
    graph: &mut Graph,
    rule: &str,
    config: CheckConfig,
) -> Result<String, Error> {
    let variant = config.variant();
    graph.set_input(
        &CHECK_CONFIG,
        &(rule.to_owned(), variant.clone()),
        config,
        Durability::Stable,
    )?;
    Ok(variant)
}

/// Runs the programs of the batches the graph holds no answer for, one run
/// of a rule's program over the files of all its stale batches, and keeps
/// what each batch was told for the nodes that are about to be pulled: the
/// process count of a run is that of a run without a graph, and an edit runs
/// one process over the stale batches. A batch the run does not answer is left
/// to its own node.
///
/// # Errors
///
/// A batch that cannot be read through the graph.
pub fn run_batches(graph: &Graph, wanted: Vec<Key>) -> Result<(), Error> {
    let runtime = Runtime::of(graph)?;
    {
        let mut actions = runtime
            .actions
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        actions.collecting = true;
        actions.pending.clear();
    }
    let _ = graph.par_map(wanted, |graph, key| graph.query(&COMMAND, key).map(|_| ()));
    let pending = {
        let mut actions = runtime
            .actions
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        actions.collecting = false;
        std::mem::take(&mut actions.pending)
    };
    let mut by_rule: BTreeMap<(&str, &str), Vec<&Key>> = BTreeMap::new();
    for key in &pending {
        by_rule.entry((&key.0, &key.1)).or_default().push(key);
    }
    for ((rule, variant), keys) in by_rule {
        let config = configuration(graph, rule, variant)?;
        let params = params_of(&config, rule)?;
        let rule = checker_of(runtime, rule)?;
        let held = Held::default();
        let view = View::new(graph, &held)?;
        let mut workspace = runtime.workspace.clone();
        let mut batches = Vec::new();
        for key in keys {
            batches.push((
                key,
                batch_paths(graph, (&config, &view), &key.2, &mut workspace)?,
            ));
        }
        let union: BTreeSet<PathBuf> = batches
            .iter()
            .flat_map(|(_, p)| p.iter().cloned())
            .collect();
        let union: Vec<PathBuf> = union.into_iter().collect();
        let Ok((answered, notices)) =
            run_batch(graph, rule, (&config, &params), &union, &workspace)
        else {
            continue;
        };
        let mut actions = runtime
            .actions
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for (key, paths) in batches {
            actions
                .ready
                .insert(key.clone(), told_of(&answered, &paths, notices.clone()));
        }
    }
    Ok(())
}

/// What a fixer pulls from `graph`: the kinds of the plugin that owns the
/// analyses, as a rule pulls them.
pub fn queries<'g>(graph: &'g Graph) -> Result<impl Queries + 'g, Error> {
    Ok(queries_of(graph, Runtime::of(graph)?, None))
}

/// What the rule `id` says of `file`, setting `unkept` when it says its answer
/// is not to be kept.
fn judged(
    graph: &Graph,
    (id, file, config): (&str, &str, &CheckConfig),
    judging: &Judging,
    unkept: &AtomicBool,
) -> Result<Findings, Error> {
    let runtime = Runtime::of(graph)?;
    let rule = checker_of(runtime, id)?;
    let params = params_of(config, id)?;
    let held = Held::default();
    let view = View::new(graph, &held)?;
    let text = Text::lazy(|| match file {
        "" => Ok(Arc::new(None)),
        file => (runtime.text)(graph, file),
    });
    let found = match file {
        "" => None,
        file => Some(match view.file(Path::new(file)) {
            Some(found) => found.clone(),
            None => host_file(graph, file)?,
        }),
    };
    let identity = tools(graph, rule)?;
    let batch = if rule.batches() && !file.is_empty() {
        let files = graph
            .input(&BATCH, &file.to_owned())?
            .map(|batch| batch.as_ref().clone())
            .unwrap_or_default();
        Batch {
            variant: config.variant(),
            files,
        }
    } else {
        Batch::default()
    };
    let mut workspace = judging.workspace.unwrap_or(&runtime.workspace).clone();
    if !identity.is_empty()
        && !file.is_empty()
        && let Some(text) = (runtime.overlaid)(graph, file)?
    {
        workspace.overlays.insert(file.into(), text);
    }
    let queries = queries_of(graph, runtime, Some(unkept));
    let notices = Notices::default();
    let ctx = Context {
        workspace: &workspace,
        model: &view,
        file: found.as_ref().map(|found| (found, &text)),
        directives: judging.directives,
        notices: &notices,
        applies: config.applies.clone(),
        batch: &batch,
        documents: judging.documents,
        models: judging.models,
        queries: &queries,
    };
    let started = Instant::now();
    let checked = rule.check(&ctx, &params);
    *runtime
        .times
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .entry(id.to_owned())
        .or_default() += started.elapsed();
    let found = checked.map_err(|e| outcome(e, id))?;
    if let Some(error) = view.failure().or_else(|| text.failure()) {
        return Err(error);
    }
    Ok(Findings {
        found: lighthouse_model::kept::to_string(&found)
            .map_err(|e| Error::Encode(e.to_string()))?,
        notices: notices.take(),
    })
}

fn findings(
    graph: &Graph,
    (rule, file, variant): &(String, String, String),
) -> Result<Findings, Error> {
    graph.input(&VERSION, &"binary".to_owned())?;
    let config = configuration(graph, rule, variant)?;
    let judging = Judging {
        models: &NoModels,
        directives: &Directives::default(),
        workspace: None,
        documents: &NO_DOCUMENTS,
    };
    judge(graph, rule, file, &config, &judging)
}

/// Whether the rule of the node has tools, the programs it starts.
fn runs_tools(graph: &Graph, (rule, _, _): &(String, String, String)) -> bool {
    Runtime::of(graph)
        .and_then(|runtime| checker_of(runtime, rule))
        .is_ok_and(|rule| !rule.manifest().tools.is_empty())
}

fn command(graph: &Graph, key: &Key) -> Result<Batched, Error> {
    let (rule, variant, files) = key;
    graph.input(&VERSION, &"binary".to_owned())?;
    let config = configuration(graph, rule, variant)?;
    let runtime = Runtime::of(graph)?;
    let rule = checker_of(runtime, rule)?;
    let identity = tools(graph, rule)?;
    let mut workspace = runtime.workspace.clone();
    let held = Held::default();
    let view = View::new(graph, &held)?;
    let paths = batch_paths(graph, (&config, &view), files, &mut workspace)?;
    drop(identity);
    if let Some(error) = view.failure() {
        return Err(error);
    }
    let mut actions = runtime
        .actions
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(told) = actions.ready.remove(key) {
        return Ok(told);
    }
    if actions.collecting {
        actions.pending.push(key.clone());
        return Err(Error::Incomplete("the command is to be run".to_owned()));
    }
    drop(actions);
    let params = params_of(&config, &rule.manifest().id)?;
    let (answered, notices) = run_batch(graph, rule, (&config, &params), &paths, &workspace)?;
    Ok(told_of(&answered, &paths, notices))
}

/// The files of a batch the rule is applied to, read through the graph (the
/// program reads them from the disk: the text it is given in place of one is
/// a copy the rule makes, so the overlays of `workspace` take them).
fn batch_paths(
    graph: &Graph,
    (config, view): (&CheckConfig, &View),
    files: &[String],
    workspace: &mut Workspace,
) -> Result<Vec<PathBuf>, Error> {
    let runtime = Runtime::of(graph)?;
    let mut paths = Vec::new();
    for file in files {
        (runtime.text)(graph, file)?;
        if let Some(text) = (runtime.overlaid)(graph, file)? {
            workspace.overlays.insert(file.into(), text);
        }
        paths.push(PathBuf::from(file));
    }
    paths.retain(|path| {
        view.file(path)
            .is_some_and(|file| !config.applies.excludes(view, file))
    });
    Ok(paths)
}

/// One run of the program of `rule` over `paths`: what it found in each, and
/// what it said besides.
fn run_batch(
    graph: &Graph,
    rule: &dyn Checker,
    (config, params): (&CheckConfig, &Params),
    paths: &[PathBuf],
    workspace: &Workspace,
) -> Result<BatchRun, Error> {
    let runtime = Runtime::of(graph)?;
    let held = Held::default();
    let view = View::new(graph, &held)?;
    let notices = Notices::default();
    let queries = queries_of(graph, runtime, None);
    let ctx = Context {
        workspace,
        model: &view,
        file: None,
        directives: &Directives::default(),
        notices: &notices,
        applies: config.applies.clone(),
        batch: &Batch::default(),
        documents: &NO_DOCUMENTS,
        models: &NoModels,
        queries: &queries,
    };
    let answered = rule
        .batch(&ctx, params, paths)
        .map_err(|e| outcome(e, &rule.manifest().id))?;
    if let Some(error) = view.failure() {
        return Err(error);
    }
    Ok((answered, notices.take()))
}

/// What the batch of `paths` was told, from what a run over them found.
fn told_of(
    answered: &BTreeMap<PathBuf, Vec<Diagnostic>>,
    paths: &[PathBuf],
    notices: Vec<String>,
) -> Batched {
    let answered = paths
        .iter()
        .filter_map(|path| {
            let found = answered.get(path)?;
            let json = serde_json::to_string(found).ok()?;
            Some((path.to_string_lossy().into_owned(), json))
        })
        .collect();
    Batched { answered, notices }
}

fn configuration(graph: &Graph, rule: &str, variant: &str) -> Result<Arc<CheckConfig>, Error> {
    graph
        .input(&CHECK_CONFIG, &(rule.to_owned(), variant.to_owned()))?
        .ok_or_else(|| Error::Encode(format!("{rule}: no configuration `{variant}`")))
}

fn checker_of<'r>(runtime: &'r Runtime, id: &str) -> Result<&'r dyn Checker, Error> {
    runtime
        .registry
        .checker(id)
        .ok_or_else(|| Error::Encode(format!("no rule `{id}` is registered")))
}

fn params_of(config: &CheckConfig, id: &str) -> Result<Params, Error> {
    serde_json::from_str(&config.params)
        .map_err(|e| Error::Encode(format!("{id}: the params cannot be read: {e}")))
}

/// The identity of the programs the rule runs, each read as an input.
fn tools(graph: &Graph, rule: &dyn Checker) -> Result<Vec<Arc<String>>, Error> {
    rule.manifest()
        .tools
        .iter()
        .map(|tool| Ok(graph.input(&TOOL, tool)?.unwrap_or_default()))
        .collect()
}

fn outcome(error: PluginError, id: &str) -> Error {
    match error {
        PluginError::Incomplete(reason) => Error::Incomplete(reason),
        other => Error::Encode(format!("{id}: {other}")),
    }
}

fn queries_of<'g>(
    graph: &'g Graph,
    runtime: &'g Runtime,
    unkept: Option<&'g AtomicBool>,
) -> Pulled<'g> {
    let inner: Box<dyn Queries + 'g> = match runtime.registry.attribute_source() {
        Some(attribute_source) => attribute_source.queries(graph),
        None => Box::new(NoQueries),
    };
    Pulled {
        graph,
        unkept,
        inner,
    }
}

/// The file as the host knows it, for a file the merged model has not.
fn host_file(graph: &Graph, file: &str) -> Result<lighthouse_model::ucm::File, Error> {
    let host: Option<std::sync::Arc<Host>> = graph.input(&HOST, &file.to_owned())?;
    host.map(|host| host.file.clone())
        .ok_or_else(|| Error::Encode(format!("{file}: the file is not in the project")))
}
