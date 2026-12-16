//! The natives of the host: each one is documented, versioned and shaped, and
//! the set of them is the one a reviewer approved; a new native is a new line
//! of the snapshot.

use std::collections::BTreeSet;

fn natives() -> Vec<lighthouse_spec::Native> {
    lighthouse_test_support::cel().natives().to_vec()
}

#[test]
fn a_native_has_a_description_a_citation_a_schema_and_a_version() {
    for native in natives() {
        let name = format!("{}.{}", native.subject.name(), native.field);
        assert!(!native.description.trim().is_empty(), "{name}: description");
        assert!(!native.citation.trim().is_empty(), "{name}: citation");
        assert!(native.version >= 1, "{name}: version");
        assert!(
            ["type", "$ref", "oneOf"]
                .iter()
                .any(|key| native.schema.get(key).is_some()),
            "{name}: its schema states a type, a reference or alternatives"
        );
        assert!(
            native
                .field
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
            "{name}: snake_case"
        );
    }
}

#[test]
fn no_two_natives_of_one_subject_share_a_field() {
    let natives = natives();
    let keys: BTreeSet<_> = natives
        .iter()
        .map(|n| (n.subject, n.field.clone()))
        .collect();
    assert_eq!(keys.len(), natives.len());
}

#[test]
fn the_natives_are_the_ones_approved() {
    let rows: Vec<String> = natives()
        .iter()
        .map(|n| {
            format!(
                "{}.{} v{} {}",
                n.subject.name(),
                n.field,
                n.version,
                n.schema
            )
        })
        .collect();
    insta::assert_snapshot!(rows.join("\n"));
}
