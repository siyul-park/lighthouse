//! An attribute a language has not is absent on the subjects of that language,
//! and what reads it there is not applicable to them: no finding, no failure.

use std::collections::BTreeMap;

use lighthouse_checks::Checks;
use lighthouse_spec::Catalog;
use serde_json::json;

use crate::support::{Subject, World};

/// A world with a function in a file of Go and two in a file of another
/// language.
fn world() -> World {
    let mut w = World::default();
    w.func("m", "InGo", "m/a.ucm");
    w.func("p", "InPython", "p/a.pyu");
    w.func("p", "Other", "p/a.pyu");
    w
}

/// The rule `local/probe` over functions: the lines of its check after
/// `select`.
fn probe(check: &str) -> (Catalog, Checks) {
    let rule = format!(
        "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/probe\nspec:\n  title: Probe\n  context: A probe.\n  scope: {{ subject: symbol, tests: include }}\n  requirement: A probe MUST hold.\n  severity: error\n  check:\n    type: cel\n    select: function\n{check}  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{{ path: a.txt, body: x }}]\n      expect: [{{ line: 1 }}]\n    - name: good\n      language: text\n      kind: valid\n      files: [{{ path: a.txt, body: x }}]\n"
    );
    let local = Catalog::from_local(
        BTreeMap::from([("probe.yaml".to_owned(), rule)]),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    let checks = Checks::new(&lighthouse_test_support::composition(), "local", &local).unwrap();
    let catalog = Catalog::overlay(lighthouse_test_support::bundled(), &local).unwrap();
    (catalog, checks)
}

/// The run of a check with `where` and the message that names the function.
fn found(condition: &str) -> lighthouse_engine::Run {
    run(&format!(
        "    where: '{condition}'\n    message: '{{{{ object.name }}}}'\n"
    ))
}

/// The run of the check `lines` over the world.
fn run(lines: &str) -> lighthouse_engine::Run {
    let (catalog, checks) = probe(lines);
    let subject = Subject {
        plugin: &checks,
        id: "local",
    };
    world().run_with_notices(&catalog, &[(&subject, "local/probe")], json!({}))
}

/// The check `where` over a file variable that reads `request.file.blocks`.
fn through_variable(condition: &str) -> lighthouse_engine::Run {
    run(&format!(
        "    variables:\n      - name: n\n        expression: size(request.file.blocks)\n    where: \"{condition}\"\n    message: '{{{{ object.name }}}}'\n"
    ))
}

fn names(run: &lighthouse_engine::Run) -> Vec<String> {
    let mut names: Vec<String> = run.diagnostics.iter().map(|d| d.message.clone()).collect();
    names.sort();
    names
}

const NOTICE: &str = "local/probe: not applicable to python subjects, which have no `blocks`";

#[test]
fn a_rule_reading_a_native_a_language_has_not_is_not_applicable_to_its_subjects() {
    let run = found("size(request.file.blocks) == 0");

    assert_eq!(names(&run), ["InGo"]);
    assert!(run.incomplete.is_empty(), "{:?}", run.incomplete);
    assert_eq!(run.notices.iter().collect::<Vec<_>>(), [NOTICE],);
}

#[test]
fn a_read_guarded_by_has_evaluates_in_every_language() {
    let run = found("!has(request.file.blocks) || size(request.file.blocks) == 0");

    assert_eq!(names(&run), ["InGo", "InPython", "Other"]);
    assert!(run.notices.is_empty(), "{:?}", run.notices);
}

#[test]
fn an_error_that_is_no_absence_is_still_incomplete() {
    let run = found("request.file.lines / 0 > 0");

    assert!(run.diagnostics.is_empty());
    assert!(!run.incomplete.is_empty());
}

#[test]
fn a_subject_that_reads_nothing_absent_keeps_its_value_beside_one_that_does() {
    let run = through_variable("object.name == 'InPython' || variables.n == 0");

    assert_eq!(
        names(&run),
        ["InGo", "InPython"],
        "Other reads it, InGo has it"
    );
    assert!(run.incomplete.is_empty(), "{:?}", run.incomplete);
    assert_eq!(run.notices.iter().collect::<Vec<_>>(), [NOTICE]);
}

#[test]
fn an_unrelated_error_stays_incomplete_beside_an_absent_read() {
    let run =
        through_variable("object.name == 'InPython' ? object.line / 0 > 0 : variables.n == 0");

    assert!(!run.incomplete.is_empty(), "the division is no absence");
}

#[test]
fn an_absent_read_in_a_branch_that_is_swallowed_is_standard_cel() {
    let run = through_variable("variables.n > 0 || true");

    assert_eq!(names(&run), ["InGo", "InPython", "Other"]);
    assert!(run.notices.is_empty(), "{:?}", run.notices);
}

#[test]
fn an_absent_read_in_the_message_or_the_evidence_is_not_applicable() {
    for lines in [
        "    where: 'true'\n    message: '{{ object.name }} {{ size(request.file.blocks) }}'\n",
        "    where: 'true'\n    message: m\n    evidence:\n      n: size(request.file.blocks)\n",
    ] {
        let run = run(lines);

        assert_eq!(run.diagnostics.len(), 1, "{lines}: only the Go function");
        assert!(run.incomplete.is_empty(), "{:?}", run.incomplete);
        assert_eq!(run.notices.iter().collect::<Vec<_>>(), [NOTICE], "{lines}");
    }
}

#[test]
fn a_missing_key_of_a_literal_is_no_absence() {
    let run =
        run("    where: \"object.name == 'InPython' && {'a': 1}.blocks > 0\"\n    message: m\n");

    assert!(run.diagnostics.is_empty());
    assert!(!run.incomplete.is_empty());
}

#[test]
fn a_command_line_that_names_what_the_language_has_not_is_not_applicable() {
    let rule = "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/tool\nspec:\n  title: Tool\n  context: A tool.\n  scope: { subject: file, tests: include }\n  requirement: A tool MUST hold.\n  severity: error\n  check:\n    type: command\n    command: [tool, \"{{ request.file.edition }}\"]\n    stdin: file\n  examples:\n    - name: bad\n      language: go\n      kind: invalid\n      files: [{ path: a.go, body: x }]\n      expect: [{ line: 1 }]\n    - name: good\n      language: go\n      kind: valid\n      files: [{ path: a.go, body: x }]\n";
    let local = Catalog::from_local(
        BTreeMap::from([("tool.yaml".to_owned(), rule.to_owned())]),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    let checks = Checks::new(&lighthouse_test_support::composition(), "local", &local).unwrap();
    let catalog = Catalog::overlay(lighthouse_test_support::bundled(), &local).unwrap();
    let subject = Subject {
        plugin: &checks,
        id: "local",
    };

    let run = world().run_with_notices(&catalog, &[(&subject, "local/tool")], json!({}));

    assert!(run.diagnostics.is_empty() && run.incomplete.is_empty());
    assert!(
        run.notices
            .iter()
            .any(|n| n.starts_with("local/tool: not applicable to go subjects")),
        "{:?}",
        run.notices
    );
}
