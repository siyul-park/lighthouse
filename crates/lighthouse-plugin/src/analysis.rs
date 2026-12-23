//! Analyzers as queries: `analysis(id, file)` runs the analyzer `id` over the
//! graph's view of the model for one file, and `analysis(id, "")` runs a
//! project-scope analyzer. What an analyzer reads of the model, of the text of
//! its file and of the analyses it requires is recorded as the dependencies of
//! its query, so an edit that moves none of them runs it again for no file.
//!
//! The analyzers are the code a query calls through, so they are the graph's
//! [data](lighthouse_graph::Options::data), fixed for its life: every analyzer
//! of every plugin takes this path.

use std::{
    collections::BTreeMap,
    path::Path,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use lighthouse_graph::{Error, Graph, Query, VERSION};
use lighthouse_model::{
    RunScope,
    ucm::{File, Held, Model, PATHS, View},
};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::{Analyses, Analyzer, Registry, Workspace};

/// How long one attribute may take in one file unless a run says otherwise.
pub const DEFAULT_ATTRIBUTE_DEADLINE: Duration = Duration::from_secs(10);

/// The analysis of the analyzer `id` for a file, or for the project when the key
/// is empty, as JSON.
pub static ANALYSIS: Query<(String, String), String> = Query::new("analysis", analysis);

/// What an analyzer reads: the model through the graph's view, the file it is
/// run for with its text, and the analyses of the analyzers it requires.
pub struct AnalyzerContext<'a> {
    pub model: &'a dyn Model,
    /// The focused file and its text; `None` for project scope.
    pub file: Option<(&'a File, &'a str)>,
    pub analyses: &'a Analyses,
}

impl AnalyzerContext<'_> {
    /// The analysis of a required analyzer for the focused file, else its project
    /// analysis.
    pub fn analysis<T: DeserializeOwned>(&self, analyzer: &str) -> Result<T, crate::Error> {
        let file = self.file.map(|(f, _)| f.path.to_string_lossy());
        let value = file
            .and_then(|key| self.analyses.get(analyzer, &key))
            .or_else(|| self.analyses.get(analyzer, ""))
            .ok_or_else(|| crate::Error::MissingAnalysis(analyzer.to_owned()))?;
        T::deserialize(value).map_err(|e| crate::Error::BadAnalysis {
            analyzer: analyzer.to_owned(),
            message: e.to_string(),
        })
    }
}

/// What a graph runs its analyzers and rules with: the registry that holds
/// them, how the text of a file is read, and the workspace the rules run in.
/// It is the data a graph that runs them is opened with.
pub struct Runtime {
    pub(crate) registry: Arc<Registry>,
    pub(crate) text: TextOf,
    pub(crate) overlaid: OverlaidOf,
    pub(crate) workspace: Workspace,
    pub(crate) times: Mutex<BTreeMap<String, Duration>>,
    pub(crate) attributes: Mutex<BTreeMap<String, AttributeCounter>>,
    attribute_deadline: Duration,
    pub(crate) actions: Mutex<crate::findings::Actions>,
    pub(crate) statements: Mutex<crate::report::Statements>,
    /// A rule pulled `this_run`: what it answered is not to be kept.
    pub(crate) unkept: AtomicBool,
}

/// What the evaluations of one attribute cost: how often it was evaluated, over
/// how many nodes, how often a value was asked of it, and the time of the
/// evaluations. Values asked beyond the evaluations are the graph's memo hits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AttributeCounter {
    pub evaluations: usize,
    pub nodes: usize,
    pub pulls: usize,
    pub spent: Duration,
}

impl AttributeCounter {
    /// The values asked for that the graph already held.
    pub fn hits(&self) -> usize {
        self.pulls.saturating_sub(self.evaluations)
    }
}

impl Runtime {
    /// The analyzers and rules of `registry`, whose files' text is read with
    /// `text`, run in `workspace` (without the texts a run stands in place of
    /// files: those are the graph's overlays).
    pub fn new(
        registry: Arc<Registry>,
        (text, overlaid): (TextOf, OverlaidOf),
        workspace: Workspace,
    ) -> Self {
        Self {
            registry,
            text,
            overlaid,
            workspace,
            times: Mutex::default(),
            attributes: Mutex::default(),
            attribute_deadline: DEFAULT_ATTRIBUTE_DEADLINE,
            actions: Mutex::default(),
            statements: Mutex::default(),
            unkept: AtomicBool::default(),
        }
    }

    /// How long one attribute, or one rule, may take in one file: an
    /// evaluation that outlasts it is not kept, so a later run with more time
    /// does it.
    #[must_use]
    pub fn with_attribute_deadline(mut self, deadline: Duration) -> Self {
        self.attribute_deadline = deadline;
        self
    }

    /// How long one attribute, or one rule, may take in one file.
    pub fn attribute_deadline(&self) -> Duration {
        self.attribute_deadline
    }

    /// The runtime of `graph`.
    pub fn of(graph: &Graph) -> Result<&Self, Error> {
        graph
            .data::<Self>()
            .ok_or_else(|| Error::Unprovided("the registry of the graph".to_owned()))
    }

    /// Whether a rule said since the last call that its answer is not to be
    /// kept, which a report made of it is not either.
    pub fn take_unkept(&self) -> bool {
        self.unkept.swap(false, Ordering::Relaxed)
    }

    /// The analyzers, rules and fixers the graph runs.
    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// The workspace the rules run in.
    pub fn workspace(&self) -> &Workspace {
        &self.workspace
    }

    /// The text of a file, read through `graph`: the file's content is
    /// recorded as read, and a file that is no text reads as `None`.
    pub fn text(&self, graph: &Graph, path: &str) -> Result<Arc<Option<String>>, Error> {
        (self.text)(graph, path)
    }

    /// The time each rule spent running since the last call.
    pub fn take_times(&self) -> BTreeMap<String, Duration> {
        std::mem::take(&mut *self.times.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Counts one use of attribute `id`: `change` adds what it cost.
    pub fn count_attribute(&self, id: &str, change: impl FnOnce(&mut AttributeCounter)) {
        let mut counters = self
            .attributes
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        change(counters.entry(id.to_owned()).or_default());
    }

    /// What each attribute cost since the last call.
    pub fn take_attributes(&self) -> BTreeMap<String, AttributeCounter> {
        std::mem::take(
            &mut *self
                .attributes
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }

    pub(crate) fn analyzer(&self, id: &str) -> Result<&dyn Analyzer, Error> {
        self.registry
            .analyzer(id)
            .ok_or_else(|| Error::Encode(format!("no analyzer `{id}` is registered")))
    }
}

/// The text a run stands in place of a file, read through the graph; `None`
/// for a file the run does not replace.
type OverlaidOf = fn(&Graph, &str) -> Result<Option<String>, Error>;

/// How the text of a file is read through the graph, recording the file's
/// content as a dependency; `None` for a file that is no text.
type TextOf = fn(&Graph, &str) -> Result<Arc<Option<String>>, Error>;

/// The analyses of the analyzers `requires`, read as queries.
pub(crate) fn required(
    graph: &Graph,
    analyzers: &Runtime,
    requires: &[String],
    file: &str,
) -> Result<Analyses, Error> {
    let mut analyses = Analyses::new();
    for id in requires {
        let scope = analyzers.analyzer(id)?.manifest().scope;
        let keys: Vec<String> = match (scope, file) {
            (RunScope::Project, _) => vec![String::new()],
            (_, file) if !file.is_empty() => vec![file.to_owned()],
            _ => graph
                .input(&PATHS, &())?
                .map(|paths| paths.as_ref().clone())
                .unwrap_or_default(),
        };
        for key in keys {
            let json = graph.query(&ANALYSIS, &(id.clone(), key.clone()))?;
            let value = serde_json::from_str(&json).map_err(|e| Error::Encode(e.to_string()))?;
            analyses.insert(id, key, value);
        }
    }
    Ok(analyses)
}

fn analysis(graph: &Graph, (id, file): &(String, String)) -> Result<String, Error> {
    let analyzers = Runtime::of(graph)?;
    graph.input(&VERSION, &"binary".to_owned())?;
    let analyzer = analyzers.analyzer(id)?;
    let analyses = required(graph, analyzers, &analyzer.manifest().requires, file)?;
    let held = Held::default();
    let view = View::new(graph, &held)?;
    let text = match file.as_str() {
        "" => Arc::new(None),
        file => (analyzers.text)(graph, file)?,
    };
    let focus = match view.file(Path::new(file)) {
        Some(file) => Some((file, text.as_deref().unwrap_or_default())),
        None if file.is_empty() => None,
        None => return Ok(Value::Null.to_string()),
    };
    let analysis = analyzer
        .run(&AnalyzerContext {
            model: &view,
            file: focus,
            analyses: &analyses,
        })
        .map_err(|e| Error::Encode(format!("{id}: {e}")))?;
    if let Some(error) = view.failure() {
        return Err(error);
    }
    Ok(analysis.to_string())
}
