//! What a graph runs its rules with, as its [data](lighthouse_graph::Options::data).

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use lighthouse_graph::{Error, Graph};

use crate::{Read, Registry, Workspace};

/// The registry that holds the rules, how the text of a file is read, and the
/// workspace the rules run in: the data a graph that runs them is opened with.
pub struct Runtime {
    pub(crate) registry: Arc<Registry>,
    pub(crate) text: TextOf,
    pub(crate) overlaid: OverlaidOf,
    pub(crate) workspace: Workspace,
    pub(crate) times: Mutex<BTreeMap<String, Duration>>,
    pub(crate) attributes: Mutex<BTreeMap<String, AttributeCounter>>,
    pub(crate) actions: Mutex<crate::findings::Actions>,
    pub(crate) statements: Mutex<crate::report::Statements>,
    /// What the rules said whose answer is not to be kept, by findings node.
    asked: Mutex<Asked>,
    /// The failures of the nodes asked already in this run, not yet taken.
    failed: Mutex<BTreeMap<Read, String>>,
}

/// What a findings node said: the digest of its answer, or why it did not
/// finish.
pub type Said = Result<String, String>;

/// What findings nodes said, by node.
pub type Asked = BTreeMap<Read, Said>;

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
    /// `workspace` is without the texts a run stands in place of files: those
    /// are the graph's overlays.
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
            actions: Mutex::default(),
            statements: Mutex::default(),
            asked: Mutex::default(),
            failed: Mutex::default(),
        }
    }

    /// The runtime of `graph`.
    pub fn of(graph: &Graph) -> Result<&Self, Error> {
        graph
            .data::<Self>()
            .ok_or_else(|| Error::Unprovided("the registry of the graph".to_owned()))
    }

    /// What the rules that did not finish, or that said their answer is not to
    /// be kept, said since [`Runtime::forget_asked`].
    pub fn answers(&self) -> Asked {
        locked(&self.asked).clone()
    }

    /// Records what the findings node `node` said.
    pub(crate) fn asked(&self, node: Read, said: Said) {
        locked(&self.asked).insert(node, said);
    }

    /// Forgets what was asked: a run starts from nothing.
    pub fn forget_asked(&self) {
        locked(&self.asked).clear();
        locked(&self.failed).clear();
    }

    /// Has each node that did not finish say so again, once, without running:
    /// for a run that has asked it already.
    pub fn repeat_failures(&self) {
        let asked = locked(&self.asked);
        let failures = asked
            .iter()
            .filter_map(|(node, said)| Some((node.clone(), said.clone().err()?)));
        locked(&self.failed).extend(failures);
    }

    pub(crate) fn take_failure(&self, node: &Read) -> Option<String> {
        locked(&self.failed).remove(node)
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

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
