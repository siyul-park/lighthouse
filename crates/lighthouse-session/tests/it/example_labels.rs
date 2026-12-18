//! What `rule eval` reads from the examples of a rule: the matcher of
//! `rule test`, so a line a candidate meets is left to review, a line a
//! finding meets is a fail, a line is met once, and a candidate check is
//! read by its own id.

use std::path::Path;

use lighthouse_session::model::{EvalRequest, Labelling};

use crate::fixture::{in_dir, isolate, write};

const RULE: &str = "local/naming-ban";

/// A file-scoped ban of `bad_one.txt` whose `abstain` suspects `maybe*`
/// files; `examples` are the invalid examples it shows.
fn rule(id: &str, uid: &str, examples: &str) -> String {
    format!(
        r#"apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: {id}
  uid: {uid}
spec:
  title: Ban
  context: A file named like a ban word is a violation.
  scope: {{ subject: file }}
  requirement: A file MUST NOT be named like a ban word.
  severity: warn
  check:
    type: cel
    select: file
    where: object.path == "bad_one.txt"
    abstain: object.path.startsWith("maybe")
    message: "{{{{ object.path }}}} is banned"
  examples:
    - name: fine
      language: text
      kind: valid
      files: [{{ path: fine.txt, body: "x\n" }}]
{examples}"#
    )
}

/// An invalid example of one file, expecting `lines`.
fn invalid(name: &str, file: &str, lines: &[u32]) -> String {
    let expect: Vec<String> = lines.iter().map(|l| format!("{{ line: {l} }}")).collect();
    format!(
        "    - name: {name}\n      language: text\n      kind: invalid\n      files: [{{ path: {file}, body: \"x\\n\" }}]\n      expect: [{}]\n",
        expect.join(", ")
    )
}

/// A project with no model bound and the rule showing `examples`.
fn project(examples: &str) -> tempfile::TempDir {
    isolate();
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project("[rules]\n\"local/naming-ban\" = \"warn\"\n"),
    );
    write(
        dir.path(),
        ".lighthouse/rules/ban.yaml",
        &rule(RULE, "7d1c2a40-8b3e-4f6a-a2d5-9e0f1b2c3d4e", examples),
    );
    dir
}

fn eval(dir: &Path, candidate: Option<&Path>) -> lighthouse_ml::eval::EvalReport {
    let request = EvalRequest {
        rule: RULE.to_owned(),
        labelling: Labelling::default(),
        candidate: candidate.map(Path::to_path_buf),
        model: None,
        audit: None,
    };
    in_dir(dir, || lighthouse_session::model::eval(&request)).unwrap()
}

fn rate(rate: Option<lighthouse_ml::metrics::Rate>) -> (usize, usize) {
    let rate = rate.expect("a rate");
    (rate.hits, rate.of)
}

#[test]
fn example_labels_mark_a_candidate_line_review_and_a_finding_fail() {
    let dir = project(&format!(
        "{}{}",
        invalid("found", "bad_one.txt", &[1]),
        invalid("suspected", "maybe_one.txt", &[1])
    ));

    let report = eval(dir.path(), None);

    // The finding is a fail and the candidate is left to review: a miss for
    // recall, and not decided for coverage.
    assert_eq!(report.labelled, 2);
    assert_eq!(rate(report.current.metrics.recall), (1, 2));
    assert_eq!(rate(report.current.metrics.coverage), (1, 2));
}

#[test]
fn example_labels_meet_a_line_once() {
    let dir = project(&invalid("twice", "bad_one.txt", &[1, 1]));

    let report = eval(dir.path(), None);

    // One finding meets one line; the second is met by nothing.
    assert_eq!(report.labelled, 2);
    assert_eq!(rate(report.current.metrics.recall), (1, 2));
}

#[test]
fn example_labels_of_a_candidate_are_read_by_its_own_id() {
    let shown = invalid("found", "bad_one.txt", &[1]);
    let dir = project(&shown);
    let candidate = rule(
        "local/naming-ban-v2",
        "2b8e5c1a-3d4f-4a6b-9c7d-0e1f2a3b4c5d",
        &shown,
    );
    write(dir.path(), "candidate.yaml", &candidate);

    let report = eval(dir.path(), Some(&dir.path().join("candidate.yaml")));

    // The candidate's finding is read by its id, not by the rule's.
    assert_eq!(rate(report.current.metrics.recall), (1, 1));
    let side = report.candidate.expect("a candidate side");
    assert_eq!(side.check, "local/naming-ban-v2");
    assert_eq!(rate(side.metrics.recall), (1, 1));
}

/// A rule whose `where` is `where_`, with the `ban` param (default
/// `bad_one.txt`), and the examples it shows.
fn selecting(where_: &str, examples: &str) -> String {
    rule("local/naming-ban", "7d1c2a40-8b3e-4f6a-a2d5-9e0f1b2c3d4e", examples).replace(
        "    where: object.path == \"bad_one.txt\"\n",
        &format!("    where: {where_}\n"),
    ).replace(
        "  severity: warn\n",
        "  severity: warn\n  params:\n    properties:\n      ban:\n        type: string\n        default: bad_one.txt\n        description: The banned file.\n    additionalProperties: false\n",
    )
}

fn project_of(toml: &str, rule: &str) -> tempfile::TempDir {
    isolate();
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project(toml),
    );
    write(dir.path(), ".lighthouse/rules/ban.yaml", rule);
    dir
}

#[test]
fn example_labels_run_with_the_params_the_example_sets() {
    let own = "    - name: other\n      language: text\n      kind: invalid\n      params: { ban: other.txt }\n      files: [{ path: other.txt, body: \"x\\n\" }]\n      expect: [{ line: 1 }]\n";
    let dir = project_of(
        "[rules]\n\"local/naming-ban\" = \"warn\"\n",
        &selecting("object.path == params.ban", own),
    );

    let report = eval(dir.path(), None);

    assert_eq!(rate(report.current.metrics.recall), (1, 1));
}

#[test]
fn example_labels_run_with_the_version_files_of_the_project() {
    let own = "    - name: versioned\n      language: text\n      kind: invalid\n      files: [{ path: a.txt, body: \"x\\n\" }]\n      expect: [{ line: 1 }]\n";
    let dir = project_of(
        "versionFiles = [\".nvmrc\"]\n[rules]\n\"local/naming-ban\" = \"warn\"\n",
        &selecting("object.path == '.nvmrc'", own),
    );
    write(dir.path(), ".nvmrc", "22\n");

    let report = eval(dir.path(), None);

    assert_eq!(rate(report.current.metrics.recall), (1, 1));
}

#[test]
fn example_labels_keep_the_params_of_the_example_over_a_project_override() {
    let own = "    - name: other\n      language: text\n      kind: invalid\n      params: { ban: other.txt }\n      files: [{ path: other.txt, body: \"x\\n\" }]\n      expect: [{ line: 1 }]\n";
    let dir = project_of(
        "[rules]\n\"local/naming-ban\" = \"warn\"\n[[overrides]]\nfiles = [\"*.txt\"]\nrules = { \"local/naming-ban\" = { level = \"warn\", params = { ban = \"bad_one.txt\" } } }\n",
        &selecting("object.path == params.ban", own),
    );

    let report = eval(dir.path(), None);

    assert_eq!(rate(report.current.metrics.recall), (1, 1));
}

#[test]
fn example_labels_of_a_line_in_a_file_are_keyed_by_the_file() {
    let own = "    - name: pair\n      language: text\n      kind: invalid\n      files: [{ path: bad_one.txt, body: \"x\\n\" }, { path: maybe.txt, body: \"x\\n\" }]\n      expect: [{ line: 1, path: bad_one.txt }, { line: 1, path: maybe.txt }]\n";
    let dir = project(own);

    let report = eval(dir.path(), None);

    // Both lines are line 1, each in its own file: two labels, not one.
    assert_eq!(report.labelled, 2);
    assert_eq!(rate(report.current.metrics.recall), (1, 2));
}
