use std::{
    collections::HashSet,
    sync::{Arc, atomic::Ordering},
};

use crate::{
    Error, Graph, Input, Key, Query, Revision, Value,
    node::{Locked, NodeId, Slot},
    query::{decode, encode},
};

/// The nodes a node read, directly or through what it read.
#[derive(Clone, Default)]
pub struct Reads {
    nodes: Vec<Arc<Slot>>,
}

impl Reads {
    /// The keys of the nodes of the kind named `kind`.
    pub fn keys<K: Key>(&self, kind: &str) -> Vec<K> {
        self.nodes
            .iter()
            .filter(|slot| &*slot.id.kind == kind)
            .filter_map(|slot| decode(&slot.id.key).ok())
            .collect()
    }
}

/// The revision the graph is at.
pub fn revision(graph: &Graph) -> Revision {
    Revision(graph.shared.revision.load(Ordering::Acquire))
}

/// The keys of the inputs of a kind that were set or stored.
pub fn keys<K: Key, V: Value>(graph: &Graph, input: &'static Input<K, V>) -> Vec<K> {
    let slots = graph
        .shared
        .slots
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let of_kind: Vec<Arc<Slot>> = slots
        .values()
        .filter(|slot| &*slot.id.kind == input.name())
        .cloned()
        .collect();
    // Loading a node takes `slots` under its lock: never the other way round.
    drop(slots);
    // One that a stored node only names, and nothing loaded, is not listed.
    of_kind
        .iter()
        .filter(|slot| slot.node.locked().loaded)
        .filter_map(|slot| decode(&slot.id.key).ok())
        .collect()
}

/// What the node of `query` for `key` read, as its last run recorded it;
/// `None` when the graph has no such node. With `moved` as `(since,
/// until)` only the nodes that last changed after `since` and by `until`
/// are followed: what the node owes its value at `until` to, as against
/// its value at `since`. The kinds named in `except` are not followed.
///
/// # Errors
///
/// The store could not be read.
pub fn reads<K: Key, V: Value>(
    graph: &Graph,
    query: &'static Query<K, V>,
    key: &K,
    (moved, except): (Option<(Revision, Revision)>, &[&str]),
) -> Result<Option<Reads>, Error> {
    let registered = graph.shared.register(query)?;
    let root = NodeId {
        kind: registered.name,
        key: encode(key)?.into(),
    };
    let root = graph.shared.slot(&root);
    let mut seen = HashSet::from([Arc::as_ptr(&root)]);
    let mut found = Vec::new();
    let mut todo = vec![root.clone()];
    while let Some(slot) = todo.pop() {
        let deps = {
            let mut node = slot.node.locked();
            graph.shared.load(&mut node, &slot.id)?;
            if !node.present {
                if Arc::ptr_eq(&slot, &root) {
                    return Ok(None);
                }
                continue;
            }
            node.deps.clone()
        };
        for dep in deps.iter() {
            if except.contains(&&*dep.slot.id.kind) || !seen.insert(Arc::as_ptr(&dep.slot)) {
                continue;
            }
            if let Some((since, until)) = moved {
                let at = Revision(dep.slot.node.locked().changed_at);
                if at <= since || until < at {
                    continue;
                }
            }
            found.push(dep.slot.clone());
            todo.push(dep.slot.clone());
        }
    }
    Ok(Some(Reads { nodes: found }))
}
