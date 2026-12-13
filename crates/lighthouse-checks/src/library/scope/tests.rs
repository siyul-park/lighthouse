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
fn file_scope_held_values() {
    let (variables, _) = compiled(&[("a", "params.k"), ("b", "variables.a + 1")]);
    let file = file_scope(&variables, json!({ "k": 4 }));

    let held = file.held_values().unwrap();

    assert_eq!(held["a"], json!(4));
    assert_eq!(held["b"], json!(5));
}
