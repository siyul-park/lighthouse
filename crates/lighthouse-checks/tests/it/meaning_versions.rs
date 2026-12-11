//! The meaning version of a decision is what its findings and judgments are
//! recorded against: a rename of a spelling must not move it.

use std::collections::BTreeMap;

const FIXTURE: &str = "tests/it/fixtures/meaning_versions.json";

/// The meaning version of every bundled decision, by id.
fn meanings() -> BTreeMap<String, String> {
    lighthouse_test_support::bundled()
        .decisions()
        .map(|decision| (decision.id().to_owned(), decision.meaning_version()))
        .collect()
}

#[test]
fn bundled_meaning_versions_are_unchanged() {
    let now = meanings();
    if std::env::var_os("UPDATE_MEANINGS").is_some() {
        let text = serde_json::to_string_pretty(&now).unwrap() + "\n";
        std::fs::write(FIXTURE, text).unwrap();
        return;
    }
    let held: BTreeMap<String, String> =
        serde_json::from_str(&std::fs::read_to_string(FIXTURE).unwrap()).unwrap();
    assert_eq!(
        now, held,
        "a meaning version moved; if the decision changed on purpose, run `UPDATE_MEANINGS=1 cargo test -p lighthouse-checks --test it meaning_versions`"
    );
}
