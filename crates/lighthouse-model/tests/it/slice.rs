//! The model of a project as parts, put together to what `Project::merge`
//! makes of the same fragments.

use std::{collections::BTreeSet, path::PathBuf, sync::Arc};

use lighthouse_model::{
    Position, Span,
    ucm::{
        Declarations, Entry, File, Fragment, Incoming, Module, Node, Place, Project, Reference,
        ReferenceKind, Relations, Resolution, Resolved, Reverse, Sites, Slice, Symbol, SymbolId,
        SymbolKind, Table, Target, Visibility, collisions, declared,
    },
};

fn at() -> Span {
    let p = Position { line: 1, col: 1 };
    Span { start: p, end: p }
}

fn fragment(module: &str, name: &str, callee: Option<&str>) -> Fragment {
    let id = SymbolId::new(module, &[], name, SymbolKind::Function);
    let path = PathBuf::from(format!("{module}/{name}.go"));
    let symbol = Symbol::new(
        id.clone(),
        SymbolKind::Function,
        Visibility::Public,
        path.clone(),
        name,
    );
    let edges = callee.into_iter().map(|to| Reference {
        kind: ReferenceKind::Call,
        from: Node::Symbol(id.clone()),
        to: Target::Path(to.to_owned()),
        resolution: Resolution::Syntactic,
        span: Span::at(1, 1),
        when: Default::default(),
        external: false,
        arguments: Vec::new(),
    });
    let references: Vec<Reference> = edges.collect();
    Fragment {
        files: vec![File {
            path,
            language: "go".to_owned(),
            generated: false,
            test: false,
            attributes: Default::default(),
            ..Default::default()
        }],
        symbols: vec![symbol],
        places: vec![Place::new(id.clone(), at())],
        references,
        ..Fragment::default()
    }
}

#[test]
fn assemble_the_slices_resolved_against_the_table_as_merge_does() {
    let b = SymbolId::new("b", &[], "g", SymbolKind::Function);
    let fragments = [
        fragment("a", "f", Some(b.as_str())),
        fragment("b", "g", None),
    ];
    assert!(collisions(fragments.iter().flat_map(declared)).is_empty());
    let none = BTreeSet::new();
    let slices: Vec<Slice> = fragments
        .iter()
        .map(|part| {
            let path = part.files[0].path.clone();
            Slice::new(path, vec![part.clone()], &none)
        })
        .collect();
    let declarations: Vec<Declarations> = slices.iter().map(Declarations::new).collect();
    let table = Table::new(&declarations);
    let entry: &Entry = table.entry(&b).unwrap();
    assert_eq!(entry.name, "g");
    let resolved: Vec<Resolved> = slices.iter().map(|s| Resolved::new(s, &table)).collect();
    let listed: Vec<_> = resolved.iter().map(Resolved::listed).collect();
    let relations = Relations::new(&table, &listed);
    let reverse: &Reverse = &relations.reverse;
    let incoming = Incoming::new(&resolved[1], &table, reverse);
    assert_eq!(incoming.by_symbol[&b].callers.len(), 1);
    let merged = Project::merge(fragments.clone());
    let sites = Arc::new(Sites::new(&table, &resolved));
    assert_eq!(Project::assemble(&resolved, (&relations, &sites)), merged);
    assert_eq!(Table::of(&fragment_of(&merged)), table);
}

#[test]
fn a_resolved_slice_lists_what_its_symbols_implement() {
    let mut a = fragment("a", "f", None);
    let b = SymbolId::new("b", &[], "g", SymbolKind::Function);
    a.symbols[0].implements = vec![Target::Path(b.as_str().to_owned())];
    let g = fragment("b", "g", None);
    let none = BTreeSet::new();
    let slices: Vec<Slice> = [&a, &g]
        .iter()
        .map(|part| Slice::new(part.files[0].path.clone(), vec![(*part).clone()], &none))
        .collect();
    let declarations: Vec<Declarations> = slices.iter().map(Declarations::new).collect();
    let table = Table::new(&declarations);

    let found = Resolved::new(&slices[0], &table).implemented();

    assert_eq!(found, vec![(a.symbols[0].id.clone(), b)]);
}

fn fragment_of(project: &Project) -> Fragment {
    Fragment {
        files: project.files.clone(),
        modules: project.modules.clone(),
        symbols: project.symbols.clone(),
        places: project.places.clone(),
        ..Fragment::default()
    }
}

#[test]
fn table_modules() {
    let module = |path: &str| Module {
        path: path.to_owned(),
        name: None,
        test_of: None,
        language: None,
        example: false,
    };
    let table = Table::of(&Fragment {
        modules: vec![module("b"), module("a")],
        ..Fragment::default()
    });

    let paths: Vec<&str> = table.modules().map(|module| module.path.as_str()).collect();

    assert_eq!(paths, ["a", "b"]);
}

#[test]
fn declarations_and_table_do_not_depend_on_the_order_of_declarations_or_files() {
    let (a, b) = (fragment("a", "f", None), fragment("b", "g", None));
    let both = |first: &Fragment, second: &Fragment| Fragment {
        symbols: [first.symbols.clone(), second.symbols.clone()].concat(),
        modules: vec![module("b"), module("a")],
        ..Fragment::default()
    };
    let none = BTreeSet::new();
    let slice = |part: Fragment| Slice::new(PathBuf::from("x.go"), vec![part], &none);

    let forward = Declarations::new(&slice(both(&a, &b)));
    let reversed = Declarations::new(&slice(both(&b, &a)));

    assert_eq!(forward, reversed);
    let (in_a, in_b) = (Declarations::new(&slice(a)), Declarations::new(&slice(b)));
    assert_eq!(Table::new([&in_a, &in_b]), Table::new([&in_b, &in_a]));
}

fn module(path: &str) -> Module {
    Module {
        path: path.to_owned(),
        name: None,
        test_of: None,
        language: None,
        example: false,
    }
}
