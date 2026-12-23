//! The variables of a file and of a node, found when first read.

use std::{collections::BTreeSet, sync::Arc};

use lighthouse_spec::{SharedProgram, Variable};
use serde_json::json;

use super::*;
use crate::{
    eval::cel_var,
    library::{Role, variables},
};

/// The variables `names` (name and source) and the root `variables.<last>`,
/// compiled for a check.
fn compiled(declared: &[(&str, &str)]) -> (Variables, Arc<SharedProgram>) {
    let comp = crate::compose(&lighthouse_test_support::libraries()).unwrap();
    let declared: Vec<Variable> = declared
        .iter()
        .map(|(name, expression)| Variable {
            name: (*name).to_owned(),
            expression: (*expression).to_owned(),
        })
        .collect();
    let last = declared.last().unwrap().name.clone();
    let root = comp
        .cel()
        .compile_shared(&format!("variables.{last}"))
        .unwrap();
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
        cel_var(&params),
        Request::new("test/scope", "", ""),
        variables.held(true),
    )
}

#[test]
fn a_variable_that_fails_for_one_node_fails_that_node_only() {
    let (variables, root) = compiled(&[("v", "object.n == 2 ? [][0] : object.n")]);
    let file = file_scope(&variables, json!({}));
    let (two, three) = (cel_var(&json!({ "n": 2 })), cel_var(&json!({ "n": 3 })));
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
            .map(|name| ((*name).to_owned(), cel_var(&json!(7))))
            .collect();
        let request = Request::new("test/scope", "", "");
        FileScope::found(&variables, cel_var(&json!({})), request, values)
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

#[test]
fn a_variable_is_found_once_per_node_however_often_it_is_read() {
    let (variables, root) = compiled(&[
        ("v", "[object.n, object.n + 1]"),
        ("gone", "object.missing"),
        ("w", "variables.v.map(x, variables.v.size() + x)"),
    ]);
    let file = file_scope(&variables, json!({}));
    let (one, two) = (cel_var(&json!({ "n": 1 })), cel_var(&json!({ "n": 2 })));
    let (first, second) = (
        NodeScope::new(&file, Some(one.as_ref())),
        NodeScope::new(&file, Some(two.as_ref())),
    );
    let address = |node: &NodeScope<'_>, name: &str| {
        node.variable(name)
            .ok()
            .map(|value| std::ptr::from_ref::<dyn Val>(value).cast::<()>())
    };

    let before = address(&first, "v");
    let mut scope = variables.library.new_inner_scope();
    scope.set_variable_resolver(&first);
    root.execute(&scope).unwrap();
    root.execute(&scope).unwrap();

    assert!(before.is_some());
    assert_eq!(
        address(&first, "v"),
        before,
        "found again for the same node"
    );
    assert_ne!(address(&second, "v"), before, "shared between nodes");
    assert!(address(&first, "gone").is_none());
    assert!(first.variable("gone").is_err());
    assert_eq!(first.failure(), None);
}

#[test]
fn a_variable_read_by_name_is_borrowed_not_copied() {
    let (variables, root) = compiled(&[("v", "[1, 2]"), ("w", "variables.v.size()")]);
    let file = file_scope(&variables, json!({}));
    let node = NodeScope::new(&file, None);
    let resolvers: [(&dyn VariableResolver, &str); 2] =
        [(&file, "of a file"), (&node, "of a node")];

    for (resolver, scope) in resolvers {
        assert!(
            matches!(resolver.resolve("variables.v"), Some(CowVal::Borrowed(_))),
            "copied from the scope {scope}"
        );
        assert!(resolver.resolve("variables.none").is_none());
    }
    let mut context = variables.library.new_inner_scope();
    context.set_variable_resolver(&node);
    assert_eq!(root.execute(&context).unwrap(), cel::Value::Int(2));
}
