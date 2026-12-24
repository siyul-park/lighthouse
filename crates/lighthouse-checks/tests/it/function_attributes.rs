//! The function attribute of a symbol (`symbol.function`) and what the rules built on it read.

use std::collections::{BTreeMap, BTreeSet};

use crate::support::{Subject, World};
use lighthouse_checks::Checks;
use lighthouse_model::ucm::SymbolKind;
use lighthouse_spec::Catalog;
use serde_json::{Value, json};

const CLOSE: &str = "design/vertical-distance";

const EXAMPLES: &str = "  examples:
    - name: bad
      language: text
      kind: invalid
      files: [{ path: a.txt, body: x }]
      expect: [{ line: 1 }]
    - name: good
      language: text
      kind: valid
      files: [{ path: a.txt, body: x }]
";

/// The `(file, line)` of what a cel check `where` reports over `world`, for
/// the subject `select`.
pub(crate) fn flagged(
    world: &World,
    select: &str,
    condition: &str,
    params: &Value,
) -> BTreeSet<(String, u32)> {
    flagged_in(world, select, "", condition, params)
}

/// Like [`flagged`], for a rule whose scope also says `extra`, such as
/// `tests: include`.
pub(crate) fn flagged_in(
    world: &World,
    select: &str,
    extra: &str,
    condition: &str,
    params: &Value,
) -> BTreeSet<(String, u32)> {
    let subject = if select == "module" { "module" } else { "file" };
    let text = format!(
        "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/natives\nspec:\n  title: Natives\n  context: A check.\n  scope: {{ subject: {subject}{extra} }}\n  requirement: A check MUST hold.\n  severity: warn\n  check:\n    type: cel\n    select: {select}\n    where: {}\n    message: \"{{{{ {} }}}}\"\n{EXAMPLES}",
        serde_json::to_string(condition).unwrap(),
        match select {
            "function" => "object.name",
            "module" => "object.path",
            _ => "object.name",
        },
    );
    let catalog = Catalog::from_local(
        BTreeMap::from([("natives.yaml".to_owned(), text)]),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    // The bundled attributes are read by name, as a project's own rules do.
    let catalog = Catalog::overlay(lighthouse_test_support::bundled(), &catalog).unwrap();
    let plugin = Checks::new(&lighthouse_test_support::composition(), "local", &catalog).unwrap();
    world
        .diagnose_with(
            &catalog,
            &Subject {
                plugin: &plugin,
                id: "local",
            },
            "local/natives",
            params.clone(),
        )
        .into_iter()
        .map(|d| (d.file.to_string_lossy().into_owned(), d.span.start.line))
        .collect()
}

fn contiguity(world: &World, params: &Value) -> BTreeSet<(String, u32)> {
    world.check(CLOSE, params.clone()).into_iter().collect()
}

/// A file with the shapes the contiguity examples and tests use, one module
/// per file: foreign methods, a free function, and private methods of another
/// owner between the methods of `A`.
fn crowded() -> World {
    let mut w = World::default();
    let a = w.symbol("m", "A", SymbolKind::Type, "m/a.ucm");
    let b = w.symbol("m", "B", SymbolKind::Type, "m/a.ucm");
    w.member(&a, "One", SymbolKind::Method, "m/a.ucm");
    w.member(&b, "One", SymbolKind::Method, "m/a.ucm");
    w.member(&a, "Two", SymbolKind::Method, "m/a.ucm");
    w.func("m", "Free", "m/a.ucm");
    w.member(&a, "Three", SymbolKind::Method, "m/a.ucm");
    let hidden = w.member(&b, "hidden", SymbolKind::Method, "m/a.ucm");
    w.private(&hidden);
    w.member(&a, "Four", SymbolKind::Method, "m/a.ucm");
    let own = w.member(&a, "own", SymbolKind::Method, "m/a.ucm");
    w.private(&own);
    w.member(&b, "Two", SymbolKind::Method, "m/a.ucm");
    w.member(&a, "Five", SymbolKind::Method, "m/a.ucm");
    let c = w.symbol("n", "C", SymbolKind::Type, "n/c.ucm");
    w.member(&c, "One", SymbolKind::Method, "n/c.ucm");
    w.member(&c, "Two", SymbolKind::Method, "n/c.ucm");
    w
}

#[test]
fn symbol_func_is_the_function_attribute_of_a_function_and_null_of_a_type() {
    let mut w = World::default();
    let ty = w.symbol("m", "Thing", SymbolKind::Type, "m/a.ucm");
    let big = w.func("m", "Big", "m/a.ucm");
    let small = w.func("m", "Small", "m/a.ucm");
    w.summarize(&big, 9, &[]);
    w.summarize(&small, 1, &[]);
    let params = json!({});
    let lines = |condition| -> BTreeSet<u32> {
        flagged(&w, "symbol", condition, &params)
            .into_iter()
            .map(|(_, line)| line)
            .collect()
    };
    assert_eq!(
        lines("object.function != null && object.function.statements > 5"),
        BTreeSet::from([w.line_of(&big)])
    );
    assert_eq!(
        lines("object.function == null"),
        BTreeSet::from([w.line_of(&ty)])
    );
}

#[test]
fn a_must_constructor_builds_what_its_new_form_builds() {
    let mut w = World::default();
    let server = w.symbol("m", "Server", SymbolKind::Type, "m/a.ucm");
    let must = w.func("m", "MustNewServer", "m/a.ucm");
    let lower = w.func("m", "mustNewServer", "m/a.ucm");
    let params = json!({});
    let lines = |condition| -> BTreeSet<u32> {
        flagged(&w, "function", condition, &params)
            .into_iter()
            .map(|(_, line)| line)
            .collect()
    };
    assert_eq!(
        lines("object.constructor.named && object.constructor.type == 'Server'"),
        BTreeSet::from([w.line_of(&must), w.line_of(&lower)])
    );
    assert_eq!(
        lines("object.role == 'constructor'"),
        BTreeSet::from([w.line_of(&must), w.line_of(&lower)])
    );
    let _ = server;
}

#[test]
fn methods_of_an_owner_with_another_declaration_between_them_are_flagged() {
    let w = crowded();

    assert!(!contiguity(&w, &json!({})).is_empty());
}

#[test]
fn adjacent_methods_of_an_owner_are_not_flagged() {
    let mut w = World::default();
    let a = w.symbol("m", "A", SymbolKind::Type, "m/a.ucm");
    let b = w.symbol("m", "B", SymbolKind::Type, "m/a.ucm");
    w.member(&a, "One", SymbolKind::Method, "m/a.ucm");
    w.member(&a, "Two", SymbolKind::Method, "m/a.ucm");
    w.member(&b, "One", SymbolKind::Method, "m/a.ucm");

    assert!(contiguity(&w, &json!({})).is_empty());
}

/// The names of the functions of `world` for which `condition` holds.
pub(crate) fn flagged_names(world: &World, condition: &str) -> Vec<String> {
    let found: Vec<_> = flagged(world, "function", condition, &json!({}))
        .into_iter()
        .collect();
    world.names(&found)
}
