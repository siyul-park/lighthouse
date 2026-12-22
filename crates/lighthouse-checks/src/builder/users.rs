//! `symbol.users`, who uses a declaration or takes it as a parameter, and the
//! project types a written type names.

use std::collections::BTreeMap;

use lighthouse_model::ucm::{FunctionSummary, Model, Symbol, SymbolId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::Builder;

/// One declaration that uses another, or takes it as a parameter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Use {
    pub user: SymbolId,
    /// Whether `user` is one of the callers.
    pub caller: bool,
    /// Whether a parameter of `user` is of the used type.
    pub takes: bool,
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
}

/// The declaration of the project a written type names, by its kind-less id:
/// the type, else the interface.
pub(super) fn declared<'p>(project: &'p dyn Model, ty: &str) -> Option<&'p Symbol> {
    ["type", "interface"]
        .into_iter()
        .find_map(|kind| project.symbol(&SymbolId::parse(&format!("{ty}#{kind}"))?))
}

/// The project types the parameters name, as kind-less ids, one per parameter
/// in order (a type taken twice appears twice).
pub(super) fn named_params(summary: &FunctionSummary) -> impl Iterator<Item = &str> {
    summary
        .signature
        .params
        .iter()
        .filter_map(|p| p.symbol.as_deref())
}

/// The project types the parameters and results name, as kind-less ids.
pub(super) fn signature_types(summary: &FunctionSummary) -> impl Iterator<Item = &str> {
    named_params(summary).chain(
        summary
            .signature
            .results
            .iter()
            .filter_map(|t| t.symbol.as_deref()),
    )
}

/// Who uses or takes each declaration of the project.
pub fn users(project: &dyn Model) -> BTreeMap<SymbolId, Vec<Use>> {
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
