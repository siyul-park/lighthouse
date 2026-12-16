//! The methods that implement an abstract method: what a call of an interface
//! or trait method stands for in the call graph.

use lighthouse_model::ucm::{Model, Symbol, SymbolId, SymbolKind};

/// How many embedded types deep a promoted method is looked for.
const EMBEDDING_DEPTH: usize = 8;

/// The methods that implement an abstract method: those a type that
/// implements its interface carries, a method an embedded field brings
/// included. A method that says which method it implements (a Rust trait
/// impl) counts for that one only; otherwise the name decides, and an inherent
/// method of the same name does not count. `None` for a method with a body or
/// one of no interface.
pub(super) fn implementations(project: &dyn Model, id: &SymbolId) -> Option<Vec<SymbolId>> {
    let symbol = project.symbol(id)?;
    if symbol.kind != SymbolKind::Method || project.function(id).is_some() {
        return None;
    }
    let owner = project.symbol(symbol.owner.as_ref()?)?;
    if owner.kind != SymbolKind::Interface {
        return None;
    }
    Some(
        project
            .implementers(&owner.id)
            .iter()
            .flat_map(|ty| carried(project, ty, symbol, EMBEDDING_DEPTH))
            .collect(),
    )
}

/// The methods that implement `abstract_method` on type `ty`, or when it
/// declares none, on the types it embeds.
fn carried(
    project: &dyn Model,
    ty: &SymbolId,
    abstract_method: &Symbol,
    depth: usize,
) -> Vec<SymbolId> {
    let members = project.members(ty);
    let own: Vec<SymbolId> = members
        .iter()
        .filter_map(|m| project.symbol(m))
        .filter(|m| implements(project, m, abstract_method))
        .map(|m| m.id.clone())
        .collect();
    if !own.is_empty() || depth == 0 {
        return own;
    }
    members
        .iter()
        .filter_map(|m| embedded(project, project.symbol(m)?))
        .flat_map(|inner| carried(project, &inner, abstract_method, depth - 1))
        .collect()
}

/// Whether `method` implements `abstract_method`.
fn implements(project: &dyn Model, method: &Symbol, abstract_method: &Symbol) -> bool {
    if method.kind != SymbolKind::Method || !method.implementation {
        return false;
    }
    match project
        .function(&method.id)
        .and_then(|f| f.implements.as_deref())
    {
        Some(named) => named == abstract_method.id.as_str(),
        None => method.name == abstract_method.name,
    }
}

/// The type an embedded field holds.
fn embedded(project: &dyn Model, field: &Symbol) -> Option<SymbolId> {
    let held = field.type_ref.as_ref()?.symbol.as_ref()?;
    let ty = project.symbol(&SymbolId::parse(&format!("{held}#type"))?)?;
    (field.kind == SymbolKind::Field && field.embedded).then(|| ty.id.clone())
}
