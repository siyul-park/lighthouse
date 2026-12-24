//! Where the value an expression reads a field of comes from.

use std::collections::BTreeSet;

use cel::common::ast::{ComprehensionExpr, Expr, IdedExpr};
use lighthouse_spec::{Origin, Origins, is_root, is_subject, rooted_in};

fn expression(source: &str) -> IdedExpr {
    lighthouse_test_support::cel()
        .compile(source)
        .unwrap()
        .expression()
        .clone()
}

fn comprehension(source: &str) -> ComprehensionExpr {
    match expression(source).expr {
        Expr::Comprehension(comprehension) => *comprehension,
        other => panic!("not a comprehension: {other:?}"),
    }
}

fn attributes() -> Origins {
    Origins::new(BTreeSet::from(["layout".to_owned()]))
}

#[test]
fn origins_new() {
    let origins = attributes();

    assert_eq!(
        origins.origin(&expression("object.layout")),
        Origin::Attribute
    );
    assert_eq!(origins.origin(&expression("object.name")), Origin::Node);
}

#[test]
fn origins_unbound() {
    let mut origins = attributes();
    origins.enter(&comprehension("params.groups.map(g, g)"));

    let fresh = origins.unbound();

    assert_eq!(fresh.origin(&expression("g")), Origin::Node);
    assert!(fresh.has("layout"));
}

#[test]
fn origins_has() {
    let origins = attributes();

    assert!(origins.has("layout"));
    assert!(!origins.has("name"));
}

#[test]
fn origins_origin() {
    let origins = attributes();
    let origin = |source: &str| origins.origin(&expression(source));

    assert_eq!(origin("params.a.b"), Origin::Params);
    assert_eq!(origin("variables"), Origin::Variables);
    assert_eq!(origin("request"), Origin::Request);
    assert_eq!(origin("request.file.layout.groups"), Origin::Attribute);
    assert_eq!(origin("object.owner"), Origin::Node);
}

#[test]
fn origins_enter() {
    let mut origins = attributes();
    let over_params = comprehension("params.groups.map(g, g)");
    let over_variables = comprehension("variables.groups.map(g, g)");

    let mark = origins.enter(&over_params);
    let bound = origins.origin(&expression("g"));
    origins.leave(mark);
    origins.enter(&over_variables);
    let unbound = origins.origin(&expression("g"));

    assert_eq!(bound, Origin::Params);
    assert_eq!(unbound, Origin::Node);
}

#[test]
fn origins_leave() {
    let mut origins = attributes();
    let over_params = comprehension("params.groups.map(g, g)");

    let mark = origins.enter(&over_params);
    origins.leave(mark);

    assert_eq!(origins.origin(&expression("g")), Origin::Node);
}

#[test]
fn is_root_names_only_the_root_itself() {
    assert!(is_root(&expression("params"), "params"));
    assert!(!is_root(&expression("params.a"), "params"));
}

#[test]
fn rooted_in_follows_fields_and_indexes_to_the_root() {
    assert!(rooted_in(&expression("params.a['b'].c"), "params"));
    assert!(!rooted_in(&expression("object.a"), "params"));
}

#[test]
fn is_subject_names_the_object_and_the_file_of_the_run() {
    assert!(is_subject(&expression("object")));
    assert!(is_subject(&expression("request.file")));
    assert!(!is_subject(&expression("request.rule")));
}

#[test]
fn origins_member() {
    let field = |source: &str| match expression(source).expr {
        Expr::Call(call) => attributes()
            .member(&call)
            .map(|(_, field)| field.to_owned()),
        other => panic!("not a call: {other:?}"),
    };

    assert_eq!(field("'x' in object"), Some("x".to_owned()));
    assert_eq!(field("'x' in object.children"), None);
}
