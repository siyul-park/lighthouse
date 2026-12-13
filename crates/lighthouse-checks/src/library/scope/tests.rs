//! The variables of a file and of a node, found when first read.

use std::collections::BTreeSet;

use lighthouse_spec::Variable;
use serde_json::json;

use super::*;
use crate::{
    eval::cel_fact,
    library::{Role, variables},
};

/// The variables `names` (name and source) and the root `variables.<last>`,
/// compiled for a check.
fn compiled(declared: &[(&str, &str)]) -> (Variables, cel::Program) {
    let comp = crate::compose(&lighthouse_test_support::libraries()).unwrap();
    let declared: Vec<Variable> = declared
        .iter()
        .map(|(name, expression)| Variable {
            name: (*name).to_owned(),
            expression: (*expression).to_owned(),
            params: Vec::new(),
        })
        .collect();
    let last = declared.last().unwrap().name.clone();
    let root = comp.cel().compile(&format!("variables.{last}")).unwrap();
    let variables = variables(
        &comp,
        "test/scope",
        &declared,
        &[&root],
        Role::Check,
        BTreeSet::new(),
    )
    .unwrap();
    (variables, root)
}

/// The file scope of `variables` with `params`, every file-level variable
/// held.
fn file_scope(variables: &Variables, params: serde_json::Value) -> FileScope<'_> {
    FileScope::new(
        variables,
        cel_fact(&params),
        Request::new("test/scope", "", ""),
        variables.held(true),
    )
}

#[test]
fn a_variable_that_fails_for_one_node_fails_that_node_only() {
    let (variables, root) = compiled(&[("v", "object.n == 2 ? [][0] : object.n")]);
    let file = file_scope(&variables, json!({}));
    let (two, three) = (cel_fact(&json!({ "n": 2 })), cel_fact(&json!({ "n": 3 })));
    let (failing, fine) = (
        NodeScope::new(&file, Some(two.as_ref())),
        NodeScope::new(&file, Some(three.as_ref())),
    );
    let run = |node: &NodeScope<'_>| {
        let mut scope = variables.library.new_inner_scope();
        scope.set_variable_resolver(node);
        root.execute(&scope)
    };

    let failed = run(&failing);
    let found = run(&fine);

    assert!(failed.is_err());
    assert_eq!(
        failing.failure(),
        Some("variable `v`: Index out of bounds: Int(0)")
    );
    assert_eq!(found.unwrap(), cel::Value::Int(3));
    assert_eq!(fine.failure(), None);
    assert_eq!(file.failure(), None);
}

#[test]
fn file_scope_found() {
    let (variables, _) = compiled(&[("a", "params.k"), ("b", "variables.a + 1")]);
    let found = |names: &[&str]| {
        let values = names
            .iter()
            .map(|name| ((*name).to_owned(), cel_fact(&json!(7))))
            .collect();
        let request = Request::new("test/scope", "", "");
        FileScope::found(&variables, cel_fact(&json!({})), request, values)
    };

    let held = found(&["a"]).unwrap().held_values().unwrap();
    let unknown = found(&["c"]).err();
    let twice = found(&["a", "a"]).err();

    assert_eq!(serde_json::Value::Object(held), json!({ "a": 7 }));
    assert_eq!(unknown.as_deref(), Some("variable `c` is not declared"));
    assert_eq!(twice.as_deref(), Some("variable `a` is found twice"));
}

#[test]
fn file_scope_held_values() {
    let (variables, _) = compiled(&[("a", "params.k"), ("b", "variables.a + 1")]);
    let file = file_scope(&variables, json!({ "k": 4 }));

    let held = file.held_values().unwrap();

    assert_eq!(held["a"], json!(4));
    assert_eq!(held["b"], json!(5));
}
