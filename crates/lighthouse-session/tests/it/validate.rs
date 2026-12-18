//! Validating spec documents, and the examples of the rules among them.

use crate::fixture::{UNSANDBOXED, project_with, read, session, write};

#[test]
fn validate_paths() {
    let dir = project_with("error", UNSANDBOXED);
    let session = session(dir.path());
    let rules = dir.path().join(".lighthouse/rules");

    let valid =
        lighthouse_session::validate_paths(&session, std::slice::from_ref(&rules), true).unwrap();
    assert_eq!((valid.files, valid.documents), (1, 1));
    assert!(valid.problems.is_empty(), "{:?}", valid.problems);

    // A check that disagrees with its examples is reported with the example.
    let text = read(dir.path(), ".lighthouse/rules/short.yaml");
    write(
        dir.path(),
        ".lighthouse/rules/short.yaml",
        &text.replace("object.lines > 2", "object.lines > 5"),
    );
    let session = crate::fixture::session(dir.path());
    let by_example =
        lighthouse_session::validate_paths(&session, std::slice::from_ref(&rules), true).unwrap();
    assert!(!by_example.problems.is_empty());
    let without =
        lighthouse_session::validate_paths(&session, std::slice::from_ref(&rules), false).unwrap();
    assert!(without.problems.is_empty(), "{:?}", without.problems);

    // A document that lacks a field, and a path nothing holds.
    write(
        dir.path(),
        ".lighthouse/rules/broken.yaml",
        "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/broken\nspec:\n  title: Broken\n",
    );
    let broken = lighthouse_session::validate_paths(&session, &[rules], false).unwrap();
    assert!(
        broken
            .problems
            .iter()
            .any(|p| p.message.starts_with("broken.yaml: missing field")),
        "{:?}",
        broken.problems
    );
    let missing = lighthouse_session::validate_paths(&session, &[dir.path().join("none")], false);
    assert!(missing.err().unwrap().to_string().contains("no such file"));
}

#[test]
fn validate_paths_with_examples_lists_the_examples_left_to_review() {
    let dir = project_with("error", UNSANDBOXED);
    write(
        dir.path(),
        ".lighthouse/rules/suspect.yaml",
        "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/suspect\n  uid: 3f1c9a52-6d7e-4b8a-9c10-2e4f5a6b7c8d\nspec:\n  title: Suspect\n  context: A suspect file is for a model.\n  scope: { subject: file }\n  requirement: A file MUST NOT be suspect.\n  severity: warn\n  check:\n    type: cel\n    select: file\n    where: 'false'\n    abstain: object.path.startsWith('bad')\n    message: m\n  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{ path: bad.txt, body: x }]\n      expect: [{ line: 1 }]\n    - name: good\n      language: text\n      kind: valid\n      files: [{ path: good.txt, body: x }]\n",
    );
    let session = session(dir.path());
    let rules = dir.path().join(".lighthouse/rules");

    let with =
        lighthouse_session::validate_paths(&session, std::slice::from_ref(&rules), true).unwrap();
    let without = lighthouse_session::validate_paths(&session, &[rules], false).unwrap();

    assert!(with.problems.is_empty(), "{:?}", with.problems);
    assert_eq!(with.review.len(), 1, "{:?}", with.review);
    assert!(
        with.review[0].contains("local/suspect bad:"),
        "{:?}",
        with.review
    );
    assert!(without.review.is_empty());
}

#[test]
fn validate_paths_tests_the_examples_of_a_model_rule() {
    let dir = project_with("error", UNSANDBOXED);
    write(
        dir.path(),
        ".lighthouse/rules/bad.yaml",
        "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/bad-file\n  uid: 5a1c9a52-6d7e-4b8a-9c10-2e4f5a6b7c8d\nspec:\n  title: Bad file\n  context: A bad file is for a model.\n  scope: { subject: file }\n  requirement: A file MUST NOT be bad.\n  severity: warn\n  check:\n    type: model\n    select: file\n    where: object.path.startsWith('bad')\n    prompt: Is it bad?\n  examples:\n    - name: unselected\n      language: text\n      kind: invalid\n      files: [{ path: good.txt, body: x }]\n      expect: [{ line: 1 }]\n    - name: fine\n      language: text\n      kind: valid\n      files: [{ path: good.txt, body: x }]\n",
    );
    let session = session(dir.path());
    let rules = dir.path().join(".lighthouse/rules");

    let with = lighthouse_session::validate_paths(&session, &[rules], true).unwrap();

    assert_eq!(with.problems.len(), 1, "{:?}", with.problems);
    assert!(
        with.problems[0]
            .message
            .contains("local/bad-file unselected")
    );
}
