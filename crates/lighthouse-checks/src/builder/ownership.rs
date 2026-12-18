//! The attributes about which type or module a function belongs with:
//! `receiver_affinity` and `envy`. They share one way to find the
//! owner of a symbol that a function uses and the owner its callers have.

use std::collections::{BTreeMap, BTreeSet};

use lighthouse_model::ucm::{Model, Node, Symbol, SymbolId, SymbolKind, Target, Visibility};
use serde_json::{Value, json};

use super::{
    Builder,
    effective::{named_params, signature_types},
};
use crate::layout;

impl Builder<'_> {
    /// A private free function whose every production caller is a method of
    /// one owner type, with how it relates to that owner.
    pub(super) fn receiver_affinity(&self, symbol: &Symbol) -> Value {
        let project = self.project;
        let Some(owner) = self.caller_owner(symbol) else {
            return json!({});
        };
        let bare = owner
            .rsplit_once('#')
            .map_or(owner.as_str(), |(head, _)| head);
        let takes_owner_param = project
            .function(&symbol.id)
            .is_some_and(|f| named_params(f).any(|t| t == bare));
        let uses_owner = uses_owner(project, symbol, &owner);
        let owner_name = bare.rsplit("::").next().unwrap_or_default();
        json!({
            "owner": owner,
            "owner_name": owner_name,
            "callers": self.production_callers(symbol).iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            "takes_owner_param": takes_owner_param,
            "uses_owner": uses_owner,
        })
    }

    /// What a free function uses of the project, by type: the members of each
    /// type it uses.
    pub(super) fn envy(&self, symbol: &Symbol) -> Value {
        let project = self.project;
        let used = project.uses(&symbol.id);
        if symbol.kind != SymbolKind::Function || used.is_empty() {
            return json!({});
        }
        let mut members: BTreeMap<&SymbolId, BTreeSet<&str>> = BTreeMap::new();
        // A function that names a type itself (a literal, `var x T`) builds
        // or holds an instance of it: its members are the function's own. A
        // type its signature names is the type it takes or returns, which
        // some providers state as a reference of the function and others do
        // not: it is no more than the use of its members says.
        let signed = project
            .function(&symbol.id)
            .map_or_else(BTreeSet::new, |f| {
                signature_types(f).collect::<BTreeSet<_>>()
            });
        let named: BTreeSet<&SymbolId> = used
            .iter()
            .filter(|id| {
                project
                    .symbol(id)
                    .is_some_and(|s| s.kind == SymbolKind::Type)
                    && !(signed.contains(id.qualified()) && only_in_signature(project, symbol, id))
            })
            .collect();
        for id in used {
            if let Some(owner) = owner_type(project, id)
                && !named.contains(&owner.id)
                && let Some(member) = project.symbol(id)
                && matches!(member.kind, SymbolKind::Field | SymbolKind::Method)
            {
                members.entry(&owner.id).or_default().insert(&member.name);
            }
        }
        let target = members
            .iter()
            .max_by_key(|(id, names)| (names.len(), std::cmp::Reverse(*id)))
            .map(|(id, names)| (*id, names));
        json!({
            "target": target.map_or("", |(id, _)| id.as_str()),
            "target_name": target.and_then(|(id, _)| project.symbol(id)).map_or("", |t| t.name.as_str()),
            "count": target.map_or(0, |(_, names)| names.len()),
            "member_names": target.map(|(_, names)| names.iter().collect::<Vec<_>>()).unwrap_or_default(),
            "others": members.keys().filter(|id| Some(**id) != target.map(|(t, _)| t)).map(|id| id.as_str()).collect::<Vec<_>>(),
            "same_module": target.is_some_and(|(id, _)| id.module() == symbol.id.module()),
            "entry": self.is_entry(symbol),
        })
    }

    /// The owner every production caller of a private free function is a method
    /// of, as the owner key of the callers writes it.
    fn caller_owner(&self, symbol: &Symbol) -> Option<String> {
        if symbol.kind != SymbolKind::Function || symbol.visibility != Visibility::Private {
            return None;
        }
        sole_owner(&self.production_callers(symbol))
    }

    /// Whether the symbol is where the program starts or is wired up: it lies
    /// in a Go `main` package or at the root of a Rust binary, or an `init`
    /// function or a package variable's initializer uses it. Moving such a
    /// function says nothing about its design.
    pub(super) fn is_entry(&self, symbol: &Symbol) -> bool {
        let project = self.project;
        let in_binary = project.module(symbol.id.module()).is_some_and(|m| {
            m.name.as_deref() == Some("main") || (m.path.contains("[bin:") && !m.path.contains('/'))
        });
        in_binary
            || project
                .callers(&symbol.id)
                .iter()
                .chain(project.references(&symbol.id))
                .filter_map(|id| project.symbol(id))
                .any(|user| {
                    user.kind == SymbolKind::Var
                        || (user.kind == SymbolKind::Function && user.name == "init")
                })
    }

    pub(super) fn production_callers(&self, symbol: &Symbol) -> Vec<&Symbol> {
        let project = self.project;
        project
            .callers(&symbol.id)
            .iter()
            .filter(|id| !project.in_test(id))
            .filter_map(|id| project.symbol(id))
            .collect()
    }
}

/// The owner every caller is a method of, when there is at least one caller
/// and they all are methods of the same owner.
fn sole_owner(callers: &[&Symbol]) -> Option<String> {
    let mut owners = callers.iter().map(|c| {
        (c.kind == SymbolKind::Method)
            .then(|| layout::owner_key(c))
            .flatten()
    });
    let first = owners.next()??;
    owners
        .all(|o| o.as_deref() == Some(first.as_str()))
        .then_some(first)
}

/// Whether `function` names the type `ty` only where it declares its
/// signature: every reference it holds to `ty` is on the line of its
/// declaration. A provider that states references in signatures gives it one
/// for each mention; one that reads bodies only gives it none, so a reference
/// elsewhere, such as a `var x T` in the body, is the function's own.
fn only_in_signature(project: &dyn Model, function: &Symbol, ty: &SymbolId) -> bool {
    let Some(place) = project.place(&function.id) else {
        return false;
    };
    project
        .references_from(&function.id)
        .filter(|r| names(&r.to, ty))
        .all(|r| r.span.start.line == place.span.start.line)
}

/// Whether a reference target names the symbol `id`.
fn names(target: &Target, id: &SymbolId) -> bool {
    match target {
        Target::Resolved(Node::Symbol(found)) => found == id,
        Target::Path(path) => path == id.as_str() || path == id.qualified(),
        Target::Resolved(Node::Module(_)) => false,
    }
}

/// The type whose member `id` is: not an interface, whose methods any type
/// may provide.
fn owner_type<'p>(project: &'p dyn Model, id: &SymbolId) -> Option<&'p Symbol> {
    project
        .symbol(id)?
        .owner
        .as_ref()
        .and_then(|owner| project.symbol(owner))
        .filter(|owner| owner.kind == SymbolKind::Type)
}

/// Whether the function calls or references the owner type or one of its
/// members: without that, it has no more to do with the owner than with any
/// other type, however few callers it has.
fn uses_owner(project: &dyn Model, symbol: &Symbol, owner: &str) -> bool {
    let Some(owner_id) = SymbolId::parse(owner)
        .and_then(|id| project.symbol(&id))
        .map(|o| o.id.clone())
    else {
        return false;
    };
    project.uses(&symbol.id).iter().any(|used| {
        *used == owner_id
            || project
                .symbol(used)
                .is_some_and(|u| u.owner.as_ref() == Some(&owner_id))
    })
}
