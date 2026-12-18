//! What `rule test` asserts of a check a model decides: the subjects the
//! check selects, with no model asked, counted for review and never as passed.

use lighthouse_plugin::Registry;
use lighthouse_spec::{Catalog, Files};

const PACK: &str = "apiVersion: lighthouse/v1alpha1\nkind: Pack\nmetadata:\n  name: demo\nspec:\n  title: Demo\n  intro: x\n  sections:\n    - name: s\n      title: S\n      intro: x\n      rules: [x]\n";

/// A rule on files whose `where` is `decided` and whose `abstain` suspects the
/// files named `bad*`, with `examples` written under `examples:`.
fn rule(decided: &str, examples: &str) -> String {
    let mut examples = examples.to_owned();
    // A checked rule shows both a valid and an invalid example.
    if !examples.contains("kind: valid") {
        examples.push_str("    - name: filler-valid\n      language: text\n      kind: valid\n      files:\n        - path: fine.txt\n          body: x\n");
    }
    if !examples.contains("kind: invalid") {
        let path = if decided == "false" {
            "bad.txt"
        } else {
            "worse.txt"
        };
        examples.push_str(&format!("    - name: filler-invalid\n      language: text\n      kind: invalid\n      files:\n        - path: {path}\n          body: x\n      expect:\n        - line: 1\n"));
    }
    format!(
        r#"apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: demo/x
spec:
  title: Files are not bad
  context: A bad file is a problem.
  scope: {{ subject: file }}
  requirement: A file MUST NOT be bad.
  severity: warn
  check:
    type: cel
    select: file
    where: "{decided}"
    abstain: "object.path.startsWith('bad')"
    message: bad file
  examples:
{examples}"#
    )
}

fn files(rule: &str) -> Files {
    [("demo/pack.yaml", PACK), ("demo/s/x.yaml", rule)]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

/// The examples of `rule` run by a tester, with the catalog they come from.
fn tested(rule: &str) -> lighthouse_engine::Tested {
    let files = files(rule);
    let catalog = Catalog::from_files(files.clone(), &lighthouse_test_support::cel()).unwrap();
    let registry = move || -> Registry { lighthouse_test_support::with_packs(files.clone()) };
    crate::support::tester(registry, &catalog).tested(catalog.rule("demo/x").unwrap())
}

/// The review lines of the example `name`.
fn reviewed<'a>(tested: &'a lighthouse_engine::Tested, name: &str) -> Vec<&'a String> {
    let prefix = format!("demo/x {name}:");
    tested
        .review
        .iter()
        .filter(|l| l.starts_with(&prefix))
        .collect()
}

const SUSPECTED: &str = "    - name: suspected\n      language: text\n      kind: invalid\n      files:\n        - path: bad.txt\n          body: x\n      expect:\n        - line: 1\n";
const UNSELECTED: &str = "    - name: unselected\n      language: text\n      kind: invalid\n      files:\n        - path: good.txt\n          body: x\n      expect:\n        - line: 1\n";
const CLEAN: &str = "    - name: clean\n      language: text\n      kind: valid\n      files:\n        - path: good.txt\n          body: x\n";
const PICKED: &str = "    - name: picked\n      language: text\n      kind: valid\n      files:\n        - path: bad.txt\n          body: x\n";

#[test]
fn an_invalid_example_whose_expected_line_is_a_candidate_holds_and_is_counted_for_review() {
    let tested = tested(&rule("false", SUSPECTED));

    assert!(tested.failures.is_empty(), "{:?}", tested.failures);
    let review = reviewed(&tested, "suspected");
    assert_eq!(review.len(), 1, "{:?}", tested.review);
    assert!(review[0].starts_with("demo/x suspected: candidate at line 1;"));
    assert!(
        review[0].contains("bind a model, then `lighthouse rule eval demo/x` grades the verdict")
    );
    assert!(review[0].contains("checks neither conflicts nor the fix"));
}

#[test]
fn an_invalid_example_whose_subject_is_not_selected_fails() {
    let tested = tested(&rule("false", UNSELECTED));

    assert_eq!(
        tested.failures,
        ["demo/x unselected: expected diagnostics at lines [1], got none"]
    );
    assert!(reviewed(&tested, "unselected").is_empty());
}

#[test]
fn a_valid_example_the_selector_leaves_out_is_clean_and_not_for_review() {
    let tested = tested(&rule("false", CLEAN));

    assert!(tested.failures.is_empty(), "{:?}", tested.failures);
    assert!(reviewed(&tested, "clean").is_empty(), "{:?}", tested.review);
}

#[test]
fn a_valid_example_the_selector_picks_is_for_review_not_a_pass_or_a_failure() {
    let tested = tested(&rule("false", PICKED));

    assert!(tested.failures.is_empty(), "{:?}", tested.failures);
    let review = reviewed(&tested, "picked");
    assert_eq!(review.len(), 1, "{:?}", tested.review);
    assert!(review[0].starts_with("demo/x picked: candidate at line 1;"));
}

#[test]
fn a_rule_that_decides_fails_when_its_expected_line_is_only_a_candidate() {
    let tested = tested(&rule("object.path == 'worse.txt'", SUSPECTED));

    assert_eq!(
        tested.failures,
        ["demo/x suspected: expected a finding at line 1, got a candidate"]
    );
}

#[test]
fn a_candidate_left_on_an_invalid_example_is_counted_for_review() {
    let found = "    - name: found\n      language: text\n      kind: invalid\n      files:\n        - path: worse.txt\n          body: x\n        - path: bad.txt\n          body: x\n      expect:\n        - line: 1\n          path: worse.txt\n";
    let tested = tested(&rule("object.path == 'worse.txt'", found));

    assert!(tested.failures.is_empty(), "{:?}", tested.failures);
    assert_eq!(reviewed(&tested, "found").len(), 1, "{:?}", tested.review);
}

#[test]
fn a_candidate_example_leaves_its_declared_conflicts_unverified() {
    let declared = format!("{SUSPECTED}      conflicts:\n        - demo/other\n");
    let tested = tested(&rule("false", &declared));

    // No model failed the subject, so the other rule's finding on it is
    // neither confirmed nor refused: the example is left to review.
    assert!(tested.failures.is_empty(), "{:?}", tested.failures);
    let review = reviewed(&tested, "suspected");
    assert_eq!(review.len(), 1, "{:?}", tested.review);
    assert!(
        review[0].ends_with("; conflicts not verified"),
        "{:?}",
        tested.review
    );
}

/// A rule `demo/y` whose command check exits 3 and reports nothing: it cannot
/// finish, wherever it runs beside another rule's examples.
const BROKEN: &str = r#"apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: demo/y
spec:
  title: Broken
  context: A check that cannot finish.
  scope: { subject: file }
  requirement: A file MUST NOT be broken.
  severity: warn
  check:
    type: command
    command: [sh, -c, "exit 3"]
  examples:
    - name: bad
      language: text
      kind: invalid
      files:
        - path: bad.txt
          body: x
      expect:
        - line: 1
    - name: good
      language: text
      kind: valid
      files:
        - path: good.txt
          body: x
"#;

#[test]
fn a_crossing_that_cannot_finish_does_not_pass_the_example() {
    let pack = PACK.replace("rules: [x]", "rules: [x, y]");
    let files: Files = [
        ("demo/pack.yaml", pack.as_str()),
        ("demo/s/x.yaml", &rule("false", CLEAN)),
        ("demo/s/y.yaml", BROKEN),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect();
    let catalog = Catalog::from_files(files.clone(), &lighthouse_test_support::cel()).unwrap();
    let registry = move || -> Registry { lighthouse_test_support::with_packs(files.clone()) };

    let tested = crate::support::tester(registry, &catalog).tested(catalog.rule("demo/x").unwrap());

    assert!(
        tested
            .failures
            .iter()
            .any(|f| f.contains("analysis incomplete")),
        "{:?}",
        tested.failures
    );
}

/// A `type: model` rule on files, whose `where` selects the files named `bad*`.
fn model_rule(examples: &str) -> String {
    rule("false", examples).replace(
        "    type: cel\n    select: file\n    where: \"false\"\n    abstain: \"object.path.startsWith('bad')\"\n    message: bad file\n",
        "    type: model\n    select: file\n    where: \"object.path.startsWith('bad')\"\n    prompt: Is it a bad file?\n",
    )
}

#[test]
fn a_type_model_rule_is_tested() {
    let rule = model_rule(&format!("{SUSPECTED}{UNSELECTED}"));
    let files = files(&rule);
    let catalog = Catalog::from_files(files.clone(), &lighthouse_test_support::cel()).unwrap();
    let registry = move || -> Registry { lighthouse_test_support::with_packs(files.clone()) };

    let failures = crate::support::tester(registry, &catalog).check_all();

    assert_eq!(
        failures,
        ["demo/x unselected: expected diagnostics at lines [1], got none"]
    );
}
