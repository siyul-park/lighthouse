//! `symbol.users`, who uses a declaration or takes it as a parameter,
//! `symbol.type_references`, where a declaration names a type, and the project
//! types a written type names.

use std::collections::BTreeMap;

use lighthouse_model::ucm::{
    CodeModel, FunctionSummary, Node, Symbol, SymbolId, SymbolKind, Target,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::Builder;

/// One declaration that uses another, or takes it as a parameter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Use {
    pub(crate) user: SymbolId,
    /// Whether `user` is one of the callers.
    pub(crate) caller: bool,
    /// Whether a parameter of `user` is of the used type.
    pub(crate) takes: bool,
}

impl Builder<'_> {
    /// `[{id, test, caller, takes}]`, ascending by id.
    pub(super) fn users(&self, symbol: &Symbol) -> Value {
        Value::Array(
            self.indexes
                .users(symbol)
                .iter()
                .map(|u| {
                    json!({
                        "id": u.user.as_str(),
                        "test": self.project.in_test(&u.user),
                        "caller": u.caller,
                        "takes": u.takes,
                    })
                })
                .collect(),
        )
    }

    /// `[{id, line}]`: the places `symbol` names a type of the project, in
    /// source order.
    pub(super) fn type_references(&self, symbol: &Symbol) -> Value {
        let mut found: Vec<((u32, u32), &SymbolId)> = self
            .project
            .references_from(&symbol.id)
            .filter_map(|r| {
                let ty = match &r.to {
                    Target::Resolved(Node::Symbol(id)) => self.project.symbol(id),
                    Target::Path(path) => SymbolId::parse(path)
                        .and_then(|id| self.project.symbol(&id))
                        .or_else(|| declared(self.project, path)),
                    Target::Resolved(Node::Module(_)) => None,
                }?;
                matches!(ty.kind, SymbolKind::Type | SymbolKind::Interface)
                    .then(|| ((r.span.start.line, r.span.start.col), &ty.id))
            })
            .collect();
        found.sort();
        found
            .into_iter()
            .map(|((line, _), id)| json!({ "id": id.as_str(), "line": line }))
            .collect()
    }
}

/// The declaration of the project a written type names, by its kind-less id:
/// the type, else the interface.
pub(super) fn declared<'p>(project: &'p dyn CodeModel, ty: &str) -> Option<&'p Symbol> {
    ["type", "interface"]
        .into_iter()
        .find_map(|kind| project.symbol(&SymbolId::parse(&format!("{ty}#{kind}"))?))
}

/// Who uses or takes each declaration of the project.
pub(crate) fn users(project: &dyn CodeModel) -> BTreeMap<SymbolId, Vec<Use>> {
    let mut found: BTreeMap<&SymbolId, BTreeMap<&SymbolId, (bool, bool)>> = BTreeMap::new();
    for symbol in project.symbols() {
        for used in project.uses(&symbol.id) {
            found
                .entry(used)
                .or_default()
                .entry(&symbol.id)
                .or_default();
        }
        for caller in project.callers(&symbol.id) {
            found
                .entry(&symbol.id)
                .or_default()
                .entry(caller)
                .or_default()
                .0 = true;
        }
    }
    for summary in project.functions() {
        for declared in named_params(summary).filter_map(|ty| declared(project, ty)) {
            found
                .entry(&declared.id)
                .or_default()
                .entry(&summary.symbol)
                .or_default()
                .1 = true;
        }
    }
    found
        .into_iter()
        .map(|(used, users)| {
            let users = users
                .into_iter()
                .map(|(user, (caller, takes))| Use {
                    user: user.clone(),
                    caller,
                    takes,
                })
                .collect();
            (used.clone(), users)
        })
        .collect()
}

/// The project types the parameters name, as kind-less ids, one per parameter
/// in order (a type taken twice appears twice).
fn named_params(summary: &FunctionSummary) -> impl Iterator<Item = &str> {
    summary
        .signature
        .params
        .iter()
        .filter_map(|p| p.symbol.as_deref())
}
