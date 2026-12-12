//! Attributes on the graph: evaluated once per file, read like facts, in a
//! read class of their own, configured by the project, and absent for the
//! languages that have no block.

use std::{collections::BTreeMap, sync::Mutex};

use crate::support::{Subject, World};
use lighthouse_checks::Checks;
use lighthouse_model::ucm::SymbolKind;
use lighthouse_spec::Catalog;
use serde_json::json;

/// The attribute tests share the deadline variable and the counters.
static SERIAL: Mutex<()> = Mutex::new(());

/// A local file attribute `local/size` whose field `size` counts the symbols
/// of the file, with `extra` lines after its spec, and a probe over symbols
/// that reads it: `where` and `message` are the probe's.
fn layer(extra: &str, probe: &str) -> (Catalog, Checks) {
    let attribute = format!(
        "apiVersion: lighthouse/v1alpha1\nkind: Attribute\nmetadata:\n  name: local/size\nspec:\n  subject: file\n  field: size\n  description: How many symbols a file has.\n  params:\n    properties:\n      scale:\n        {{ type: integer, default: 1, description: A factor. }}\n{extra}"
    );
    let decision = format!(
        "apiVersion: lighthouse/v1alpha1\nkind: Decision\nmetadata:\n  name: local/probe\nspec:\n  title: Probe\n  context: A probe.\n  scope: {{ subject: symbol, tests: include }}\n  requirement: A probe MUST hold.\n  severity: error\n  check:\n    type: cel\n    select: function\n{probe}  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{{ path: a.txt, body: x }}]\n      expect: [{{ line: 1 }}]\n    - name: good\n      language: text\n      kind: valid\n      files: [{{ path: a.txt, body: x }}]\n"
    );
    let local = Catalog::from_local(
        BTreeMap::from([
            ("size.yaml".to_owned(), attribute),
            ("probe.yaml".to_owned(), decision),
        ]),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    let comp = lighthouse_test_support::composition();
    let checks = Checks::new(&comp, "local", &local).unwrap();
    let catalog = Catalog::overlay(lighthouse_test_support::bundled(), &local).unwrap();
    (catalog, checks)
}

const VALUE: &str =
    "  value:\n    type: cel\n    expression: 'request.file.symbols.size() * params.scale'\n";
const READS: &str =
    "    where: 'true'\n    message: 'size {{ request.file.size }} of {{ object.name }}'\n";

fn world() -> World {
    let mut w = World::default();
    for name in ["One", "Two", "Three"] {
        w.func("m", name, "m/a.ucm");
    }
    w
}

fn messages(catalog: &Catalog, checks: &Checks, w: &World) -> Result<Vec<String>, String> {
    let subject = Subject {
        plugin: checks,
        id: "local",
    };
    w.try_diagnose_with(catalog, &subject, "local/probe", json!({}))
        .map(|found| {
            let mut found: Vec<String> = found.into_iter().map(|d| d.message).collect();
            found.sort();
            found
        })
}

#[test]
fn an_attribute_is_read_like_a_fact_and_evaluated_once_per_file() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (catalog, checks) = layer(VALUE, READS);
    let before = lighthouse_checks::counters()
        .get("local/size")
        .copied()
        .unwrap_or_default();

    let found = messages(&catalog, &checks, &world()).unwrap();

    assert_eq!(found, ["size 3 of One", "size 3 of Three", "size 3 of Two"]);
    let after = lighthouse_checks::counters()["local/size"];
    assert_eq!(
        after.evaluations - before.evaluations,
        1,
        "three readers, one evaluation"
    );
}

#[test]
fn the_value_is_the_same_whichever_decision_reads_it() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (catalog, checks) = layer(VALUE, READS);
    let wide = "    where: 'object.statements >= 0'\n    message: 'size {{ request.file.size }} of {{ object.name }} at {{ object.callers.size() }}'\n";
    let (wide_catalog, wide_checks) = layer(VALUE, wide);

    let narrow = messages(&catalog, &checks, &world()).unwrap();
    let wide = messages(&wide_catalog, &wide_checks, &world()).unwrap();

    let size = |found: &[String]| -> Vec<String> {
        found
            .iter()
            .map(|m| m.split(" of ").next().unwrap().to_owned())
            .collect()
    };
    assert_eq!(size(&narrow), size(&wide));
}

#[test]
fn a_language_without_a_block_leaves_the_readers_not_applicable() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let only_rust =
        "  languages:\n    rust:\n      value:\n        type: cel\n        expression: '1'\n";
    let (catalog, checks) = layer(only_rust, READS);

    assert_eq!(
        messages(&catalog, &checks, &world()).unwrap(),
        Vec::<String>::new()
    );
}

#[test]
fn a_language_block_replaces_the_default_without_a_merge() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let both = format!(
        "{VALUE}  languages:\n    go:\n      value:\n        type: cel\n        expression: '42'\n"
    );
    let (catalog, checks) = layer(&both, READS);

    let found = messages(&catalog, &checks, &world()).unwrap();

    assert!(
        found.iter().all(|m| m.starts_with("size 42 of ")),
        "{found:?}"
    );
}

#[test]
fn configuring_only_the_attribute_changes_what_its_readers_find() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (catalog, checks) = layer(VALUE, READS);
    let mut w = world();
    let plain = messages(&catalog, &checks, &w).unwrap();
    w.attributes = Some(json!({ "local/size": { "scale": 10 } }));

    let scaled = messages(&catalog, &checks, &w).unwrap();

    assert_eq!(plain[0], "size 3 of One");
    assert_eq!(scaled[0], "size 30 of One");
}

#[test]
fn an_attribute_that_cannot_be_valued_leaves_the_analysis_incomplete_naming_it() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let broken = "  value:\n    type: cel\n    expression: 'request.file.symbols[99].name'\n";
    let (catalog, checks) = layer(broken, READS);

    let error = messages(&catalog, &checks, &world()).unwrap_err();

    assert!(
        error.contains("local/size") && error.contains("m/a.ucm"),
        "{error}"
    );
}

#[test]
fn an_attribute_over_its_deadline_is_incomplete_naming_attribute_and_file() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (catalog, checks) = layer(VALUE, READS);
    // The deadline is read when an attribute is evaluated.
    unsafe { std::env::set_var("LIGHTHOUSE_ATTRIBUTE_DEADLINE", "0") };
    let error = messages(&catalog, &checks, &world());
    unsafe { std::env::remove_var("LIGHTHOUSE_ATTRIBUTE_DEADLINE") };

    let error = error.unwrap_err();
    assert!(
        error.contains("local/size") && error.contains("m/a.ucm"),
        "{error}"
    );
}

#[test]
fn a_symbol_attribute_is_a_field_of_the_symbol_it_is_read_on() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let symbol = "apiVersion: lighthouse/v1alpha1\nkind: Attribute\nmetadata:\n  name: local/shout\nspec:\n  subject: symbol\n  field: shout\n  description: The name in capitals.\n  value:\n    type: cel\n    expression: 'object.name.upperAscii()'\n";
    let decision = "apiVersion: lighthouse/v1alpha1\nkind: Decision\nmetadata:\n  name: local/probe\nspec:\n  title: Probe\n  context: A probe.\n  scope: { subject: symbol, tests: include }\n  requirement: A probe MUST hold.\n  severity: error\n  check:\n    type: cel\n    select: function\n    where: 'true'\n    message: '{{ object.shout }}'\n  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{ path: a.txt, body: x }]\n      expect: [{ line: 1 }]\n    - name: good\n      language: text\n      kind: valid\n      files: [{ path: a.txt, body: x }]\n";
    let local = Catalog::from_local(
        BTreeMap::from([
            ("s.yaml".to_owned(), symbol.to_owned()),
            ("p.yaml".to_owned(), decision.to_owned()),
        ]),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    let checks = Checks::new(&lighthouse_test_support::composition(), "local", &local).unwrap();
    let catalog = Catalog::overlay(lighthouse_test_support::bundled(), &local).unwrap();

    let found = messages(&catalog, &checks, &world()).unwrap();

    assert_eq!(found, ["ONE", "THREE", "TWO"]);
    let _ = SymbolKind::Function;
}
