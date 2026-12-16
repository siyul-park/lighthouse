//! Whether a call leads back, for the `local_callers` attribute.

use std::collections::BTreeSet;

use lighthouse_model::ucm::{Model, SymbolId};

/// Whether a call chain leads from `from`, itself included, to one of `goals`.
pub(super) fn reaches(project: &dyn Model, from: &SymbolId, goals: &[&SymbolId]) -> bool {
    let mut seen = BTreeSet::new();
    let mut stack = vec![from];
    while let Some(current) = stack.pop() {
        if goals.contains(&current) {
            return true;
        }
        if seen.insert(current) {
            stack.extend(project.callees(current));
        }
    }
    false
}
