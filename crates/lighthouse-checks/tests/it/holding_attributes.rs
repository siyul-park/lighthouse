//! The attribute `design/holding` of a file: who holds each type, and the
//! cycles of the holding graph.

use std::collections::BTreeMap;

use crate::support::{Subject, World};
use lighthouse_checks::Checks;
use lighthouse_model::ucm::{SymbolKind, TypeRef};
use lighthouse_spec::Catalog;
use serde_json::json;

const FILE: &str = "m/a.ucm";

/// A type `name` of module `m` in [`FILE`].
fn ty(w: &mut World, name: &str) -> lighthouse_model::ucm::Symbol {
    w.symbol("m", name, SymbolKind::Type, FILE)
}

/// A field of `holder` whose type is `held`.
fn hold(
    w: &mut World,
    holder: &lighthouse_model::ucm::Symbol,
    held: &lighthouse_model::ucm::Symbol,
) {
    let mut field = w.member(holder, &format!("f{}", held.name), SymbolKind::Field, FILE);
    field.type_ref = Some(TypeRef {
        text: format!("*{}", held.name),
        symbol: Some(held.id.as_str().trim_end_matches("#type").to_owned()),
        exported: None,
    });
    *w.symbols.last_mut().unwrap() = field;
}

/// The names of the types for which `condition` holds, read of the attribute
/// `design/holding` of the file.
fn types_where(w: &World, condition: &str) -> Vec<String> {
    let rule = format!(
        "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/probe\nspec:\n  title: Probe\n  context: A probe.\n  scope: {{ subject: symbol, tests: include }}\n  requirement: A probe MUST hold.\n  severity: error\n  check:\n    type: cel\n    select: symbol\n    where: {}\n    message: '{{{{ object.name }}}}'\n  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{{ path: a.txt, body: x }}]\n      expect: [{{ line: 1 }}]\n    - name: good\n      language: text\n      kind: valid\n      files: [{{ path: a.txt, body: x }}]\n",
        serde_json::to_string(&format!("object.kind == 'type' && {condition}")).unwrap()
    );
    // The attribute the design pack defines, as a local one.
    let holding = include_str!("../../../../plugins/design/rules/design/file-order/holding.yaml")
        .replace("design/holding", "local/probe-holding")
        .replace("field: holding", "field: probe_holding");
    let local = Catalog::from_local(
        BTreeMap::from([
            ("holding.yaml".to_owned(), holding),
            ("probe.yaml".to_owned(), rule),
        ]),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    let checks = Checks::new(&lighthouse_test_support::composition(), "local", &local).unwrap();
    let catalog = Catalog::overlay(lighthouse_test_support::bundled(), &local).unwrap();
    let subject = Subject {
        plugin: &checks,
        id: "local",
    };
    let mut names: Vec<String> = w
        .try_diagnose_with(&catalog, &subject, "local/probe", json!({}))
        .unwrap()
        .into_iter()
        .map(|d| d.message)
        .collect();
    names.sort();
    names
}

#[test]
fn types_that_hold_each_other_in_a_circle_share_a_cycle() {
    let mut w = World::default();
    let (a, b, c) = (ty(&mut w, "A"), ty(&mut w, "B"), ty(&mut w, "C"));
    hold(&mut w, &a, &b);
    hold(&mut w, &b, &c);
    hold(&mut w, &c, &a);

    let found = types_where(
        &w,
        "request.file.probe_holding.cycles.exists(c, object.id in c && size(c) == 3)",
    );

    assert_eq!(found, ["A", "B", "C"]);
}

#[test]
fn a_type_that_holds_itself_is_a_cycle_of_one() {
    let mut w = World::default();
    let a = ty(&mut w, "A");
    hold(&mut w, &a, &a);

    let found = types_where(
        &w,
        "request.file.probe_holding.cycles.exists(c, c == [object.id])",
    );

    assert_eq!(found, ["A"]);
}

#[test]
fn a_type_on_no_cycle_has_none_and_lists_its_holder() {
    let mut w = World::default();
    let (a, b) = (ty(&mut w, "A"), ty(&mut w, "B"));
    hold(&mut w, &a, &b);

    let cycle = types_where(
        &w,
        "request.file.probe_holding.cycles.exists(c, object.id in c)",
    );
    let held = types_where(
        &w,
        "cel.bind(i, request.file.probe_holding.ids.indexOf(object.id), i >= 0 && size(request.file.probe_holding.holders[i]) == 1)",
    );

    assert!(cycle.is_empty());
    assert_eq!(held, ["B"]);
}

#[test]
fn a_field_whose_resolved_symbol_is_empty_is_read_by_its_text() {
    let mut w = World::default();
    let (a, b) = (ty(&mut w, "A"), ty(&mut w, "B"));
    hold(&mut w, &a, &b);
    hold(&mut w, &b, &a);
    for field in w.symbols.iter_mut().filter(|s| s.kind == SymbolKind::Field) {
        let type_ref = field.type_ref.as_mut().unwrap();
        type_ref.text = type_ref.text.replace('*', "*/m.");
        type_ref.symbol = Some(String::new());
    }

    let found = types_where(
        &w,
        "request.file.probe_holding.cycles.exists(c, object.id in c && size(c) == 2)",
    );

    assert_eq!(found, ["A", "B"]);
}

#[test]
fn every_type_of_a_ring_of_many_holds_the_whole_ring_as_its_cycle() {
    const TYPES: usize = 60;
    const FIELDS: usize = 4;
    let mut w = World::default();
    let types: Vec<_> = (0..TYPES).map(|i| ty(&mut w, &format!("T{i}"))).collect();
    for (i, holder) in types.iter().enumerate() {
        for step in 1..=FIELDS {
            hold(&mut w, holder, &types[(i + step) % TYPES]);
        }
    }

    let found = types_where(
        &w,
        "request.file.probe_holding.cycles.exists(c, object.id in c && size(c) == 60) && cel.bind(i, request.file.probe_holding.ids.indexOf(object.id), size(request.file.probe_holding.holders[i]) == 4)",
    );

    assert_eq!(found.len(), TYPES);
}

#[test]
fn a_name_inside_a_longer_identifier_is_not_held() {
    let mut w = World::default();
    let (holder, short, long) = (ty(&mut w, "H"), ty(&mut w, "A"), ty(&mut w, "AB"));
    hold(&mut w, &holder, &long);
    for field in w.symbols.iter_mut().filter(|s| s.kind == SymbolKind::Field) {
        let type_ref = field.type_ref.as_mut().unwrap();
        type_ref.text = type_ref.text.replace('*', "*/m.");
        type_ref.symbol = Some(String::new());
    }

    let held = types_where(
        &w,
        "cel.bind(i, request.file.probe_holding.ids.indexOf(object.id), i >= 0)",
    );

    assert_eq!(held, ["AB", "H"]);
    assert!(!held.contains(&short.name));
}

#[test]
fn a_file_of_thousands_of_fields_is_read_within_the_time_of_an_attribute() {
    let mut w = World::default();
    let types: Vec<_> = (0..4).map(|i| ty(&mut w, &format!("T{i}"))).collect();
    for n in 0..600 {
        for holder in &types {
            let mut field = w.member(holder, &format!("g{n}"), SymbolKind::Field, FILE);
            field.type_ref = Some(TypeRef {
                text: "[]string".to_owned(),
                symbol: None,
                exported: None,
            });
            *w.symbols.last_mut().unwrap() = field;
        }
    }

    let found = types_where(&w, "size(request.file.probe_holding.ids) >= 0");

    assert_eq!(found.len(), types.len());
}
