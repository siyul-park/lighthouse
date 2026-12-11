//! The fix of a bundled-style pack that fixes by command: examples run it only
//! when the configuration allows commands of other catalogs.

use lighthouse_checks::Checks;
use lighthouse_engine::RuleTester;
use lighthouse_plugin::Registry;
use lighthouse_spec::Catalog;

const DECISION: &str = r#"apiVersion: lighthouse/v1alpha1
kind: Decision
metadata:
  name: demo/shout
spec:
  title: Scratch notes are emptied
  context: A scratch note holds nothing.
  scope: { subject: file }
  requirement: A scratch note MUST be empty.
  severity: error
  check:
    type: cel
    select: file
    where: 'object.path == "a.txt" && object.lines > 0'
    message: not empty
  fix:
    safety: safe
    type: command
    command: ["sh", "-c", ": > \"$1\"", "sh", "{{ request.file.path }}"]
  examples:
    - name: quiet
      language: text
      kind: invalid
      files:
        - path: a.txt
          body: hello
      expect:
        - line: 1
      fixed:
        - path: a.txt
          body: ""
    - name: empty
      language: text
      kind: valid
      files:
        - path: a.txt
          body: ""
"#;

const PACK: &str = "apiVersion: lighthouse/v1alpha1\nkind: Pack\nmetadata:\n  name: demo\nspec:\n  title: Demo\n  intro: x\n  sections:\n    - name: s\n      title: S\n      intro: x\n      decisions: [shout]\n";

fn catalog() -> Catalog {
    let files = [("demo/pack.yaml", PACK), ("demo/s/shout.yaml", DECISION)]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
    Catalog::from_files(files, &lighthouse_test_support::cel()).unwrap()
}

fn registry() -> Registry {
    let mut registry = lighthouse_test_support::registry();
    registry
        .register(
            &Checks::new(&lighthouse_test_support::composition(), "demo", &catalog()).unwrap(),
        )
        .unwrap();
    registry
}

#[test]
fn a_command_runs_in_examples_without_any_trust_step() {
    let catalog = catalog();

    let failures = RuleTester::new(registry, &catalog).check_all();

    assert!(failures.is_empty(), "{failures:?}");
}
