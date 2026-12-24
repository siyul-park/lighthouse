//! A YAML alias under an injection: a region of its own on the text of its
//! anchor.

use crate::support::{json, lighthouse, project, write};
use serde_json::Value;

/// What the check of a YAML file of two anchors and their aliases says, when
/// an injection selects `members` of it as Go.
fn checked(members: &str) -> Value {
    let code = "plain: &plain \"package p; func Plain() {}\"\nagain: *plain\nblock: &block |\n  package q\n\n  func Block() {}\nmore: *block\n";
    checked_of(code, members)
}

/// What the check of the YAML file `code` says, when an injection selects
/// `members` of it as Go.
fn checked_of(code: &str, members: &str) -> Value {
    let config = format!(
        "plugins = [{}, {}]\nextends = [\"design/recommended\"]\ninjections = [{{ id = \"code\", files = [\"*.yaml\"], select = \"$.documents[0][{members}]\", language = \"go\" }}]\n",
        lighthouse_test_support::entry(&lighthouse_test_support::lang_go()),
        lighthouse_test_support::entry(&lighthouse_test_support::lang_yaml()),
    );
    let dir = project(&config, &[("code.yaml", code)]);
    write(&dir, "go.mod", "module example.com/demo\n\ngo 1.26\n");
    let out = lighthouse(dir.path())
        .args(["check", "--no-store", "--rule", "design/exported-doc"])
        .args(["--format", "json", "--detail", "full"])
        .output()
        .unwrap();
    json(&out)
}

/// The lines of the findings of `found`, none of which is incomplete.
fn lines(found: &Value) -> Vec<Value> {
    assert!(
        found["incomplete"].as_array().is_none_or(Vec::is_empty),
        "{found}"
    );
    found["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| finding["location"]["line"].clone())
        .collect()
}

#[test]
fn an_alias_beside_its_anchor_reports_its_finding_once() {
    assert_eq!(lines(&checked("'plain','again','block','more'")), [1, 6]);
}

#[test]
fn an_alias_selected_without_its_anchor_is_checked_where_the_text_is() {
    assert_eq!(lines(&checked("'again','more'")), [1, 6]);
}

#[test]
fn a_block_scalar_that_begins_with_a_blank_line_is_checked() {
    let found = checked_of("block: |\n\n  package q\n\n  func Block() {}\n", "'block'");

    assert!(
        found["incomplete"].as_array().is_none_or(Vec::is_empty),
        "{found}"
    );
    assert_eq!(found["findings"][0]["location"]["line"], 5, "{found}");
}

/// The lines of the variables nothing reads, in a file whose `check` block
/// anchors a condition and whose `value` block, with a variable of its own, is
/// `value`.
fn unread(value: &str) -> Vec<Value> {
    let identity = "identity = { kind = \"$.documents[0].kind\" }";
    let config = format!(
        "plugins = [{}]\nextends = [\"design/recommended\"]\ninjections = [\n  {{ id = \"variables\", files = [\"*.yaml\"], select = \"$.documents[0].*.variables[*]\", language = \"cel\", context = {{ {identity}, variable = {{ value = \"$.expression\", name = \"$.name\" }} }} }},\n  {{ id = \"expressions\", files = [\"*.yaml\"], select = \"$.documents[0].*.expression\", language = \"cel\", context = {{ declared = true, {identity} }} }},\n]\n",
        lighthouse_test_support::entry(&lighthouse_test_support::lang_yaml()),
    );
    let block = |name: &str, expression: &str| {
        format!(
            "{name}:\n  variables:\n    - name: limit\n      expression: \"2\"\n  expression: {expression}\n"
        )
    };
    let code = format!(
        "kind: Demo\n{}{}",
        block("check", "&condition \"variables.limit > 1\""),
        block("value", value),
    );
    let dir = project(&config, &[("code.yaml", &code)]);
    let out = lighthouse(dir.path())
        .args(["check", "--no-store", "--no-models"])
        .args(["--rule", "design/no-unused-symbol"])
        .args(["--format", "json", "--detail", "full"])
        .output()
        .unwrap();
    lines(&json(&out))
}

#[test]
fn an_alias_is_checked_with_the_bindings_of_its_own_block() {
    assert_eq!(unread("\"true\""), [9]);
    assert_eq!(unread("*condition"), [0; 0]);
}

#[test]
fn a_fix_in_the_text_of_an_anchor_and_its_alias_applies_once() {
    let config = format!(
        "plugins = [{}, {}]\nextends = [\"design/recommended\"]\ninjections = [{{ id = \"code\", files = [\"*.yaml\"], select = \"$.documents[0].*\", language = \"go\" }}]\n",
        lighthouse_test_support::entry(&lighthouse_test_support::lang_go()),
        lighthouse_test_support::entry(&lighthouse_test_support::lang_yaml()),
    );
    let code = |gap: &str| {
        format!(
            "code: &code |\n  package p\n\n  // F returns one.\n{gap}  func F() int {{\n  \treturn 1\n  }}\nagain: *code\n"
        )
    };
    let dir = project(&config, &[("code.yaml", &code("\n"))]);
    write(&dir, "go.mod", "module example.com/demo\n\ngo 1.26\n");

    let out = lighthouse(dir.path())
        .args([
            "check",
            "--no-store",
            "--no-models",
            "--fix",
            "--unsafe-fixes",
        ])
        .args(["--rule", "design/no-detached-comment"])
        .output()
        .unwrap();

    assert!(out.status.success(), "{out:?}");
    let fixed = std::fs::read_to_string(dir.path().join("code.yaml")).unwrap();
    assert_eq!(fixed, code(""));
}
