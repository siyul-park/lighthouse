//! What a graph runs its rules with, as its [data](lighthouse_graph::Options::data).

use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use lighthouse_graph::{Error, Graph};

use crate::{Registry, Workspace};

/// How long one attribute may take in one file unless a run says otherwise.
pub const DEFAULT_ATTRIBUTE_DEADLINE: Duration = Duration::from_secs(10);

/// What a graph runs its rules with: the registry that holds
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
    /// The rules of `registry`, whose files' text is read with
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

    /// How long one attribute may take in one file: an evaluation that outlasts
    /// it is not kept, so a later run with more time values it.
    #[must_use]
    pub fn with_attribute_deadline(mut self, deadline: Duration) -> Self {
        self.attribute_deadline = deadline;
        self
    }

    /// How long one attribute may take in one file.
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

    /// The rules and fixers the graph runs.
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
}

/// The text a run stands in place of a file, read through the graph; `None`
/// for a file the run does not replace.
type OverlaidOf = fn(&Graph, &str) -> Result<Option<String>, Error>;

/// How the text of a file is read through the graph, recording the file's
/// content as a dependency; `None` for a file that is no text.
type TextOf = fn(&Graph, &str) -> Result<Arc<Option<String>>, Error>;
