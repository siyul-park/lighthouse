//! How the check and the fix of a rule run on this machine, for this
//! project.

use lighthouse_report::{Aim, CheckBy, FixBy};
use lighthouse_session::Fixing;

use crate::fixture::{UNSANDBOXED, project, project_with, session};

#[test]
fn fixing() {
    let dir = project_with("error", UNSANDBOXED);
    let session = session(dir.path());
    let fixing = Fixing::of(&session).unwrap();
    // The fix of a command rule runs without any trust step.
    let rule = session.catalog.rule("local/short").unwrap();
    let fix = fixing
        .describe(rule, Aim::Rule("local/short"))
        .unwrap()
        .fix
        .unwrap();
    assert!(fix.runs && fix.why.is_none());
}

#[test]
fn fixing_all() {
    let dir = project("error");
    let session = session(dir.path());
    let fixing = Fixing::of(&session).unwrap();
    let all = fixing.all(
        &session.catalog,
        ["local/short", "core/max-lines", "local/none"],
    );
    // A rule that is not in the catalog has no descriptor.
    assert!(all.keys().eq(["core/max-lines", "local/short"]));
    let short = &all["local/short"];
    assert_eq!(short.check.by, CheckBy::Cel);
    assert_eq!(short.fix.as_ref().unwrap().by, FixBy::Command);
}

#[test]
fn fixing_describe() {
    let dir = project_with("error", UNSANDBOXED);
    let session = session(dir.path());
    let fixing = Fixing::of(&session).unwrap();
    let rule = session.catalog.rule("local/short").unwrap();

    let whole = fixing.describe(rule, Aim::Rule("local/short")).unwrap();
    assert_eq!(whole.check.by, CheckBy::Cel);
    assert!(whole.check.runs);
    let fix = whole.fix.unwrap();
    assert!(fix.runs && fix.why.is_none());
    assert!(!whole.brief, "a safe fix that runs needs no brief");

    // The application is aimed at what was asked for.
    let one = fixing
        .describe(rule, Aim::Findings(&["abcdef0123"]))
        .unwrap();
    assert_ne!(one.fix.unwrap().apply, fix.apply);

    // An `unsafe` fix asks for a brief.
    let warned = crate::fixture::session(project_with("warn", UNSANDBOXED).path());
    let fixing = Fixing::of(&warned).unwrap();
    let rule = warned.catalog.rule("local/short").unwrap();
    assert!(
        fixing
            .describe(rule, Aim::Rule("local/short"))
            .unwrap()
            .brief
    );
}

const WITH_MODEL_BLOCK: &str = r#"apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: local/judged
spec:
  title: Judged
  context: One language is judged by a model.
  scope: { subject: file }
  requirement: A note MUST NOT say hello.
  severity: warn
  check:
    type: cel
    select: file
    where: 'object.path.endsWith(".txt")'
    message: m
  languages:
    text:
      check:
        type: model
        prompt: Does it say hello?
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
fn a_rule_with_a_model_block_does_not_run_where_no_classifier_is_bound() {
    let dir = project_with("error", UNSANDBOXED);
    crate::fixture::write(
        dir.path(),
        ".lighthouse/rules/judged.yaml",
        WITH_MODEL_BLOCK,
    );
    let session = session(dir.path());
    let rule = session.catalog.rule("local/judged").unwrap();

    let described = Fixing::of(&session)
        .unwrap()
        .describe(rule, Aim::Rule("local/judged"))
        .unwrap();

    assert_eq!(described.check.by, CheckBy::Cel);
    assert!(!described.check.runs);
}
