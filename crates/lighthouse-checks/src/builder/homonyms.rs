//! The `homonyms` of a type: the other types and interfaces of the project
//! that carry its name.

use std::collections::BTreeMap;

use lighthouse_model::ucm::{Model, Symbol, SymbolId, SymbolKind};

use super::Builder;

impl Builder<'_> {
    /// The ids of the other types and interfaces with the name of `symbol`;
    /// empty for anything else.
    pub(super) fn homonyms(&self, symbol: &Symbol) -> Vec<SymbolId> {
        if !named_type(symbol) {
            return Vec::new();
        }
        let mut found = self.indexes.names(&symbol.name);
        found.retain(|id| *id != symbol.id);
        found
    }
}

/// The types and interfaces of the project by name.
pub fn names(project: &dyn Model) -> BTreeMap<String, Vec<SymbolId>> {
    let mut found: BTreeMap<String, Vec<SymbolId>> = BTreeMap::new();
    for symbol in project.symbols().filter(|s| named_type(s)) {
        found
            .entry(symbol.name.clone())
            .or_default()
            .push(symbol.id.clone());
    }
    found
}

fn named_type(symbol: &Symbol) -> bool {
    matches!(symbol.kind, SymbolKind::Type | SymbolKind::Interface)
}
