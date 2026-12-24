//! The programs a rule binds per language: `core/formatted` gives one check
//! and one fix for Go and another for Rust, each a full block of its own.

use lighthouse_spec::{CheckKind, FixKind, Point, Program, Rule};

fn formatted() -> &'static Rule {
    lighthouse_test_support::bundled()
        .rule("core/formatted")
        .unwrap()
}

fn check_program(rule: &Rule, language: &str) -> Option<Program> {
    match &rule.check_in(language)?.kind {
        CheckKind::Command(check) => Some(check.program.clone()),
        _ => None,
    }
}

fn fix_program(rule: &Rule, language: &str) -> Option<Program> {
    match &rule.fix_in(language)?.kind {
        FixKind::Command(fix) => Some(fix.program.clone()),
        _ => None,
    }
}

#[test]
fn a_check_takes_the_program_of_the_language() {
    let rule = formatted();
    assert_eq!(check_program(rule, "go").unwrap().command[0], "goimports");
    assert_eq!(check_program(rule, "rust").unwrap().command[0], "rustfmt");
}

#[test]
fn a_fix_takes_the_program_of_the_language() {
    let rule = formatted();
    assert_eq!(fix_program(rule, "go").unwrap().command[0], "goimports");
    assert_eq!(fix_program(rule, "rust").unwrap().command[0], "rustfmt");
}

#[test]
fn a_language_without_a_block_has_none_when_the_rule_has_no_check_of_its_own() {
    let rule = formatted();
    assert!(rule.check.is_none() && rule.fix.is_none());
    assert!(rule.check_in("yaml").is_none());
    assert!(rule.fix_in("yaml").is_none());
}

#[test]
fn checks_lists_the_block_of_every_language() {
    let names: Vec<_> = formatted()
        .checks()
        .filter_map(|check| check.kind.program())
        .map(|program| program.command[0].clone())
        .collect();
    assert_eq!(names, ["goimports", "ruff", "rustfmt", "prettier"]);
}

fn parsed(table: &str) -> Program {
    serde_norway::from_str(&format!("command: [go]\n{table}")).unwrap()
}

#[test]
fn a_stream_is_refused_unless_a_check_reads_lines_or_a_status() {
    let status = parsed("output: status\nstream: stderr\n");
    let lines = parsed("output: lines\nstream: stderr\n");
    let sarif = parsed("output: sarif\nstream: stdout\n");
    let fix = parsed("output: files\nstream: stderr\n");

    assert!(sarif.problem(Point::Check).unwrap().contains("stream"));
    assert!(fix.problem(Point::Fix).unwrap().contains("stream"));
    assert!(lines.problem(Point::Verify).unwrap().contains("stream"));
    assert_eq!(lines.problem(Point::Check), None);
    assert_eq!(status.problem(Point::Check), None);
}

#[test]
fn a_stream_is_written_only_when_it_is_named() {
    let written = serde_json::to_value(parsed("output: lines\n")).unwrap();

    assert!(written.get("stream").is_none(), "{written}");
    assert_eq!(
        serde_json::to_value(parsed("stream: stdout\n")).unwrap()["stream"],
        "stdout"
    );
}

fn params(properties: &str) -> lighthouse_spec::ParamsSchema {
    serde_norway::from_str(&format!(
        "properties: {{{properties}}}\nadditionalProperties: false\n"
    ))
    .unwrap()
}

const PLATFORMS: &str = "platforms: { type: array, items: { type: object, properties: { GOOS: { type: string } } }, default: [], description: Platforms. }";

#[test]
fn a_matrix_names_a_param_that_is_a_list_of_objects_of_strings() {
    let program = parsed("matrix: platforms\n");

    assert_eq!(program.matrix_param_problem(&params(PLATFORMS)), None);
    assert!(
        program
            .matrix_param_problem(&params(""))
            .unwrap()
            .contains("not a param")
    );
    let flag = "platforms: { type: boolean, default: false, description: Flag. }";
    assert!(
        program
            .matrix_param_problem(&params(flag))
            .unwrap()
            .contains("list of objects")
    );
    let numbers = "platforms: { type: array, items: { type: object, properties: { n: { type: integer } } }, default: [], description: Numbers. }";
    assert!(
        program
            .matrix_param_problem(&params(numbers))
            .unwrap()
            .contains("string values")
    );
}

#[test]
fn a_matrix_is_refused_outside_a_check() {
    let program = parsed("matrix: platforms\n");

    assert_eq!(program.problem(Point::Check), None);
    for point in [Point::Fix, Point::Verify] {
        assert!(program.problem(point).unwrap().contains("matrix"));
    }
}

#[test]
fn a_matrix_item_follows_the_rules_of_env_and_adds_no_name_env_has() {
    let program = parsed("matrix: platforms\nenv: { CGO_ENABLED: '0' }\n");
    let item = |key: &str| std::collections::BTreeMap::from([(key.to_owned(), "x".to_owned())]);

    assert_eq!(program.item_problem(&item("GOOS")), None);
    assert!(program.item_problem(&item("LIGHTHOUSE_X")).is_some());
    assert!(program.item_problem(&item("A=B")).is_some());
    assert!(
        program
            .item_problem(&item("CGO_ENABLED"))
            .unwrap()
            .contains("`env` has")
    );
}
