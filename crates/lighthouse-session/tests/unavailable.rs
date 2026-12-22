//! A sandbox that cannot be had, in a test binary of its own: the simulation
//! is process-wide.

use lighthouse_process::{Simulation, simulate_unavailable};
use lighthouse_report::{Aim, CheckBy};
use lighthouse_session::environment::User;
use lighthouse_session::{Fixing, Session};

const RULE: &str = r#"apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: local/mixed
spec:
  title: Mixed
  context: One language is checked by a program.
  scope: { subject: file }
  requirement: A note MUST NOT say hello.
  severity: error
  check:
    type: cel
    select: file
    where: 'object.path.endsWith(".txt")'
    message: m
  languages:
    text:
      check:
        type: command
        command: [sh, -c, 'exit 0']
  examples:
    - name: bad
      language: text
      kind: invalid
      files: [{ path: a.txt, body: hello }]
      expect: [{ line: 1 }]
    - name: good
      language: text
      kind: valid
      files: [{ path: a.txt, body: bye }]
"#;

#[test]
fn a_rule_with_a_program_in_any_block_does_not_run_where_programs_cannot() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("lighthouse.toml"),
        lighthouse_test_support::project("plugins = []\n[rules]\n\"local/mixed\" = \"error\"\n"),
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join(".lighthouse/rules")).unwrap();
    std::fs::write(dir.path().join(".lighthouse/rules/mixed.yaml"), RULE).unwrap();
    let _gone: Simulation = simulate_unavailable("no backend here");
    let session = Session::load_in(dir.path(), None, &User::default()).unwrap();
    let rule = session.catalog.rule("local/mixed").unwrap();

    let described = Fixing::of(&session)
        .unwrap()
        .describe(rule, Aim::Rule("local/mixed"))
        .unwrap();

    assert_eq!(described.check.by, CheckBy::Cel);
    assert!(!described.check.runs);
}
