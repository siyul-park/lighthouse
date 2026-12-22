use std::collections::BTreeMap;

use lighthouse_spec::{Catalog, Env};

use super::{Decidability, decidability};

const EXAMPLES: &str = "  examples:
    - name: bad
      language: text
      kind: invalid
      files: [{ path: a.txt, body: x }]
      expect: [{ line: 1 }]
FIXED    - name: good
      language: text
      kind: valid
      files: [{ path: a.txt, body: x }]
";

/// The decidability of a rule whose `check` and `fix` blocks are `check` and `fix`.
fn classify(check: &str, fix: &str) -> (Decidability, String) {
    classify_in("symbol", check, fix)
}

fn classify_in(subject: &str, check: &str, fix: &str) -> (Decidability, String) {
    let fixed = if fix.is_empty() {
        ""
    } else {
        "      fixed: [{ path: a.txt, body: y }]\n"
    };
    let severity = if check.is_empty() {
        ""
    } else {
        "  severity: warn\n"
    };
    let text = format!(
        "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/probe\nspec:\n  title: Probe\n  context: A probe.\n  scope: {{ subject: {subject} }}\n  requirement: A probe MUST hold.\n{severity}{check}{fix}{}",
        EXAMPLES.replace("FIXED", fixed)
    );
    let env = Env::standard().unwrap();
    let catalog = Catalog::from_local(BTreeMap::from([("probe.yaml".to_owned(), text)]), &env)
        .unwrap_or_else(|e| panic!("{e}"));
    let rule = catalog.rule("local/probe").unwrap();
    let found = decidability(&env, rule);
    (found.decidability, found.decidability_reason)
}

fn cel(condition: &str) -> String {
    format!(
        "  check:\n    type: cel\n    select: symbol\n    where: {}\n    message: m\n",
        serde_json::to_string(condition).unwrap()
    )
}

fn fix(edits: &str) -> String {
    format!(
        "  fix:\n    safety: unsafe\n    type: cel\n    edits: {}\n",
        serde_json::to_string(edits).unwrap()
    )
}

#[test]
fn a_rule_without_a_check_or_with_a_model_or_a_command_is_text() {
    let model = "  check:\n    type: model\n    prompt: p\n";
    let command = "  check:\n    type: command\n    files: [\"**/*.md\"]\n    command: [echo, \"{{ request.file.path }}\"]\n    output: status\n    success: [0]\n";

    assert_eq!(
        classify("", ""),
        (Decidability::Undecided, "no-check".to_owned())
    );
    assert_eq!(
        classify(model, ""),
        (Decidability::Undecided, "model".to_owned())
    );
    assert_eq!(classify_in("file", command, "").1, "command");
}

#[test]
fn a_where_of_false_without_abstain_is_no_condition() {
    assert_eq!(
        classify(&cel("false"), ""),
        (Decidability::Undecided, "no-condition".to_owned())
    );
}

#[test]
fn a_check_that_abstains_is_text() {
    let abstain = format!("{}    abstain: 'true'\n", cel("object.n > 1"));
    assert_eq!(classify(&abstain, "").1, "abstain");
}

#[test]
fn a_check_of_the_fragment_is_formal() {
    assert_eq!(
        classify(&cel("object.n > 1"), ""),
        (Decidability::Formal, "translated".to_owned())
    );
}

#[test]
fn a_fix_that_moves_or_reorders_makes_a_rule_an_order() {
    let moves = fix("[move(symbol, after(symbol))]");
    let reorders = fix("[reorder([symbol])]");
    let removes = fix("[remove(symbol)]");

    assert_eq!(
        classify(&cel("object.n > 1"), &moves),
        (Decidability::Order, "fix:move".to_owned())
    );
    assert_eq!(classify(&cel("object.n > 1"), &reorders).1, "fix:reorder");
    assert_eq!(
        classify(&cel("object.n > 1"), &removes).0,
        Decidability::Formal
    );
}

#[test]
fn a_move_to_the_edge_of_a_file_is_placement() {
    let across = fix("[move(symbol, end(object.file))]");

    assert_eq!(
        classify(&cel("object.n > 1"), &across),
        (Decidability::Undecided, "placement".to_owned())
    );
    assert_eq!(
        classify(&cel("object.n > 1"), &fix("[move(symbol, before(symbol))]")).0,
        Decidability::Order
    );
}

#[test]
fn what_leaves_the_fragment_names_the_construct() {
    assert_eq!(
        classify(&cel("object.a > object.b"), ""),
        (
            Decidability::Undecided,
            "outside-fragment:two-fields".to_owned()
        )
    );
}

#[test]
fn as_str_names_a_decidability_by_its_word() {
    assert_eq!(
        [
            Decidability::Formal,
            Decidability::Order,
            Decidability::Undecided
        ]
        .map(Decidability::as_str),
        ["formal", "order", "undecided"]
    );
}
