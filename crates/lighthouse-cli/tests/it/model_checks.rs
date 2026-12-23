//! What `rule test` and `check` say of a check whose verdict a model gives,
//! when no model is asked: counted and named, never passed.

use crate::support::{lighthouse, write};
use predicates::prelude::*;

use crate::checks::{project, rule};

/// A check that decides nothing and suspects the files named `bad*`.
const SUSPECTS: &str = "  check:\n    type: cel\n    select: file\n    where: 'false'\n    abstain: \"object.path.startsWith('bad')\"\n    message: m\n";

#[test]
fn rule_test_counts_what_a_model_would_judge_for_review() {
    let dir = project(&rule(SUSPECTS));

    lighthouse(dir.path())
        .args(["rule", "test", "local/probe"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "REVIEW [cel] local/probe bad: candidate at line 1;",
        ))
        .stdout(predicate::str::contains(", 0 skipped, 1 review,"));
}

#[test]
fn rule_test_reports_review_as_a_list_in_json() {
    let dir = project(&rule(SUSPECTS));

    let ran = lighthouse(dir.path())
        .args(["rule", "test", "local/probe", "--format", "json"])
        .assert()
        .success();
    let out: serde_json::Value = serde_json::from_slice(&ran.get_output().stdout).unwrap();

    assert_eq!(out["review"].as_array().map(Vec::len), Some(1), "{out}");
}

#[test]
fn check_without_a_bound_model_says_which_rules_were_left_to_review() {
    let dir = project(&rule(SUSPECTS));

    lighthouse(dir.path())
        .args(["check", "--format", "json"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "no model is bound: the model check of 1 rule(s) did not run, their subjects are left to review (local/probe)",
        ));
}

#[test]
fn check_with_no_models_says_the_models_are_off() {
    let dir = project(&rule(SUSPECTS));

    lighthouse(dir.path())
        .args(["check", "--no-models", "--format", "json"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "models are off: the model check of 1 rule(s) did not run",
        ));
}

#[test]
fn rule_create_lists_the_examples_left_to_review_and_still_writes() {
    let dir = project(&rule(SUSPECTS));
    write(
        dir.path(),
        "other.yaml",
        rule(SUSPECTS).replace("local/probe", "local/other"),
    );

    lighthouse(dir.path())
        .args(["rule", "create", "other.yaml"])
        .assert()
        .success()
        .stdout(predicate::str::contains("created local/other"))
        .stdout(predicate::str::contains("review: [cel] local/other bad:"));

    assert!(dir.path().join(".lighthouse/rules/other.yaml").is_file());
}

#[test]
fn spec_validate_examples_reports_the_review_and_exits_as_before() {
    let with_uid = rule(SUSPECTS).replace(
        "name: local/probe\n",
        "name: local/probe\n  uid: 5b2d8e41-7c3a-4f19-8a60-1d9e3c4b5a72\n",
    );
    let dir = project(&with_uid);

    lighthouse(dir.path())
        .args(["spec", "validate", "--examples"])
        .assert()
        .success()
        .stdout(predicate::str::contains("review: [cel] local/probe bad:"))
        .stdout(predicate::str::contains(
            "0 problem(s), 1 example(s) for review",
        ));
}
