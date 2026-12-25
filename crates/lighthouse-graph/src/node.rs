use std::{
    any::Any,
    sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError},
};

use crate::{Durability, frame::Frame, query::Kind};

/// How many earlier states a node keeps besides the current one.
pub const RETAINED: usize = 3;

/// A node and the signal that a claim on it was released.
pub(crate) struct Slot {
    pub(crate) id: NodeId,
    /// The kind of the node, once it was looked up.
    pub(crate) kind: OnceLock<&'static dyn Kind>,
    pub(crate) node: Mutex<Node>,
    pub(crate) ready: Condvar,
}

impl Slot {
    pub(crate) fn new(id: NodeId) -> Self {
        Self {
            id,
            kind: OnceLock::new(),
            node: Mutex::new(Node::new()),
            ready: Condvar::new(),
        }
    }
}

/// One stored result. Fields read from the disk are filled on first touch.
pub(crate) struct Node {
    pub(crate) loaded: bool,
    pub(crate) present: bool,
    pub(crate) input: bool,
    pub(crate) persisted: bool,
    pub(crate) digest: Digest,
    pub(crate) deps: Arc<[Dep]>,
    pub(crate) changed_at: u64,
    pub(crate) verified_at: u64,
    /// The `verified_at` the store has: a node found green is written again
    /// only when that is old, as nothing that read it can have moved.
    pub(crate) stored_verified_at: u64,
    pub(crate) durability: Durability,
    pub(crate) used_at: u64,
    pub(crate) synced_used_at: u64,
    /// Microseconds the last run of the node took.
    pub(crate) cost: u64,
    pub(crate) value: Option<Arc<dyn Any + Send + Sync>>,
    pub(crate) blob: Option<Arc<[u8]>>,
    pub(crate) on_disk: bool,
    pub(crate) state: State,
    pub(crate) dirty: bool,
    pub(crate) value_dirty: bool,
    /// Earlier states, newest first, none that is the current one.
    pub(crate) traces: Vec<Trace>,
    /// The store has traces of the node that are not in `traces` yet.
    pub(crate) traces_stored: bool,
    pub(crate) traces_dirty: bool,
    /// The stored traces `traces` no longer has, by row.
    pub(crate) traces_lost: Vec<i64>,
}

/// An earlier state of a node: its value's digest, what it read, and where the
/// bytes of the value are.
#[derive(Clone)]
pub(crate) struct Trace {
    pub(crate) digest: Digest,
    pub(crate) deps: Arc<[Dep]>,
    pub(crate) durability: Durability,
    pub(crate) bytes: Bytes,
}

/// Where the bytes of a retained value are: in memory only, in the store with
/// no row of the trace yet, or in the store with its row.
#[derive(Debug, Clone)]
pub(crate) enum Bytes {
    Memory(Arc<[u8]>),
    Disk,
    Stored(i64),
}

/// A node that was read, with the digest seen. It holds the node and not its
/// name: every thread of a validation follows every dependency, and to look
/// each up would have them all wait for the one lock of the graph's nodes.
#[derive(Clone)]
pub(crate) struct Dep {
    pub(crate) slot: Arc<Slot>,
    pub(crate) digest: Digest,
}

impl PartialEq for Dep {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.slot, &other.slot) && self.digest == other.digest
    }
}

/// Whether some thread is validating or running the node.
pub(crate) enum State {
    Idle,
    Running(Arc<Frame>),
}

/// The identity of a node: its kind and its encoded key.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct NodeId {
    pub(crate) kind: Arc<str>,
    pub(crate) key: Arc<[u8]>,
}

/// A BLAKE3 or SHA-256 value: what says of a value or of the parts of a key
/// which one it is.
pub type Digest = [u8; 32];

impl Node {
    pub(crate) fn new() -> Self {
        Self {
            loaded: false,
            present: false,
            input: false,
            persisted: false,
            digest: [0; 32],
            deps: Arc::from([]),
            changed_at: 0,
            verified_at: 0,
            stored_verified_at: 0,
            durability: Durability::Static,
            used_at: 0,
            synced_used_at: 0,
            cost: 0,
            value: None,
            blob: None,
            on_disk: false,
            state: State::Idle,
            dirty: false,
            value_dirty: false,
            traces: Vec::new(),
            traces_stored: false,
            traces_dirty: false,
            traces_lost: Vec::new(),
        }
    }
}

impl Node {
    /// Keeps the current state as the newest trace, when its bytes are in the
    /// store or in memory, and drops the oldest past [`RETAINED`].
    pub(crate) fn retain(&mut self) {
        let bytes = match self.blob.clone() {
            _ if !self.present => return,
            _ if self.on_disk && !self.value_dirty => Bytes::Disk,
            Some(blob) => Bytes::Memory(blob),
            None => return,
        };
        self.forget_trace(self.digest, &self.deps.clone());
        let trace = Trace {
            digest: self.digest,
            deps: self.deps.clone(),
            durability: self.durability,
            bytes,
        };
        self.traces.insert(0, trace);
        for old in self.traces.split_off(RETAINED.min(self.traces.len())) {
            self.lose(&old);
        }
        self.traces_dirty = true;
    }

    /// Drops the traces of this value read from these dependencies: the node
    /// has that as its current state.
    pub(crate) fn forget_trace(&mut self, digest: Digest, deps: &[Dep]) {
        let (gone, kept) = std::mem::take(&mut self.traces)
            .into_iter()
            .partition(|trace| trace.digest == digest && *trace.deps == *deps);
        self.traces = kept;
        self.traces_dirty |= !gone.is_empty();
        gone.iter().for_each(|trace| self.lose(trace));
    }

    fn lose(&mut self, trace: &Trace) {
        if let Bytes::Stored(row) = trace.bytes {
            self.traces_lost.push(row);
        }
    }

    /// The node as an input just set to a value of this digest.
    pub(crate) fn become_input(
        &mut self,
        digest: Digest,
        durability: Durability,
        revision: u64,
        persisted: bool,
    ) {
        self.present = true;
        self.input = true;
        self.persisted = persisted;
        self.digest = digest;
        self.deps = Arc::from([]);
        self.durability = durability;
        self.changed_at = revision;
        self.verified_at = revision;
        self.used_at = crate::shared::now();
        self.value_dirty = true;
    }
}

/// Locks that a panicking query does not poison: the data is plain state.
pub trait Locked<T> {
    fn locked(&self) -> MutexGuard<'_, T>;
}

impl<T> Locked<T> for Mutex<T> {
    fn locked(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
