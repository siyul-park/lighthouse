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

/// The rules and attributes, of which some expression may read any field of a
/// node, so every field is built: a key that is computed and whose syntax does
/// not say it is a position in a list. An entry is approved here; a new one
/// costs time on every subject.
const EVERY_FIELD: [&str; 0] = [];

#[test]
fn the_expressions_that_read_every_field_are_the_listed_ones() {
    let comp = lighthouse_test_support::composition();
    let catalog = lighthouse_test_support::full();
    let rules = catalog.rules().map(|rule| rule.id().to_owned());
    let attributes = catalog.attributes().iter().map(|a| a.id().to_owned());
    let found: Vec<String> = rules
        .chain(attributes)
        .filter(|id| match probe::needs(&comp, catalog, id) {
            Ok(needs) => every_field(&needs),
            Err(e) if e == "the rule has no program check" => false,
            Err(e) => panic!("{id}: {e}"),
        })
        .collect();

    assert_eq!(found, EVERY_FIELD);
}

/// Whether some `dynamic` of `needs` is set.
fn every_field(needs: &Value) -> bool {
    match needs {
        Value::Object(map) => map
            .iter()
            .any(|(key, value)| (key == "dynamic" && value == true) || every_field(value)),
        Value::Array(items) => items.iter().any(every_field),
        _ => false,
    }
}

/// `parameter_object.function` is an id inside an attribute's value: reading
/// it asks no node for its function view.
#[test]
fn an_attribute_value_builds_no_function_view() {
    let comp = lighthouse_test_support::composition();
    let needs = probe::needs(
        &comp,
        lighthouse_test_support::bundled(),
        "design/signature-size",
    )
    .unwrap();

    assert!(!reads_field(&needs, "function"), "{needs}");
}

/// Whether some `fields` of `needs` names `field`.
fn reads_field(needs: &Value, field: &str) -> bool {
    match needs {
        Value::Object(map) => map.iter().any(|(key, value)| {
            (key == "fields"
                && value
                    .as_array()
                    .is_some_and(|fields| fields.iter().any(|f| f == field)))
                || reads_field(value, field)
        }),
        Value::Array(items) => items.iter().any(|item| reads_field(item, field)),
        _ => false,
    }
}
