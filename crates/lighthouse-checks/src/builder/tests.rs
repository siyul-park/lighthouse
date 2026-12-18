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
