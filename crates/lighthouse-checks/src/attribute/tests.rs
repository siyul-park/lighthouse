//! The values of an attribute on a graph that cannot value it now.

use std::{collections::BTreeMap, path::Path, sync::Arc};

use lighthouse_graph::{Durability, Error, Graph, Options};
use lighthouse_model::ucm::{File, Fragment, Host, Symbol, SymbolId, SymbolKind, Visibility};
use lighthouse_plugin::{Plugin, Registry, Runtime, Workspace};
use lighthouse_spec::{Catalog, Content, OVERLAY, SubjectKind};
use serde_json::Value;

use super::{ATTRIBUTE, Evaluated, set_params, subject};
use crate::{
    Checks,
    native::{Built, Data, Natives},
};

/// The attribute `local/work`: how many statements the functions of a file
/// have, scaled.
const WORK: &str = "apiVersion: lighthouse/v1alpha1\nkind: Attribute\nmetadata:\n  name: local/work\nspec:\n  subject: file\n  field: work\n  description: How many statements the functions of a file have.\n  params:\n    properties:\n      scale: { type: integer, default: 1, description: A factor. }\n  value:\n    type: cel\n    expression: 'request.file.symbols.map(s, s.metrics.statements).size() * params.scale'\n";

/// A rust file `a.rs` with one function.
fn fragment() -> Fragment {
    let id = SymbolId::new("a", &[], "x", SymbolKind::Function);
    Fragment {
        files: vec![File {
            path: "a.rs".into(),
            language: "rust".to_owned(),
            generated: false,
            test: false,
            attributes: Default::default(),
            ..Default::default()
        }],
        symbols: vec![Symbol::new(
            id,
            SymbolKind::Function,
            Visibility::Private,
            "a.rs".into(),
            "x",
        )],
        ..Fragment::default()
    }
}

/// A graph of `a.rs` with the attribute `local/work` declared.
fn graph() -> Graph {
    let local = Catalog::from_local(
        BTreeMap::from([("work.yaml".to_owned(), WORK.to_owned())]),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    let comp = crate::compose(&lighthouse_test_support::libraries()).unwrap();
    let checks = Checks::new(&comp, "local", &local).unwrap();
    let mut registry = Registry::default();
    registry.register(&checks).unwrap();
    let runtime = Runtime::new(
        Arc::new(registry),
        (|_, _| Ok(Arc::new(None)), |_, _| Ok(None)),
        Workspace::new(""),
    );
    let mut graph = Graph::in_memory(Options::default().data(Arc::new(runtime))).unwrap();
    checks
        .attribute_source()
        .unwrap()
        .inputs(&mut graph, &[], &Workspace::new(""))
        .unwrap();
    Host::set_units(&mut graph, &[fragment()]).unwrap();
    let text = Some(Content::of_text("fn x() {}\n"));
    graph
        .set_input(&OVERLAY, &"a.rs".to_owned(), text, Durability::Volatile)
        .unwrap();
    graph
}

/// The value of `local/work` in `a.rs` with `scale` configured there.
fn scaled(graph: &mut Graph, scale: Value) -> Result<Arc<Evaluated>, Error> {
    let params = serde_json::Map::from_iter([("scale".to_owned(), scale)]);
    let configured = BTreeMap::from([("local/work".to_owned(), params)]);
    set_params(graph, &[Path::new("a.rs")], configured).unwrap();
    graph.query(&ATTRIBUTE, &("local/work".to_owned(), "a.rs".to_owned()))
}

#[test]
fn an_attribute_that_cannot_be_valued_now_is_incomplete_and_not_kept() {
    let mut graph = graph();

    let refused = scaled(&mut graph, "much".into());
    let valued = scaled(&mut graph, 2.into());

    assert!(
        matches!(&refused, Err(Error::Incomplete(reason)) if reason.contains("do not resolve")),
        "{refused:?}"
    );
    assert!(
        matches!(valued.as_deref(), Ok(Evaluated::Valued(_))),
        "{valued:?}"
    );
}

/// A node a graph holds is read with the attributes that are its fields, an
/// attribute over a field of the same name.
#[test]
fn a_node_with_an_attribute_gives_the_attribute() {
    let held = Data::Map(BTreeMap::from([
        ("name".to_owned(), Data::Text("x".to_owned())),
        ("work".to_owned(), Data::Null),
    ]));
    let natives = Arc::new(Natives::of(vec![(
        "a::x".to_owned(),
        Built::of(Some(held)),
    )]));
    let values = BTreeMap::from([("a::x".to_owned(), Data::Int(3))]);
    let deps = vec![(
        "work".to_owned(),
        SubjectKind::Function,
        Arc::new(Evaluated::Valued(values)),
    )];

    let node = subject(&natives, 0, &deps, "a::x").unwrap();

    let cel::Value::Map(map) = cel::Value::try_from(node.val()).unwrap() else {
        panic!("a node is a map");
    };
    let field = |name: &str| map.get(&cel::objects::Key::from(name.to_owned())).cloned();
    assert_eq!(field("work"), Some(cel::Value::Int(3)));
    assert_eq!(
        field("name"),
        Some(cel::Value::String(Arc::new("x".to_owned())))
    );
    assert_eq!(map.map.len(), 2);
}
