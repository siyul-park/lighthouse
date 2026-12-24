//! The `homonyms` of an exported type: the exported types and interfaces of
//! other modules that carry its name.

use std::collections::BTreeMap;

use lighthouse_model::ucm::{CodeModel, Symbol, SymbolId, SymbolKind, Visibility};

use super::Builder;

impl Builder<'_> {
    /// The ids of the exported types and interfaces of other modules with the
    /// name of `symbol`, test code aside; empty for anything else.
    pub(super) fn homonyms(&self, symbol: &Symbol) -> Vec<SymbolId> {
        if !exported_type(symbol) {
            return Vec::new();
        }
        let mut found = self.indexes.names(&symbol.name);
        found.retain(|id| id.module() != symbol.id.module());
        found
    }
}

/// The exported types and interfaces of the project by name, test code aside.
pub(crate) fn names(project: &dyn CodeModel) -> BTreeMap<String, Vec<SymbolId>> {
    let mut found: BTreeMap<String, Vec<SymbolId>> = BTreeMap::new();
    let types = project
        .symbols()
        .filter(|s| exported_type(s) && !project.in_test(&s.id));
    for symbol in types {
        found
            .entry(symbol.name.clone())
            .or_default()
            .push(symbol.id.clone());
    }
    found
}

fn exported_type(symbol: &Symbol) -> bool {
    matches!(symbol.kind, SymbolKind::Type | SymbolKind::Interface)
        && symbol.visibility == Visibility::Public
}
