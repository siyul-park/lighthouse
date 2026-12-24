//! The CEL of a rule file, as `core/authoring` injects it: which variables of a
//! rule are read.

use crate::support::{json, lighthouse, project};

/// A rule whose checks are its languages' own, and whose one fix, which reads
/// `limit`, serves all of them but `python`, which has a fix of its own.
const RULE: &str = r#"apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: local/probe
spec:
  fix:
    safety: safe
    type: cel
    edits: "variables.limit > 0 ? [] : []"
  languages:
    go:
      check:
        type: cel
        variables:
          - name: limit
            expression: "1"
          - name: spare
            expression: "1"
        where: "true"
    rust:
      check:
        type: cel
        variables:
          - name: limit
            expression: "2"
        where: "true"
    python:
      check:
        type: cel
        variables:
          - name: limit
            expression: "3"
        where: "true"
      fix:
        safety: safe
        type: cel
        edits: "[]"
"#;

#[test]
fn a_variable_only_the_fix_of_every_language_reads_is_used() {
    let config = format!(
        "plugins = [{}, {}]\nextends = [\"design/recommended\", \"core/authoring\"]\n",
        lighthouse_test_support::entry(&lighthouse_test_support::lang_yaml()),
        lighthouse_test_support::entry(&lighthouse_test_support::lang_toml()),
    );
    let dir = project(&config, &[("rules/probe.yaml", RULE)]);

    let out = lighthouse(dir.path())
        .args(["check", "--no-store", "--no-models"])
        .args(["--rule", "design/no-unused-symbol"])
        .args(["--format", "json", "--detail", "full"])
        .output()
        .unwrap();

    let found = json(&out);
    let lines: Vec<_> = found["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| finding["location"]["line"].clone())
        .collect();
    assert_eq!(lines, [17, 31], "{found}");
}
