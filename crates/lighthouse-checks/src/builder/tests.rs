use std::path::PathBuf;

use lighthouse_model::{
    Position, Span,
    ucm::{
        Fragment, Model, Node, Place, Project, Reference, ReferenceKind, Resolution, Symbol,
        SymbolId, SymbolKind, Target, Visibility,
    },
};
use lighthouse_plugin::Workspace;

use super::*;
use crate::{builder::Over, indexes::Computed, library::Needs};

/// Functions `f0..` of one file, each calling the next and the last the
/// first: a ring of calls.
fn ring(size: usize) -> Fragment {
    let ids: Vec<SymbolId> = (0..size)
        .map(|i| SymbolId::new("m", &[], &format!("f{i}"), SymbolKind::Function))
        .collect();
    let symbols: Vec<Symbol> = ids
        .iter()
        .enumerate()
        .map(|(i, id)| Symbol {
            id: id.clone(),
            kind: SymbolKind::Function,
            visibility: Visibility::Public,
            owner: None,
            file: "a.go".into(),
            name: format!("f{i}"),
            role: None,
            optional: false,
            type_ref: None,
            embedded: false,
            implementation: false,
            implements: Vec::new(),
        })
        .collect();
    let references = ids
        .iter()
        .enumerate()
        .map(|(i, from)| Reference {
            kind: ReferenceKind::Call,
            from: Node::Symbol(from.clone()),
            to: Target::Path(ids[(i + 1) % size].as_str().to_owned()),
            resolution: Resolution::Syntactic,
            span: Span::at(1, 1),
            when: Default::default(),
            external: false,
            arguments: Vec::new(),
        })
        .collect();
    let places = (1..)
        .zip(&symbols)
        .map(|(line, s)| {
            let at = Position { line, col: 1 };
            Place::new(s.id.clone(), Span { start: at, end: at })
        })
        .collect();
    Fragment {
        files: vec![lighthouse_model::ucm::File {
            path: PathBuf::from("a.go"),
            lang: "go".to_owned(),
            generated: false,
            test: false,
            attributes: Default::default(),
            ..Default::default()
        }],
        symbols,
        places,
        references,
        ..Fragment::default()
    }
}

/// The nodes built, and the nodes kept, when every symbol of the ring is
/// built with what `source` reads.
fn built(source: &str) -> (usize, usize) {
    let project = Project::merge([ring(6)]);
    let ws = Workspace::new(".");
    let indexes = Computed::new(&project, &ws);
    let env = lighthouse_spec::Env::standard()
        .unwrap()
        .with_natives(crate::native::host());
    let needs = Needs::of(&env, [source], []);
    let over = Over {
        model: &project,
        indexes: &indexes,
        ws: &ws,
    };
    let builder = Builder::over(over, &needs, "go");
    for symbol in project.symbols() {
        builder.symbol(symbol);
    }
    (builder.related_builds.get(), builder.related.borrow().len())
}

#[test]
fn a_node_reached_twice_at_one_hop_is_built_once_and_a_cycle_ends() {
    let (builds, kept) =
        built("object.callers.exists(c, c.callers.exists(d, d.callers.exists(e, e.name == '')))");

    assert_eq!(builds, kept, "each (node, hop) once");
    assert!(builds <= 6 * 3, "{builds}: six nodes at three hops at most");
}

#[test]
fn what_is_read_through_a_variable_is_built_once_per_hop_too() {
    let (builds, kept) = built("variables.found.exists(c, c.callers.exists(d, d.name == ''))");

    assert_eq!(builds, kept);
    assert!(builds <= 6 * 3, "{builds}");
}

/// A call written for a test: the name it calls, its place and its arguments
/// (whether each is a constant, the span of a function literal).
type Written<'a> = (&'a str, Span, &'a [(bool, Option<Span>)]);

/// `f` of `a.go` holding the calls it is given, each as a call of `Target`.
fn holding(calls: &[Written<'_>]) -> Project {
    held_by(SymbolKind::Function, calls)
}

/// As [`holding`], with `f` a declaration of `kind`.
fn held_by(kind: SymbolKind, calls: &[Written<'_>]) -> Project {
    use lighthouse_model::ucm::Argument;
    let id = SymbolId::new("m", &[], "f", kind);
    let symbol = Symbol {
        id: id.clone(),
        kind,
        visibility: Visibility::Public,
        owner: None,
        file: "a.go".into(),
        name: "f".to_owned(),
        role: None,
        optional: false,
        type_ref: None,
        embedded: false,
        implementation: false,
        implements: Vec::new(),
    };
    let references = calls
        .iter()
        .map(|(to, span, arguments)| Reference {
            kind: ReferenceKind::Call,
            from: Node::Symbol(id.clone()),
            to: Target::Path((*to).to_owned()),
            resolution: Resolution::Semantic,
            span: *span,
            when: Default::default(),
            external: true,
            arguments: arguments
                .iter()
                .map(|(constant, function)| Argument {
                    parameter: None,
                    constant: *constant,
                    function: *function,
                })
                .collect(),
        })
        .collect();
    let at = Position { line: 1, col: 1 };
    Project::merge([Fragment {
        files: vec![lighthouse_model::ucm::File {
            path: PathBuf::from("a.go"),
            lang: "go".to_owned(),
            ..Default::default()
        }],
        places: vec![Place::new(id.clone(), Span { start: at, end: at })],
        symbols: vec![symbol],
        functions: vec![lighthouse_model::ucm::FunctionSummary {
            symbol: id,
            max_nesting: 0,
            statements: 1,
            top_level: 1,
            params: 0,
            returns: 0,
            tokens: 3,
            flow: Vec::new(),
            forwards_to: None,
            signature: Default::default(),
            events: Vec::new(),
            manual_assertions: 0,
            constructs: false,
            configures: None,
        }],
        references,
        ..Fragment::default()
    }])
}

fn lines(from: u32, to: u32) -> Span {
    Span {
        start: Position { line: from, col: 1 },
        end: Position { line: to, col: 1 },
    }
}

/// A function literal from line `from` to line `to`, written after the callee.
fn literal(from: u32, to: u32) -> Span {
    Span {
        start: Position { line: from, col: 5 },
        end: Position { line: to, col: 2 },
    }
}

fn function_of(project: &Project, source: &str) -> serde_json::Value {
    let ws = Workspace::new(".");
    let indexes = Computed::new(project, &ws);
    let env = lighthouse_spec::Env::standard()
        .unwrap()
        .with_natives(crate::native::host());
    let needs = Needs::of(&env, [source], []);
    let over = Over {
        model: project,
        indexes: &indexes,
        ws: &ws,
    };
    let builder = Builder::over(over, &needs, "go");
    builder.function(project.symbols().next().unwrap()).unwrap()
}

#[test]
fn the_initializer_of_a_variable_is_no_call_of_a_function() {
    let project = held_by(SymbolKind::Var, &[("t::run", lines(1, 1), &[])]);
    let ws = Workspace::new(".");
    let indexes = Computed::new(&project, &ws);
    let env = lighthouse_spec::Env::standard()
        .unwrap()
        .with_natives(crate::native::host());
    let needs = Needs::of(&env, ["object.calls.size() > 0"], []);
    let builder = Builder::over(
        Over {
            model: &project,
            indexes: &indexes,
            ws: &ws,
        },
        &needs,
        "go",
    );

    let f = builder.symbol(project.symbols().next().unwrap());

    assert_eq!(f["calls"], serde_json::json!([]));
}

#[test]
fn a_function_holds_its_calls_with_the_calls_that_enclose_each() {
    let project = holding(&[
        (
            "t::run",
            lines(1, 1),
            &[(true, None), (false, Some(literal(1, 6)))],
        ),
        ("t::poll", lines(2, 2), &[(false, Some(literal(2, 5)))]),
        ("t::check", lines(3, 3), &[]),
        ("t::later", lines(8, 8), &[]),
    ]);

    let f = function_of(&project, "object.calls.size() > 0");

    let names = |call: &serde_json::Value| call["to"]["qualified_name"].clone();
    let calls = f["calls"].as_array().unwrap();
    assert_eq!(
        calls.iter().map(names).collect::<Vec<_>>(),
        ["t::run", "t::poll", "t::check", "t::later"]
    );
    assert_eq!(
        calls[0]["arguments"],
        serde_json::json!([{ "constant": true, "function": false }, { "constant": false, "function": true }])
    );
    let enclosing = |at: usize| -> Vec<_> {
        calls[at]["enclosing"]
            .as_array()
            .unwrap()
            .iter()
            .map(names)
            .collect()
    };
    assert_eq!(enclosing(2), ["t::poll", "t::run"], "innermost first");
    assert_eq!(enclosing(1), ["t::run"]);
    assert!(enclosing(0).is_empty() && enclosing(3).is_empty());
}

#[test]
fn a_place_stated_by_several_guessed_calls_is_one_call() {
    let project = holding(&[
        ("t::a", lines(1, 1), &[]),
        ("t::b", lines(1, 1), &[]),
        ("t::c", lines(2, 2), &[]),
    ]);

    let f = function_of(&project, "object.calls.size() > 0");

    let calls = f["calls"].as_array().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(
        calls[0]["to"]["qualified_name"], "t::a",
        "the first stated stands for the place"
    );
}

#[test]
fn a_place_is_enclosed_by_the_literals_around_it_and_no_sibling() {
    let project = holding(&[
        (
            "t::run",
            lines(1, 1),
            &[(false, Some(literal(1, 9))), (false, Some(literal(10, 14)))],
        ),
        ("t::first", lines(2, 2), &[(false, Some(literal(2, 4)))]),
        ("t::in_first", lines(3, 3), &[]),
        ("t::after_first", lines(5, 5), &[]),
        ("t::second", lines(6, 6), &[(false, Some(literal(6, 8)))]),
        ("t::in_second", lines(7, 7), &[]),
        ("t::in_other_literal", lines(11, 11), &[]),
        ("t::outside", lines(20, 20), &[]),
    ]);

    let f = function_of(&project, "object.calls.size() > 0");

    let enclosing: Vec<Vec<String>> = f["calls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|call| {
            call["enclosing"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["to"]["name"].as_str().unwrap().to_owned())
                .collect()
        })
        .collect();
    assert_eq!(
        enclosing,
        [
            vec![],
            vec!["run"],
            vec!["first", "run"],
            vec!["run"],
            vec!["run"],
            vec!["second", "run"],
            vec!["run"],
            vec![],
        ]
    );
}

#[test]
fn reading_the_role_of_a_function_does_not_find_what_it_builds() {
    let project = holding(&[]);

    let function = function_of(&project, "object.role == 'function'");

    assert_eq!(function["role"], "function");
    assert_eq!(function.get("built"), None);
}
