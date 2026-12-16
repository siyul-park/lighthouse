//! The natives of the registry: what an environment holds, and what a
//! definition and a language set say.

use std::collections::BTreeSet;

use lighthouse_spec::{AttributeSubject, Definition, Env, Languages, Native, Observer};

fn native(field: &str) -> Native {
    Native {
        subject: AttributeSubject::File,
        field: field.to_owned(),
        description: "the size".to_owned(),
        schema: serde_json::json!({ "type": "integer" }),
        version: 1,
        capability: None,
        languages: Languages::All,
        citation: "none".to_owned(),
        by: Observer::Host,
    }
}

#[test]
fn an_environment_holds_the_natives_it_is_given_and_the_standard_one_none() {
    assert!(Env::standard().unwrap().natives().is_empty());
    let env = Env::standard().unwrap().with_natives(vec![native("size")]);
    assert_eq!(env.natives(), [native("size")]);
}

#[test]
fn a_definition_names_the_field_of_its_subject_and_says_what_it_is() {
    let definition = Definition::Native(native("size"));
    assert_eq!(definition.subject(), AttributeSubject::File);
    assert_eq!(definition.field(), "size");
    assert_eq!(definition.description(), "the size");
}

#[test]
fn a_set_of_languages_includes_only_its_members_and_all_includes_every_one() {
    let only = Languages::Only(BTreeSet::from(["go".to_owned()]));
    assert!(only.includes("go") && !only.includes("rust"));
    assert!(Languages::All.includes("rust"));
}
