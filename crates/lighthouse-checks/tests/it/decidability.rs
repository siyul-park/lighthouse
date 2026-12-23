//! The decidability of every rule of the catalog: the coverage report of the
//! formal engines, as a snapshot a change of decidability must review.

use std::collections::BTreeMap;

use lighthouse_logic::{Classified, Decidability, decidability};

fn classified() -> BTreeMap<String, Classified> {
    let env = lighthouse_test_support::cel();
    lighthouse_test_support::full()
        .rules()
        .map(|rule| (rule.id().to_owned(), decidability(&env, rule)))
        .collect()
}

fn with(rules: &BTreeMap<String, Classified>, wanted: Decidability) -> Vec<&str> {
    rules
        .iter()
        .filter(|(_, c)| c.decidability == wanted)
        .map(|(id, _)| id.as_str())
        .collect()
}

#[test]
fn the_coverage_of_the_catalog_by_decidability() {
    let rules = classified();
    let count = |t| with(&rules, t).len();
    let mut report = format!(
        "{} rules: formal {}, order {}, undecided {}\n\n",
        rules.len(),
        count(Decidability::Formal),
        count(Decidability::Order),
        count(Decidability::Undecided)
    );
    for (id, c) in &rules {
        report.push_str(&format!(
            "{id}\t{}\t{}\n",
            c.decidability.as_str(),
            c.decidability_reason
        ));
    }

    insta::assert_snapshot!("coverage", report);
}

#[test]
fn the_order_rules_are_those_whose_fix_moves_declarations() {
    let rules = classified();

    assert_eq!(
        with(&rules, Decidability::Order),
        [
            "design/declaration-groups",
            "design/top-down-order",
            "design/vertical-distance",
            "testing/file-layout",
        ]
    );
}

#[test]
fn the_owner_file_rules_name_the_construct_that_leaves_the_fragment() {
    let rules = classified();

    assert_eq!(
        rules["design/owner-file"].decidability_reason,
        "outside-fragment:computed-list"
    );
    assert_eq!(
        rules["testing/owner-file"].decidability_reason,
        "outside-fragment:index"
    );
    assert!(rules.values().all(|c| c.decidability_reason != "placement"));
}

#[test]
fn a_rule_the_translator_reads_is_formal_and_model_rules_are_text() {
    let rules = classified();

    assert_eq!(rules["core/max-lines"].decidability, Decidability::Formal);
    assert_eq!(
        rules["design/no-unused-symbol"].decidability,
        Decidability::Formal
    );
    assert_eq!(rules["core/formatted"].decidability_reason, "command");
    assert!(rules.values().any(|c| c.decidability_reason == "model"));
}
