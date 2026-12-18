//! What `rule test` and `check` say of a check whose verdict a model gives,
//! when no model is asked: counted and named, never passed.

use predicates::prelude::*;

use crate::checks::{lighthouse, project, rule};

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
