//! `sole_callees`: the private functions that exist only to serve one function,
//! which can be neither reused nor read apart from it.

use std::collections::BTreeSet;

use lighthouse_model::ucm::{
    CodeModel, Node, ReferenceKind, Symbol, SymbolId, SymbolKind, Target, Visibility,
};

/// The functions only `root` calls, then those only they call, breadth first
/// in the order of the callees. Empty for a function that only one other
/// calls: it is among the callees of that one, so no function is held twice.
pub(super) fn sole_callees(project: &dyn CodeModel, root: &Symbol) -> Vec<SymbolId> {
    let mut found = Vec::new();
    if sole_caller(project, root).is_some() {
        return found;
    }
    let mut seen = BTreeSet::from([&root.id]);
    let mut order = vec![&root.id];
    let mut at = 0;
    while let Some(&caller) = order.get(at) {
        at += 1;
        for callee in project.callees(caller) {
            let serves = project
                .symbol(callee)
                .and_then(|s| sole_caller(project, s))
                .is_some_and(|c| c.id == *caller);
            if serves && seen.insert(callee) {
                order.push(callee);
                found.push(callee.clone());
            }
        }
    }
    found
}

/// The one production function that calls the private function `callee`,
/// when nothing else uses it: not a test, not a value use, not a call to
/// itself, not a function that implements an interface.
fn sole_caller<'p>(project: &'p dyn CodeModel, callee: &Symbol) -> Option<&'p Symbol> {
    let serves = callee.visibility == Visibility::Private
        && matches!(callee.kind, SymbolKind::Function | SymbolKind::Method)
        && !callee.implementation
        && project.references(&callee.id).is_empty()
        && !project.in_test(&callee.id)
        && !calls_itself(project, &callee.id);
    if !serves {
        return None;
    }
    let mut callers = project
        .callers(&callee.id)
        .iter()
        .filter(|id| !project.in_test(id));
    let caller = callers.next()?;
    if callers.next().is_some() {
        return None;
    }
    project
        .symbol(caller)
        .filter(|s| matches!(s.kind, SymbolKind::Function | SymbolKind::Method))
}

/// `callers` hides the reference of a function to itself, so it is read here.
fn calls_itself(project: &dyn CodeModel, id: &SymbolId) -> bool {
    project.references_from(id).any(|reference| {
        reference.kind == ReferenceKind::Call
            && matches!(&reference.to, Target::Resolved(Node::Symbol(to)) if to == id)
    })
}
