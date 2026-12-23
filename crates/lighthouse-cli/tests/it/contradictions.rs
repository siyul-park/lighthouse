//! `rule test` and `spec validate` find the contradictions among the
//! rules they load, through the same search a run makes.

use crate::support::{lighthouse, write};
use lighthouse_test_support::entry;

use predicates::prelude::*;
use tempfile::TempDir;

pub(crate) const TYPES_FIRST: &str = "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/types-first\nspec:\n  title: Types come first\n  context: Readers meet one kind of declaration before the other.\n  scope:\n    subject: symbol\n  requirement: A type MUST be declared above the functions of its file.\n  severity: warn\n  check:\n    type: cel\n    select: symbol\n    where: \"object.kind == 'function' && request.file.symbols.exists(t, t.kind == 'type' && t.pos > object.pos)\"\n    message: \"declared out of order\"\n    identity:\n      subject: object.id\n  fix:\n    type: cel\n    safety: unsafe\n    edits: \"[move(object, after(request.file.symbols.filter(t, t.kind == 'type')[0]))]\"\n  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{ path: a.txt, body: x }]\n      fixed: [{ path: a.txt, body: y }]\n      expect: [{ line: 1 }]\n    - name: good\n      language: text\n      kind: valid\n      files: [{ path: a.txt, body: x }]\n";
pub(crate) const FUNCTIONS_FIRST: &str = "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/functions-first\nspec:\n  title: Functions come first\n  context: Readers meet one kind of declaration before the other.\n  scope:\n    subject: symbol\n  requirement: A function MUST be declared above the types of its file.\n  severity: warn\n  check:\n    type: cel\n    select: symbol\n    where: \"object.kind == 'type' && request.file.symbols.exists(f, f.kind == 'function' && f.pos > object.pos)\"\n    message: \"declared out of order\"\n    identity:\n      subject: object.id\n  fix:\n    type: cel\n    safety: unsafe\n    edits: \"[move(object, after(request.file.symbols.filter(f, f.kind == 'function')[0]))]\"\n  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{ path: a.txt, body: x }]\n      fixed: [{ path: a.txt, body: y }]\n      expect: [{ line: 1 }]\n    - name: good\n      language: text\n      kind: valid\n      files: [{ path: a.txt, body: x }]\n";
const KINDS_FIRST: &str = "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/kinds-first\nspec:\n  title: One kind comes first\n  context: Readers meet one kind of declaration before the other.\n  scope:\n    subject: symbol\n  requirement: The `first` kind of declaration MUST be declared above the other.\n  severity: warn\n  params:\n    properties:\n      first:\n        type: string\n        enum: [type, function]\n        default: type\n        description: The kind of declaration that comes first.\n    additionalProperties: false\n  check:\n    type: cel\n    select: symbol\n    where: \"object.kind != params.first && (object.kind == 'type' || object.kind == 'function') && request.file.symbols.exists(f, f.kind == params.first && f.pos > object.pos)\"\n    message: \"declared out of order\"\n    identity:\n      subject: object.id\n  fix:\n    type: cel\n    safety: unsafe\n    edits: \"[move(object, after(request.file.symbols.filter(f, f.kind == params.first)[0]))]\"\n  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{ path: a.txt, body: x }]\n      fixed: [{ path: a.txt, body: y }]\n      expect: [{ line: 1 }]\n    - name: good\n      language: text\n      kind: valid\n      files: [{ path: a.txt, body: x }]\n";

/// A Go project with the local rules given, and the Go plugin built from
/// source; `None` when no Go toolchain is available.
pub(crate) fn project(rules: &[(&str, &str)]) -> Option<TempDir> {
    let config = format!(
        "plugins = [{}]\n",
        entry(&lighthouse_test_support::lang_go()?)
    );
    let dir = crate::support::project(
        &config,
        &[
            ("go.mod", "module example.com/app\n"),
            ("api.go", "package app\n\n// Open opens.\nfunc Open() {}\n"),
        ],
    );
    for (name, text) in rules {
        write(&dir, format!(".lighthouse/rules/{name}.yaml"), text);
    }
    Some(dir)
}

#[test]
fn rule_test_fails_on_rules_that_no_order_satisfies() {
    let Some(dir) = project(&[
        ("types-first", TYPES_FIRST),
        ("functions-first", FUNCTIONS_FIRST),
    ]) else {
        return;
    };

    lighthouse(dir.path())
        .args(["rule", "test", "local/types-first"])
        .assert()
        .failure()
        .stdout(predicate::str::contains(
            "contradiction in go: on code shaped like a public type A, a public function B, no order satisfies local/functions-first, local/types-first",
        ));
}

#[test]
fn rule_test_says_what_its_search_could_not_do_in_full() {
    let Some(dir) = project(&[("types-first", TYPES_FIRST)]) else {
        return;
    };

    lighthouse(dir.path())
        .args(["rule", "test", "local/types-first"])
        .assert()
        .stdout(predicate::str::contains(
            "the search for contradictions is incomplete: ",
        ))
        .stdout(predicate::str::contains("go: `"));
}

#[test]
fn spec_validate_reports_a_contradiction_the_params_of_a_project_make() {
    let Some(dir) = project(&[("types-first", TYPES_FIRST), ("kinds-first", KINDS_FIRST)]) else {
        return;
    };
    let plugin = lighthouse_test_support::lang_go().unwrap();
    let preset = |options: &str| {
        format!(
            "apiVersion: lighthouse/v1alpha1\nkind: Project\nmetadata:\n  name: demo\nspec:\n  plugins: [{{ id: lang-go, path: {:?} }}]\n  rules:\n    local/types-first: warn\n    local/kinds-first:\n      level: warn\n      params: {{ first: {options} }}\n",
            plugin.to_str().unwrap()
        )
    };
    write(dir.path(), "compatible.yaml", preset("type"));
    write(dir.path(), "contradicting.yaml", preset("function"));

    lighthouse(dir.path())
        .args(["spec", "validate", "compatible.yaml"])
        .assert()
        .success();
    lighthouse(dir.path())
        .args(["spec", "validate", "contradicting.yaml"])
        .assert()
        .failure()
        .stdout(predicate::str::contains(
            "contradicting.yaml: go: on code shaped like a public type A, a public function B, no order satisfies local/kinds-first, local/types-first",
        ));
}
