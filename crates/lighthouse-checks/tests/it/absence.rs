//! An attribute a language has not is absent on the subjects of that language,
//! and what reads it there is not applicable to them: no finding, no failure.

use std::collections::BTreeMap;

use lighthouse_checks::Checks;
use lighthouse_spec::Catalog;
use serde_json::json;

use crate::support::{Subject, World};

/// A world of one function in a file of each of two languages.
fn world() -> World {
    let mut w = World::default();
    w.func("m", "InGo", "m/a.ucm");
    w.func("p", "InPython", "p/a.pyu");
    w
}

/// The rule `local/probe` over functions, with `where`.
fn probe(condition: &str) -> (Catalog, Checks) {
    let rule = format!(
        "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/probe\nspec:\n  title: Probe\n  context: A probe.\n  scope: {{ subject: symbol, tests: include }}\n  requirement: A probe MUST hold.\n  severity: error\n  check:\n    type: cel\n    select: function\n    where: '{condition}'\n    message: '{{{{ object.name }}}}'\n  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{{ path: a.txt, body: x }}]\n      expect: [{{ line: 1 }}]\n    - name: good\n      language: text\n      kind: valid\n      files: [{{ path: a.txt, body: x }}]\n"
    );
    let local = Catalog::from_local(
        BTreeMap::from([("probe.yaml".to_owned(), rule)]),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    let checks = Checks::new(&lighthouse_test_support::composition(), "local", &local).unwrap();
    let catalog = Catalog::overlay(lighthouse_test_support::bundled(), &local).unwrap();
    (catalog, checks)
}

fn found(condition: &str) -> lighthouse_engine::Run {
    let (catalog, checks) = probe(condition);
    let subject = Subject {
        plugin: &checks,
        id: "local",
    };
    world().run_with_notices(&catalog, &[(&subject, "local/probe")], json!({}))
}

fn names(run: &lighthouse_engine::Run) -> Vec<String> {
    let mut names: Vec<String> = run.diagnostics.iter().map(|d| d.message.clone()).collect();
    names.sort();
    names
}

#[test]
fn a_rule_reading_a_native_a_language_has_not_is_not_applicable_to_its_subjects() {
    let run = found("size(request.file.blocks) == 0");

    assert_eq!(names(&run), ["InGo"]);
    assert!(run.incomplete.is_empty(), "{:?}", run.incomplete);
    assert_eq!(
        run.notices.iter().collect::<Vec<_>>(),
        ["local/probe: not applicable to python subjects, which have no `blocks`"],
    );
}

#[test]
fn a_read_guarded_by_has_evaluates_in_every_language() {
    let run = found("!has(request.file.blocks) || size(request.file.blocks) == 0");

    assert_eq!(names(&run), ["InGo", "InPython"]);
    assert!(run.notices.is_empty(), "{:?}", run.notices);
}

#[test]
fn an_error_that_is_no_absence_is_still_incomplete() {
    let run = found("request.file.lines / 0 > 0");

    assert!(run.diagnostics.is_empty());
    assert!(!run.incomplete.is_empty());
}
