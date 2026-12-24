//! The import paths of every module, as its files write them.

use std::collections::BTreeMap;

use lighthouse_model::ucm::{CodeModel, Node, ReferenceKind, Target};

/// The import paths of every module.
pub(crate) fn imports(project: &dyn CodeModel) -> BTreeMap<String, Vec<String>> {
    let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for reference in project
        .all_references()
        .filter(|e| e.kind == ReferenceKind::Import)
    {
        let Node::Module(from) = &reference.from else {
            continue;
        };
        let to = match &reference.to {
            Target::Path(path) | Target::Resolved(Node::Module(path)) => path,
            Target::Resolved(Node::Symbol(_)) => continue,
        };
        found.entry(from.clone()).or_default().push(to.clone());
    }
    for paths in found.values_mut() {
        paths.sort();
        paths.dedup();
    }
    found
}
