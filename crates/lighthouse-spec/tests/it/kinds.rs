//! The kinds of documents this crate defines, and the small types they are
//! made of.

use std::collections::BTreeMap;

use lighthouse_model::RunScope;
use lighthouse_spec::{
    At, CelCheck, Check, CheckKind, Identity, ModelCheck, OptionSchema, OptionType, OptionsSchema,
    Rule, Scope, SubjectKind, descriptors,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

#[test]
fn every_kind_of_the_catalog_has_a_schema() {
    let kinds: Vec<&str> = descriptors().iter().map(|d| d.kind).collect();

    assert_eq!(
        kinds,
        [
            "Rule",
            "Attribute",
            "Environment",
            "Pack",
            "Project",
            "SourceMap"
        ]
    );
    for descriptor in descriptors() {
        if descriptor.kind == "Environment" {
            // Written without an envelope: the schema is of the spec itself.
            assert!(descriptor.schema["properties"]["models"].is_object());
            continue;
        }
        assert_eq!(
            descriptor.schema["properties"]["kind"]["const"],
            descriptor.kind
        );
    }
}

#[test]
fn what_a_cel_check_selects_decides_its_scope() {
    for (select, scope) in [
        (SubjectKind::Symbol, RunScope::File),
        (SubjectKind::Function, RunScope::File),
        (SubjectKind::File, RunScope::File),
        (SubjectKind::Test, RunScope::File),
        (SubjectKind::Event, RunScope::File),
        (SubjectKind::Reference, RunScope::File),
        (SubjectKind::Module, RunScope::Project),
    ] {
        assert_eq!(select.scope(), scope, "{}", select.name());
    }
}

#[test]
fn a_cel_check_reads_its_select_where_message_and_evidence() {
    let check: Check = serde_json::from_value(json!({
        "type": "cel",
        "select": "function",
        "where": "object.statements > 5",
        "message": "{{ object.name }} is long",
        "evidence": { "name": "object.name" },
    }))
    .unwrap();

    let CheckKind::Cel(CelCheck {
        select,
        condition,
        message,
        evidence,
        ..
    }) = check.kind
    else {
        panic!("cel expected");
    };
    assert_eq!(select, Some(SubjectKind::Function));
    assert_eq!(condition, "object.statements > 5");
    assert_eq!(message, "{{ object.name }} is long");
    assert_eq!(evidence["name"], "object.name");
}

#[test]
fn the_short_name_of_a_rule_is_its_name_inside_the_pack() {
    let rule = lighthouse_test_support::bundled()
        .rule("design/no-redundant-qualifier")
        .unwrap();

    assert_eq!(rule.short_name(), "no-redundant-qualifier");
    assert_eq!(rule.id(), "design/no-redundant-qualifier");
    let id: &str = Rule::id(rule);
    assert!(id.starts_with(rule.pack()));
}

#[test]
fn a_set_of_option_properties_is_a_closed_object_schema() {
    let schema = OptionsSchema::new(BTreeMap::from([(
        "max".to_owned(),
        OptionSchema::new(OptionType::Integer, json!(3), "Limit."),
    )]));

    let value = serde_json::to_value(&schema).unwrap();

    assert_eq!(value["additionalProperties"], false);
    assert_eq!(value["properties"]["max"]["type"], "integer");
    assert_eq!(
        serde_json::from_value::<OptionsSchema>(value).unwrap(),
        schema
    );
}

#[test]
fn a_kind_is_what_it_selects_but_for_a_project() {
    let kind = SubjectKind::Module;
    assert_eq!(kind.selectable(), Some(kind));
    assert_eq!(SubjectKind::Project.selectable(), None);
}

/// Each document allows its own kinds, at load and in its schema.
#[test]
fn a_document_refuses_a_kind_it_does_not_allow() {
    fn refused<T: DeserializeOwned>(document: Value) -> String {
        serde_json::from_value::<T>(document)
            .err()
            .expect("the document is refused")
            .to_string()
    }
    for kind in ["function", "comment", "directive", "event", "nosuch"] {
        let error = refused::<Scope>(json!({ "subject": kind }));
        assert!(
            error.starts_with(&format!(
                "unknown variant `{kind}`, expected one of `symbol`"
            )),
            "{error}"
        );
    }
    for kind in ["project", "nosuch"] {
        for error in [
            refused::<CelCheck>(json!({ "select": kind, "where": "true", "message": "m" })),
            refused::<ModelCheck>(json!({ "select": kind })),
        ] {
            assert!(
                error.starts_with(&format!(
                    "unknown variant `{kind}`, expected one of `symbol`"
                )),
                "{error}"
            );
        }
    }
}

#[test]
fn a_schema_lists_the_kinds_its_document_allows() {
    fn listed(schema: schemars::Schema, pointer: &str) -> Value {
        schema
            .as_value()
            .pointer(pointer)
            .cloned()
            .unwrap_or_default()
    }
    let scoped = json!([
        "symbol",
        "file",
        "module",
        "reference",
        "project",
        "test",
        "rule"
    ]);
    let selected = json!([
        "symbol",
        "function",
        "reference",
        "module",
        "file",
        "test",
        "comment",
        "directive",
        "event",
        "rule"
    ]);

    let subject = listed(schemars::schema_for!(Scope), "/properties/subject/enum");
    assert_eq!(subject, scoped);
    for schema in [
        schemars::schema_for!(CelCheck),
        schemars::schema_for!(ModelCheck),
    ] {
        assert_eq!(listed(schema, "/properties/select/anyOf/0/enum"), selected);
    }
}

#[test]
fn cel_check_selects() {
    let check = |select: Option<SubjectKind>| CelCheck {
        select,
        variables: Vec::new(),
        condition: "true".to_owned(),
        message: "m".to_owned(),
        evidence: BTreeMap::new(),
        at: None,
        identity: None,
        abstain: None,
        prompt: None,
    };

    assert_eq!(
        check(None).selects(SubjectKind::File),
        Some(SubjectKind::File)
    );
    assert_eq!(
        check(Some(SubjectKind::Function)).selects(SubjectKind::Symbol),
        Some(SubjectKind::Function)
    );
    assert_eq!(check(None).selects(SubjectKind::Project), None);
}

#[test]
fn cel_check_expressions() {
    let check = CelCheck {
        select: None,
        variables: Vec::new(),
        condition: "c".to_owned(),
        message: "{{ m }}".to_owned(),
        evidence: BTreeMap::from([("e".to_owned(), "e".to_owned())]),
        at: Some(At {
            symbol: None,
            line: Some("l".to_owned()),
            end_line: None,
        }),
        identity: Some(Identity {
            subject: "s".to_owned(),
            snippet: None,
        }),
        abstain: Some("a".to_owned()),
        prompt: None,
    };

    let found: Vec<(String, &str)> = check.expressions().collect();

    assert_eq!(
        found,
        [
            ("where".to_owned(), "c"),
            ("abstain".to_owned(), "a"),
            ("evidence `e`".to_owned(), "e"),
            ("at.line".to_owned(), "l"),
            ("identity.subject".to_owned(), "s"),
        ]
    );
}

#[test]
fn shape_of() {
    let shape = lighthouse_spec::Shape::of(OptionType::Boolean);
    assert!(shape.check(&json!(true), "x").is_ok());
    assert_eq!(
        shape.check(&json!(1), "x").unwrap_err(),
        "x must be a boolean"
    );
}

#[test]
fn definitions_name_the_limit_shape() {
    let limit = lighthouse_spec::limit().clone();
    assert_eq!(limit.one_of.len(), 2);
    let object = &limit.one_of[1];
    for role in lighthouse_spec::LIMIT_ROLES.into_iter().chain(["default"]) {
        assert!(object.properties.contains_key(role), "{role}");
    }
    assert!(
        limit
            .check(&json!({ "test": -1, "default": 1 }), "x")
            .is_ok()
    );
}

#[test]
fn option_schema_holds_its_shape() {
    let option = OptionSchema::new(OptionType::Integer, json!(3), "Limit.");
    assert_eq!(option.shape.kind, Some(OptionType::Integer));
    assert!(option.shape.one_of.is_empty());
}

#[test]
fn shape_target() {
    let by_ref = lighthouse_spec::Shape {
        reference: Some("#/$defs/limit".to_owned()),
        ..lighthouse_spec::Shape::default()
    };
    assert_eq!(by_ref.target(), Some(lighthouse_spec::limit()));
    let unknown = lighthouse_spec::Shape {
        reference: Some("#/$defs/nope".to_owned()),
        ..lighthouse_spec::Shape::default()
    };
    assert!(unknown.target().is_none());
    assert!(
        lighthouse_spec::Shape::of(OptionType::Boolean)
            .target()
            .is_none()
    );
}

#[test]
fn option_schema_check() {
    let option = OptionSchema::new(OptionType::Integer, json!(3), "Limit.");
    assert!(option.check(&json!(4), "x").is_ok());
    assert!(option.check(&json!("4"), "x").is_err());
}

#[test]
fn shape_check() {
    let limit = lighthouse_spec::limit().clone();
    assert!(limit.check(&json!(3), "x").is_ok());
    assert!(
        limit
            .check(&json!(-2), "x")
            .unwrap_err()
            .contains("at least -1")
    );
}

#[test]
fn shape_describe() {
    assert_eq!(
        lighthouse_spec::limit().describe(),
        "an integer or an object"
    );
    assert_eq!(
        lighthouse_spec::Shape::of(OptionType::Array).describe(),
        "a list"
    );
}

#[test]
fn a_bare_kind_is_described_without_the_envelope() {
    let bare = lighthouse_model::Schema::bare::<lighthouse_spec::EnvironmentSpec>();

    assert_eq!(bare.kind, "Environment");
    assert_eq!(
        bare.schema["$id"],
        format!(
            "{}/environment.schema.json",
            lighthouse_model::SCHEMA_URL_BASE
        )
    );
    assert!(bare.schema["properties"].get("apiVersion").is_none());
    assert!(descriptors().contains(&bare));
}
