//! What the checks over modules know about each one beyond its path: where it
//! is declared, how much it declares and who imports it.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use lighthouse_model::{
    Span,
    ucm::{CodeModel, Node, ReferenceKind, Symbol, SymbolKind, Target},
};

/// A module that declares a symbol.
pub(crate) struct Declared<'p> {
    /// The symbol that sorts first by file and position; the findings of a
    /// project rule about the module are reported there.
    pub(crate) anchor: &'p Symbol,
    /// Where the anchor is.
    pub(crate) anchor_span: Span,
    /// Semantic language of the module, distinct from the physical host format.
    pub(crate) language: String,
    /// The files that declare a symbol of it.
    pub(crate) files: BTreeSet<&'p Path>,
    /// Lines from the first to the last declaration, summed over the module's
    /// files: file lengths are not part of the code model.
    pub(crate) lines: u32,
    /// The distinct production modules that import the module; examples are
    /// not.
    pub(crate) dependents: BTreeSet<String>,
    /// The declarations of the module: types, interfaces, constants,
    /// variables and functions at module level, without `init`.
    pub(crate) symbol_count: usize,
    /// Immediate child modules that declare symbols.
    pub(crate) children: Vec<String>,
}

/// Every module that declares a symbol, by path, in one pass over the symbols.
pub(crate) fn index(project: &dyn CodeModel) -> BTreeMap<&str, Declared<'_>> {
    let mut modules: BTreeMap<&str, Declared> = BTreeMap::new();
    let mut extents: BTreeMap<(&str, &Path), (u32, u32)> = BTreeMap::new();
    for symbol in project.symbols() {
        let path = symbol.id.module();
        let place = project.place(&symbol.id);
        let at = crate::base::span_of(project, &symbol.id);
        let span = place.and_then(|p| p.extent).unwrap_or(at);
        let (first, last) = extents
            .entry((path, symbol.file.as_path()))
            .or_insert((span.start.line, span.end.line));
        *first = (*first).min(span.start.line);
        *last = (*last).max(span.end.line);
        let language = project
            .language_of(symbol)
            .map_or_else(String::new, str::to_owned);
        let module = modules.entry(path).or_insert_with(|| Declared {
            anchor: symbol,
            anchor_span: at,
            language,
            files: BTreeSet::new(),
            lines: 0,
            dependents: BTreeSet::new(),
            symbol_count: 0,
            children: Vec::new(),
        });
        module.files.insert(symbol.file.as_path());
        if (&symbol.file, at.start) < (&module.anchor.file, module.anchor_span.start) {
            module.anchor = symbol;
            module.anchor_span = at;
        }
        module.symbol_count += usize::from(declares(symbol));
    }
    for ((path, _), (first, last)) in extents {
        if let Some(module) = modules.get_mut(path) {
            module.lines += last - first + 1;
        }
    }
    for reference in project
        .all_references()
        .filter(|e| e.kind == ReferenceKind::Import)
    {
        let (Node::Module(from), Target::Resolved(Node::Module(to))) =
            (&reference.from, &reference.to)
        else {
            continue;
        };
        let production = project
            .module(from)
            .is_some_and(|m| m.test_of.is_none() && !m.example);
        if from != to
            && production
            && let Some(module) = modules.get_mut(to.as_str())
        {
            module.dependents.insert(from.clone());
        }
    }
    let paths: Vec<String> = modules.keys().map(|path| (*path).to_owned()).collect();
    let mut children: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for path in &paths {
        if path == "." || project.module(path).is_some_and(|m| m.example) {
            continue;
        }
        let parent = path.rsplit_once('/').map_or(".", |(parent, _)| parent);
        children
            .entry(parent.to_owned())
            .or_default()
            .push(path.clone());
    }
    for (path, children) in children {
        if let Some(module) = modules.get_mut(path.as_str()) {
            module.children = children;
        }
    }
    modules
}

/// The attributes every module that declares a symbol has of itself, by path:
/// what a check about modules reads of it before what it asks for.
pub(crate) fn values(project: &dyn CodeModel) -> BTreeMap<String, crate::native::Data> {
    let declared = index(project);
    project
        .modules()
        .filter_map(|module| {
            let declared = declared.get(module.path.as_str())?;
            let value = crate::base::module(module, declared);
            Some((module.path.clone(), crate::native::Data::from(&value)))
        })
        .collect()
}

fn declares(symbol: &Symbol) -> bool {
    symbol.owner.is_none()
        && symbol.name != "init"
        && matches!(
            symbol.kind,
            SymbolKind::Type
                | SymbolKind::Interface
                | SymbolKind::Const
                | SymbolKind::Var
                | SymbolKind::Function
        )
}
