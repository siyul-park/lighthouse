//! The model of a project as parts that a query graph keeps one by one: a
//! file's slice, the slice with its targets resolved, the reverse maps of all
//! the references, and what a file sees of them. `Project::assemble` puts them
//! together, to the same result as `Project::merge` of the fragments.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Arc,
};

use serde::{Deserialize, Serialize};

use super::{
    Fragment, Located, Node, Reference, ReferenceKind, Resolution, SymbolId, Table, Target,
    merge::{order_sites, resolve_in, site_of},
    qualify,
};

/// The modules a fragment declares for [`collisions`], as the slice of a file
/// would qualify them.
pub use qualify::{collisions, declared};

/// A slice with its reference, test and forwarding targets resolved against the
/// table, and how many targets stayed ambiguous.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resolved {
    pub(crate) slice: Slice,
    pub(crate) ambiguous: usize,
}

impl Resolved {
    /// `slice` with its targets resolved against `table`.
    pub fn new(slice: &Slice, table: &Table) -> Self {
        let mut slice = slice.clone();
        let ambiguous = resolve_in(&mut slice.fragment, table);
        Self { slice, ambiguous }
    }

    /// What the symbols of the slice implement among the symbols of the
    /// project: the symbol, and the one it implements.
    pub fn implemented(&self) -> Vec<(SymbolId, SymbolId)> {
        let mut found = Vec::new();
        for symbol in &self.slice.fragment.symbols {
            for target in &symbol.implements {
                if let Target::Resolved(Node::Symbol(to)) = target {
                    found.push((symbol.id.clone(), to.clone()));
                }
            }
        }
        found
    }

    /// The references of the slice and what its symbols implement, as one
    /// file states them: what a read of the relations of the project takes
    /// of it.
    pub fn listed(&self) -> Listed {
        Listed {
            references: self.slice.fragment.references.clone(),
            implemented: self.implemented(),
        }
    }
}

/// What one file says of the relations of the project: its references in the
/// order they stand, and the symbols its symbols implement.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listed {
    pub(crate) references: Vec<Reference>,
    pub(crate) implemented: Vec<(SymbolId, SymbolId)>,
}

/// What a file contributes to the project: the fragments whose first file it is,
/// qualified and put one after the other in the order the host gave them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slice {
    pub(crate) path: PathBuf,
    pub(crate) fragment: Fragment,
}

impl Slice {
    /// The slice of `path` of these fragments; `collisions` are the module
    /// paths declared in several languages.
    pub fn new(path: PathBuf, parts: Vec<Fragment>, collisions: &BTreeSet<String>) -> Self {
        let mut slice = Self {
            path,
            ..Self::default()
        };
        for mut part in parts {
            qualify::qualify_part(&mut part, collisions);
            let all = &mut slice.fragment;
            all.files.extend(part.files);
            all.modules.extend(part.modules);
            all.symbols.extend(part.symbols);
            all.places.extend(part.places);
            all.references.extend(part.references);
            all.functions.extend(part.functions);
            all.comments.extend(part.comments);
        }
        slice
    }
}

/// What every reference of the project adds up to, apart from where they are:
/// the reverse maps.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Relations {
    pub reverse: Arc<Reverse>,
}

impl Relations {
    /// `listed` are the references of the files, [`Resolved::listed`], in the
    /// order of their paths.
    pub fn new<'a>(table: &Table, listed: impl IntoIterator<Item = &'a Listed>) -> Self {
        let mut references: Vec<&Reference> = Vec::new();
        let mut implemented = Vec::new();
        for listed in listed {
            implemented.extend(listed.implemented.iter());
            references.extend(listed.references.iter());
        }
        Self {
            reverse: Arc::new(Reverse::link(table, references.into_iter(), implemented)),
        }
    }
}

/// The relations between symbols, by the symbol at the end that is asked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reverse {
    pub(crate) callers: BTreeMap<SymbolId, Vec<SymbolId>>,
    pub(crate) callees: BTreeMap<SymbolId, Vec<SymbolId>>,
    pub(crate) references: BTreeMap<SymbolId, Vec<SymbolId>>,
    pub(crate) uses: BTreeMap<SymbolId, Vec<SymbolId>>,
    pub(crate) members: BTreeMap<SymbolId, Vec<SymbolId>>,
    pub(crate) implementers: BTreeMap<SymbolId, Vec<SymbolId>>,
}

impl Reverse {
    /// Links the references, in the project's order: the calls, uses and
    /// references between resolved symbols of project code; the implementers
    /// of interfaces, from what the symbols implement; and the members of
    /// every owner.
    pub(super) fn link<'a>(
        table: &Table,
        references: impl Iterator<Item = &'a Reference>,
        implemented: impl IntoIterator<Item = &'a (SymbolId, SymbolId)>,
    ) -> Self {
        let mut reverse = Self::default();
        let mut calls = BTreeSet::new();
        let mut references_of = BTreeSet::new();
        let mut uses = BTreeSet::new();
        // An example uses nothing: its references stay as sites of use, and are
        // not callers, references or implementers of what they name.
        let in_example = |from: &SymbolId| {
            let in_example_file = table
                .symbols
                .get(from)
                .is_some_and(|entry| table.examples.contains(&entry.file));
            table.modules.get(from.module()) == Some(&true) || in_example_file
        };
        let implementers: BTreeSet<(&SymbolId, &SymbolId)> = implemented
            .into_iter()
            .filter(|(from, _)| !in_example(from))
            .map(|(from, to)| (to, from))
            .collect();
        for (to, from) in implementers {
            reverse
                .implementers
                .entry(to.clone())
                .or_default()
                .push(from.clone());
        }
        for reference in references {
            let Node::Symbol(from) = &reference.from else {
                continue;
            };
            if in_example(from) {
                continue;
            }
            let Target::Resolved(Node::Symbol(to)) = &reference.to else {
                continue;
            };
            let precise = reference.resolution != Resolution::Heuristic;
            let call = reference.kind == ReferenceKind::Call;
            let uses_it = call || reference.kind.is_use();
            if from != to && precise && uses_it {
                uses.insert((from, to));
            }
            if from == to || !uses_it {
                continue;
            }
            if call {
                if precise {
                    calls.insert((from, to));
                }
            } else {
                references_of.insert((from, to));
            }
        }
        for (from, to) in calls {
            reverse
                .callees
                .entry(from.clone())
                .or_default()
                .push(to.clone());
            reverse
                .callers
                .entry(to.clone())
                .or_default()
                .push(from.clone());
        }
        for (from, to) in uses {
            reverse
                .uses
                .entry(from.clone())
                .or_default()
                .push(to.clone());
        }
        for (from, to) in references_of {
            reverse
                .references
                .entry(to.clone())
                .or_default()
                .push(from.clone());
        }
        for (id, entry) in &table.symbols {
            if let Some(owner) = &entry.owner {
                reverse
                    .members
                    .entry(owner.clone())
                    .or_default()
                    .push(id.clone());
            }
        }
        reverse
    }
}

/// Where the references refer to a symbol from, by the symbol: the one thing
/// of the references that an edit moving a line changes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sites(pub(crate) BTreeMap<SymbolId, Vec<Located>>);

impl Sites {
    /// `resolved` are the slices in the order of their paths.
    pub fn new<'a>(table: &Table, resolved: impl IntoIterator<Item = &'a Resolved>) -> Self {
        let mut sites: BTreeMap<SymbolId, Vec<Located>> = BTreeMap::new();
        for resolved in resolved {
            let slice = &resolved.slice;
            for reference in &slice.fragment.references {
                if let Some((to, site)) = site_of(reference, Some(&slice.path), table) {
                    sites.entry(to).or_default().push(site);
                }
            }
        }
        order_sites(&mut sites);
        Self(sites)
    }
}

/// What the rest of the project says of the symbols a file declares: who calls
/// and references them, who implements them, whose owner they are.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Incoming {
    pub by_symbol: BTreeMap<SymbolId, Tie>,
}

/// The other ends of the relations that end at one symbol.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tie {
    pub callers: Vec<SymbolId>,
    pub(crate) references: Vec<SymbolId>,
    pub(crate) implementers: Vec<SymbolId>,
    pub(crate) members: Vec<SymbolId>,
    /// The symbols it calls, which what other files repeat decides.
    pub(crate) callees: Vec<SymbolId>,
    /// The symbols it calls or references through a resolved reference.
    pub(crate) uses: Vec<SymbolId>,
}

impl Incoming {
    /// The projection of the reverse maps onto the symbols declared in the
    /// file of `resolved`.
    pub fn new(resolved: &Resolved, table: &Table, reverse: &Reverse) -> Self {
        let path = &resolved.slice.path;
        let mut by_symbol = BTreeMap::new();
        for symbol in &resolved.slice.fragment.symbols {
            if table.entry(&symbol.id).is_none_or(|e| &e.file != path) {
                continue;
            }
            let of = |map: &BTreeMap<SymbolId, Vec<SymbolId>>| {
                map.get(&symbol.id).cloned().unwrap_or_default()
            };
            let tie = Tie {
                callers: of(&reverse.callers),
                references: of(&reverse.references),
                implementers: of(&reverse.implementers),
                members: of(&reverse.members),
                callees: of(&reverse.callees),
                uses: of(&reverse.uses),
            };
            if tie != Tie::default() {
                by_symbol.insert(symbol.id.clone(), tie);
            }
        }
        Self { by_symbol }
    }
}
