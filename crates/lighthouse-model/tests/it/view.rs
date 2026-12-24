//! The model as the graph holds it, read through a view.

use std::sync::atomic::{AtomicUsize, Ordering};

use lighthouse_graph::{Error, Graph, Options, Query};
use lighthouse_model::{
    Position, Span,
    ucm::{
        CodeModel, Comment, File, Fragment, Held, Host, Module, Place, Symbol, SymbolId,
        SymbolKind, View, Visibility, register,
    },
};

fn fragment(module: &str, name: &str, test: bool) -> Fragment {
    let at = Position { line: 1, col: 1 };
    let kind = if test {
        SymbolKind::Test
    } else {
        SymbolKind::Function
    };
    let id = SymbolId::new(module, &[], name, kind);
    let path = format!("{module}/{name}.go");
    let symbol = Symbol::new(
        id.clone(),
        kind,
        Visibility::Public,
        path.clone().into(),
        name,
    );
    Fragment {
        files: vec![File {
            path: path.into(),
            language: "go".to_owned(),
            generated: false,
            test,
            attributes: Default::default(),
            ..Default::default()
        }],
        symbols: vec![symbol],
        places: vec![Place::new(id.clone(), Span { start: at, end: at })],
        ..Fragment::default()
    }
}

fn graph(parts: &[Fragment]) -> Graph {
    let mut graph = Graph::in_memory(Options::default()).unwrap();
    Host::set_units(&mut graph, parts).unwrap();
    graph
}

#[test]
fn view() {
    let graph = graph(&[fragment("a", "f", false), fragment("a", "t", true)]);
    let held = Held::default();
    let view = View::new(&graph, &held).unwrap();
    let id = SymbolId::new("a", &[], "f", SymbolKind::Function);

    assert_eq!(view.symbol(&id).map(|s| s.name.as_str()), Some("f"));
    assert_eq!(view.symbols().count(), 2);
    assert_eq!(view.tests_in("a").count(), 1);
    assert!(view.file("a/f.go".as_ref()).is_some());
}

/// A fence that restates a module of the project does not make it an example.
#[test]
fn a_module_a_file_of_the_project_declares_keeps_its_tests() {
    let module = |example| Module {
        path: "a".to_owned(),
        name: None,
        test_of: None,
        language: None,
        example,
    };
    let mut written = fragment("a", "t", true);
    written.modules = vec![module(false)];
    let mut fence = fragment("a", "f", false);
    fence.modules = vec![module(true)];
    let graph = graph(&[written, fence]);
    let held = Held::default();
    let view = View::new(&graph, &held).unwrap();

    assert_eq!(view.tests_in("a").count(), 1);
}

#[test]
fn a_view_gives_the_comments_before_a_position_nearest_first() {
    let comment = |line, text: &str| {
        let at = Position { line, col: 1 };
        Comment {
            file: "a/f.go".into(),
            span: Span { start: at, end: at },
            text: text.to_owned(),
            attached_to: None,
        }
    };
    let mut written = fragment("a", "f", false);
    written.comments = vec![
        comment(5, "// after"),
        comment(3, "// near"),
        comment(1, "// far"),
    ];
    let graph = graph(&[written]);
    let held = Held::default();
    let view = View::new(&graph, &held).unwrap();

    let texts: Vec<&str> = view
        .comments_before("a/f.go".as_ref(), Position { line: 3, col: 1 })
        .map(|c| c.text.as_str())
        .collect();

    assert_eq!(texts, ["// near", "// far"]);
}

#[test]
fn stated_files() {
    let graph = graph(&[fragment("a", "f", false), fragment("a", "t", true)]);

    let mut stated = lighthouse_model::ucm::stated_files(&graph).unwrap();
    stated.sort_by(|a, b| a.0.path.cmp(&b.0.path));

    let stated: Vec<_> = stated
        .iter()
        .map(|(file, tested)| (file.path.to_str().unwrap(), *tested))
        .collect();
    assert_eq!(stated, [("a/f.go", false), ("a/t.go", true)]);
}

#[test]
fn view_new() {
    let graph = graph(&[]);
    let held = Held::default();

    assert!(View::new(&graph, &held).is_ok());
}

#[test]
fn view_failure() {
    let graph = graph(&[fragment("a", "f", false)]);
    let held = Held::default();
    let view = View::new(&graph, &held).unwrap();

    assert_eq!(view.symbols().count(), 1);
    assert!(view.failure().is_none());
}

static RUNS: AtomicUsize = AtomicUsize::new(0);
static SYMBOL_COUNT: Query<(), usize> = Query::new("symbol_count", symbol_count);

fn symbol_count(graph: &Graph, _: &()) -> Result<usize, Error> {
    RUNS.fetch_add(1, Ordering::SeqCst);
    let held = Held::default();
    let view = View::new(graph, &held)?;
    Ok(view.symbols().count())
}

#[test]
fn view_symbols_ignore_places() {
    let mut graph = graph(&[fragment("a", "f", false), fragment("b", "g", false)]);
    SYMBOL_COUNT.register(&graph).unwrap();
    assert_eq!(*graph.query(&SYMBOL_COUNT, &()).unwrap(), 2);

    let mut moved = fragment("b", "g", false);
    let at = Position { line: 5, col: 1 };
    moved.places[0].span = Span { start: at, end: at };
    Host::set_units(&mut graph, &[fragment("a", "f", false), moved]).unwrap();

    assert_eq!(*graph.query(&SYMBOL_COUNT, &()).unwrap(), 2);
    assert_eq!(RUNS.load(Ordering::SeqCst), 1);
}

static PLACED: Query<(), bool> = Query::new("placed", placed);

fn placed(graph: &Graph, _: &()) -> Result<bool, Error> {
    let held = Held::default();
    let view = View::new(graph, &held)?;
    let id = SymbolId::new("a", &[], "f", SymbolKind::Function);
    Ok(view.place(&id).is_some())
}

fn reopened(path: &std::path::Path, parts: &[Fragment]) -> Graph {
    let mut graph = Graph::open(path, Options::default()).unwrap();
    Host::set_units(&mut graph, parts).unwrap();
    graph
}

#[test]
fn register_lets_a_stored_node_that_read_places_be_validated_before_any_is_pulled() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("graph.db");
    let mut first = reopened(
        &path,
        &[fragment("a", "f", false), fragment("b", "g", false)],
    );
    first.query(&PLACED, &()).unwrap();
    first.commit().unwrap();
    drop(first);

    let mut moved = fragment("b", "g", false);
    let at = Position { line: 5, col: 1 };
    moved.places[0].span = Span { start: at, end: at };
    let second = reopened(&path, &[fragment("a", "f", false), moved]);
    register(&second).unwrap();
    second.query(&PLACED, &()).unwrap();

    let ran = second.take_executed();
    assert!(
        !ran.iter().any(|label| label.starts_with("placed(")),
        "{ran:?}"
    );
}
