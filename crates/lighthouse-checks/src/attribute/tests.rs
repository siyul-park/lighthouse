//! The values of an attribute on a graph whose providers cannot answer now.

use std::{collections::BTreeMap, path::Path, sync::Arc};

use lighthouse_graph::{Durability, Error, Graph, Options};
use lighthouse_model::ucm::{File, Fragment, Host, Symbol, SymbolId, SymbolKind, Visibility};
use lighthouse_plugin::{Plugin, Registry, Runtime, Workspace};
use lighthouse_spec::{Catalog, Content, OVERLAY};

use super::{ATTRIBUTE, set_params};
use crate::{Checks, metrics::Metrics};

/// The attribute `local/work`: how many statements the functions of a file
/// have, which the metrics analyzer measures.
const WORK: &str = "apiVersion: lighthouse/v1alpha1\nkind: Attribute\nmetadata:\n  name: local/work\nspec:\n  subject: file\n  field: work\n  description: How many statements the functions of a file have.\n  value:\n    type: cel\n    expression: 'request.file.symbols.map(s, s.metrics.statements).size()'\n";

/// A rust file `a.rs` with one function.
fn fragment() -> Fragment {
    let id = SymbolId::new("a", &[], "x", SymbolKind::Function);
    Fragment {
        files: vec![File {
            path: "a.rs".into(),
            lang: "rust".to_owned(),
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

/// A graph of `a.rs` whose analyzers cannot read any text now, with the
/// attribute `local/work` declared.
fn unreadable() -> Graph {
    let local = Catalog::from_local(
        BTreeMap::from([("work.yaml".to_owned(), WORK.to_owned())]),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    let comp = crate::compose(&lighthouse_test_support::libraries()).unwrap();
    let checks = Checks::new(&comp, "local", &local).unwrap();
    let mut registry = Registry::default();
    registry.register(&checks).unwrap();
    registry.register(&Metrics).unwrap();
    let runtime = Runtime::new(
        Arc::new(registry),
        (
            |_, _| Err(Error::Incomplete("the text cannot be read now".to_owned())),
            |_, _| Ok(None),
        ),
        Workspace::new(""),
    );
    let mut graph = Graph::in_memory(Options::default().data(Arc::new(runtime))).unwrap();
    checks
        .pulling()
        .unwrap()
        .inputs(&mut graph, &[], &Workspace::new(""))
        .unwrap();
    Host::set_units(&mut graph, &[fragment()]).unwrap();
    let text = Some(Content::of_text("fn x() {}\n"));
    graph
        .set_input(&OVERLAY, &"a.rs".to_owned(), text, Durability::Volatile)
        .unwrap();
    set_params(
        &mut graph,
        "local/work",
        Path::new("a.rs"),
        Default::default(),
    )
    .unwrap();
    graph
}

#[test]
fn an_attribute_whose_provider_cannot_answer_now_is_incomplete_and_not_kept() {
    let graph = unreadable();

    let found = graph.query(&ATTRIBUTE, &("local/work".to_owned(), "a.rs".to_owned()));

    assert!(
        matches!(&found, Err(Error::Incomplete(reason)) if reason.contains("cannot be read now")),
        "{found:?}"
    );
}
