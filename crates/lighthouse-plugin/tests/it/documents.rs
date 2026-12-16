use std::{collections::BTreeMap, path::PathBuf};

use lighthouse_model::{Document, Position};
use lighthouse_plugin::{Documents, NO_DOCUMENTS};
use serde_json::json;

fn rule(name: &str, uid: Option<&str>) -> Document {
    Document {
        file: PathBuf::from("a.yaml"),
        at: Position { line: 1, col: 1 },
        kind: "Rule".to_owned(),
        name: name.to_owned(),
        uid: uid.map(str::to_owned),
        labels: BTreeMap::new(),
    }
}

#[test]
fn documents() {
    let found = Documents::new(vec![rule("a/b", None)], BTreeMap::new());

    assert_eq!(found.list().len(), 1);
    assert!(NO_DOCUMENTS.list().is_empty());
}

#[test]
fn documents_new_keeps_the_attributes_of_each_document_by_its_key() {
    let first = rule("a/b", Some("uid-1"));
    let second = rule("a/c", None);
    let attributes = BTreeMap::from([
        ("uid-1".to_owned(), json!({ "conflicts": [1] })),
        ("a/c".to_owned(), json!({ "conflicts": [] })),
    ]);

    let found = Documents::new(vec![first.clone(), second.clone()], attributes);

    assert_eq!(
        found.attributes_of(&first),
        Some(&json!({ "conflicts": [1] }))
    );
    assert_eq!(
        found.attributes_of(&second),
        Some(&json!({ "conflicts": [] }))
    );
}

#[test]
fn documents_none_has_no_document_and_no_attributes() {
    let none = Documents::none();

    assert!(none.list().is_empty());
    assert_eq!(none.attributes_of(&rule("a/b", None)), None);
}

#[test]
fn documents_list_is_in_the_order_given() {
    let found = Documents::new(vec![rule("a/z", None), rule("a/a", None)], BTreeMap::new());

    let names: Vec<&str> = found.list().iter().map(|d| d.name.as_str()).collect();

    assert_eq!(names, ["a/z", "a/a"]);
}

#[test]
fn documents_attributes_of_is_none_for_a_document_without_attributes() {
    let found = Documents::new(vec![rule("a/b", None)], BTreeMap::new());

    assert_eq!(found.attributes_of(&rule("a/b", None)), None);
}

#[test]
fn documents_key_is_the_uid_else_the_name() {
    assert_eq!(Documents::key(&rule("a/b", Some("uid-1"))), "uid-1");
    assert_eq!(Documents::key(&rule("a/b", None)), "a/b");
}
