//! What the expressions of a rule read of the model, and the class that makes
//! them: held across a rewrite of the expressions, which must read what they
//! read (a computed key on a node reads any field).

use std::collections::BTreeMap;

use serde_json::Value;

use lighthouse_checks::probe;

const FIXTURE: &str = "tests/it/fixtures/rule_needs.json";

/// The rules whose variables were rewritten, and the attribute they read.
const IDS: [&str; 10] = [
    "design/layout",
    "design/layers",
    "design/top-down-order",
    "design/vertical-distance",
    "design/declaration-blocks",
    "design/declaration-groups",
    "design/reserved-verbs",
    "testing/no-missing-owner",
    "testing/no-duplicate-owner",
    "testing/file-layout",
];

#[test]
fn rewritten_rules_read_what_they_read() {
    let comp = lighthouse_test_support::composition();
    let catalog = lighthouse_test_support::bundled();
    let now: BTreeMap<String, Value> = IDS
        .iter()
        .map(|id| {
            let reads = probe::needs(&comp, catalog, id).unwrap_or_else(|e| panic!("{id}: {e}"));
            ((*id).to_owned(), reads)
        })
        .collect();
    if std::env::var_os("UPDATE_RULE_NEEDS").is_some() {
        let text = serde_json::to_string_pretty(&now).unwrap() + "\n";
        std::fs::write(FIXTURE, text).unwrap();
        return;
    }
    let held: BTreeMap<String, Value> =
        serde_json::from_str(&std::fs::read_to_string(FIXTURE).unwrap()).unwrap();
    assert_eq!(now, held);
}
