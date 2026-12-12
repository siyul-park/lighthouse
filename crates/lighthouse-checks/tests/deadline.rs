//! The deadline of an attribute, in a test binary of its own: it is read from
//! the environment, which every test of a binary shares. An attribute that
//! outlasts it leaves the analysis incomplete, naming the attribute and the file.

use std::{collections::BTreeMap, fs};

use lighthouse_checks::Checks;
use lighthouse_engine::Engine;
use lighthouse_spec::{Catalog, Config};

const SIZE: &str = "apiVersion: lighthouse/v1alpha1
kind: Attribute
metadata:
  name: local/size
spec:
  subject: file
  field: size
  description: How long a file is.
  value:
    type: cel
    expression: 'request.file.path.size()'
";

const PROBE: &str = r#"apiVersion: lighthouse/v1alpha1
kind: Decision
metadata:
  name: local/probe
spec:
  title: Probe
  context: A probe.
  scope: { subject: file }
  requirement: A file MUST NOT be long.
  severity: error
  check:
    type: cel
    select: file
    where: 'request.file.size > 100'
    message: long
  examples:
    - name: bad
      language: text
      kind: invalid
      files: [{ path: bad.txt, body: hello }]
      expect: [{ line: 1 }]
    - name: good
      language: text
      kind: valid
      files: [{ path: good.txt, body: bye }]
"#;

#[test]
fn an_attribute_over_its_deadline_is_incomplete_naming_attribute_and_file() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
    let layer = Catalog::from_local(
        BTreeMap::from([
            ("size.yaml".to_owned(), SIZE.to_owned()),
            ("probe.yaml".to_owned(), PROBE.to_owned()),
        ]),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    let plugin = Checks::new(&lighthouse_test_support::composition(), "local", &layer).unwrap();
    let mut registry = lighthouse_test_support::registry();
    registry.register(&plugin).unwrap();
    let config = Config::parse_inline(
        "plugins = [\"core\", \"local\"]\n[rules]\n\"local/probe\" = \"error\"\n",
    )
    .unwrap();
    let catalog = Catalog::overlay(lighthouse_test_support::bundled(), &layer).unwrap();
    // The deadline is read when an attribute is evaluated.
    unsafe { std::env::set_var("LIGHTHOUSE_ATTRIBUTE_DEADLINE", "0") };

    let run = Engine::new(registry, config, &catalog, dir.path())
        .unwrap()
        .check(&[], &[])
        .unwrap();

    let reasons: Vec<&str> = run.incomplete.iter().map(|i| i.reason.as_str()).collect();
    assert!(
        reasons
            .iter()
            .any(|r| r.contains("local/size") && r.contains("a.txt")),
        "{reasons:?}"
    );
}
