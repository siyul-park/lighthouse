//! The `call_cycle` of a symbol: the symbols that call one another in a circle
//! with it, the strongly connected component of the call graph that holds it.

use std::collections::BTreeMap;

use lighthouse_model::{
    graph::Graph,
    ucm::{EdgeKind, Model, Node, Resolution, Target},
};
use serde_json::{Value, json};

use super::Builder;

impl Builder<'_> {
    /// The ids of the symbols on a cycle of calls with `symbol`, itself
    /// included and ascending; empty when it is on none.
    pub(super) fn call_cycle(&self, symbol: &lighthouse_model::ucm::Symbol) -> Value {
        json!(self.indexes.call_cycle(&symbol.id))
    }
}

/// The component of every symbol that is on a cycle of calls: two or more
/// symbols, or one that calls itself.
pub fn call_cycles(project: &dyn Model) -> BTreeMap<String, Vec<String>> {
    let mut ids: Vec<&lighthouse_model::ucm::SymbolId> = project.symbols().map(|s| &s.id).collect();
    ids.sort();
    let at =
        |id: &lighthouse_model::ucm::SymbolId| u32::try_from(ids.binary_search(&id).ok()?).ok();
    let mut edges = Vec::new();
    let mut found = BTreeMap::new();
    for (from, id) in (0u32..).zip(&ids) {
        // `callees` leaves the symbol itself out: a call of itself is its own edge.
        let itself = project.edges_from(id).any(|e| {
            e.kind == EdgeKind::Calls
                && e.resolution != Resolution::Heuristic
                && matches!(&e.to, Target::Resolved(Node::Symbol(to)) if to == *id)
        });
        if itself {
            found.insert(id.as_str().to_owned(), vec![id.as_str().to_owned()]);
        }
        edges.extend(
            project
                .callees(id)
                .iter()
                .filter_map(at)
                .map(|to| (from, to)),
        );
    }
    for component in Graph::new(ids.len(), edges).cycles() {
        let members: Vec<String> = component
            .iter()
            .map(|&v| ids[v as usize].as_str().to_owned())
            .collect();
        for member in &members {
            found.insert(member.clone(), members.clone());
        }
    }
    found
}
