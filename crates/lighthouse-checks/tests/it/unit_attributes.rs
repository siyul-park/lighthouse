//! The `sole_callees` of a function (the private helpers only it calls), read
//! by cel checks, and what `design/no-conjoined-modules` reports, over
//! synthetic projects.

use lighthouse_model::ucm::{Flow, FlowKind, ReferenceKind, Symbol};
use serde_json::json;

use crate::{func_attributes::flagged, support::World};

/// The names of the functions of `world` for which `condition` holds.
fn functions(world: &World, condition: &str) -> Vec<String> {
    let found: Vec<_> = flagged(world, "function", condition, &json!({}))
        .into_iter()
        .collect();
    world.names(&found)
}

/// A private function of module `m` with `statements` statements and as many
/// `if`s as `ifs` says.
fn helper(w: &mut World, name: &str, statements: u32, ifs: usize) -> Symbol {
    let symbol = w.func("m", name, "m/a.ucm");
    w.private(&symbol);
    w.summarize(&symbol, statements, &vec![Flow::new(FlowKind::If, 0); ifs]);
    symbol
}

fn calls(w: &mut World, from: &Symbol, to: &Symbol) {
    w.edge(ReferenceKind::Call, from, to);
}

/// The names of the functions that have sole callees.
fn folding(world: &World) -> Vec<String> {
    functions(world, "size(object.sole_callees) > 0")
}

#[test]
fn the_sole_callees_are_held_at_the_function_that_is_none() {
    let mut w = World::default();
    let f = helper(&mut w, "f", 3, 2);
    let h1 = helper(&mut w, "h1", 2, 1);
    let h2 = helper(&mut w, "h2", 4, 0);
    calls(&mut w, &f, &h1);
    calls(&mut w, &h1, &h2);
    assert_eq!(folding(&w), ["f"]);
    assert_eq!(
        functions(
            &w,
            "object.sole_callees.map(h, h.name) == ['h1', 'h2'] && object.sole_callees.map(h, h.metrics.statements).sum() == 6"
        ),
        ["f"]
    );
}

#[test]
fn a_function_without_helpers_has_no_sole_callees() {
    let mut w = World::default();
    let f = helper(&mut w, "f", 3, 2);
    assert_eq!(
        functions(&w, "object.sole_callees == []"),
        [f.name.as_str()]
    );
}

#[test]
fn a_function_called_as_a_method_is_computed_too() {
    let mut w = World::default();
    let f = helper(&mut w, "f", 3, 2);
    assert_eq!(
        functions(&w, "object.metrics.statements == 3"),
        [f.name.as_str()]
    );
}

#[test]
fn a_function_with_two_callers_is_no_sole_callee() {
    let mut w = World::default();
    let f = helper(&mut w, "f", 1, 0);
    let g = helper(&mut w, "g", 1, 0);
    let h = helper(&mut w, "h", 5, 0);
    calls(&mut w, &f, &h);
    calls(&mut w, &g, &h);
    assert!(folding(&w).is_empty());
}

#[test]
fn a_function_used_as_a_value_is_no_sole_callee() {
    let mut w = World::default();
    let f = helper(&mut w, "f", 1, 0);
    let h = helper(&mut w, "h", 5, 0);
    calls(&mut w, &f, &h);
    w.edge(ReferenceKind::Read, &f, &h);
    assert!(folding(&w).is_empty());
}

#[test]
fn a_public_function_is_no_sole_callee() {
    let mut w = World::default();
    let f = helper(&mut w, "f", 1, 0);
    let h = w.func("m", "H", "m/a.ucm");
    calls(&mut w, &f, &h);
    assert!(folding(&w).is_empty());
}

#[test]
fn a_function_that_calls_itself_is_no_sole_callee() {
    let mut w = World::default();
    let f = helper(&mut w, "f", 1, 0);
    let h = helper(&mut w, "h", 5, 0);
    calls(&mut w, &f, &h);
    calls(&mut w, &h, &h);
    assert!(folding(&w).is_empty());
}

#[test]
fn functions_that_call_only_each_other_have_no_sole_callees() {
    let mut w = World::default();
    let a = helper(&mut w, "a", 1, 0);
    let b = helper(&mut w, "b", 2, 0);
    calls(&mut w, &a, &b);
    calls(&mut w, &b, &a);
    assert!(folding(&w).is_empty());
}

#[test]
fn a_call_from_test_code_does_not_count() {
    let mut w = World::default();
    let t = w.func("m", "check", "m/a_test.ucm");
    let h = helper(&mut w, "h", 5, 0);
    calls(&mut w, &t, &h);
    let f = helper(&mut w, "f", 1, 0);
    calls(&mut w, &f, &h);
    assert_eq!(folding(&w), ["f"]);
}

/// A function of module `module` that calls `callee`.
fn caller(w: &mut World, module: &str, file: &str, name: &str, callee: &Symbol) -> Symbol {
    let symbol = w.func(module, name, file);
    w.edge(ReferenceKind::Call, &symbol, callee);
    symbol
}

/// Modules: `crate` with a private `secret`; `crate/tied` that calls it and is
/// called by the parent; `crate/open` that only uses the parent's public
/// `api`; `crate/shared`, which `other` uses as well.
fn family() -> (World, Symbol) {
    let mut w = World::default();
    for path in ["crate", "crate/tied", "crate/open", "crate/shared", "other"] {
        w.module(path, None, None);
    }
    let secret = w.func("crate", "secret", "crate/lib.pyu");
    w.private(&secret);
    let api = w.func("crate", "api", "crate/lib.pyu");
    let tied = caller(&mut w, "crate/tied", "crate/tied/a.pyu", "tie", &secret);
    let open = caller(&mut w, "crate/open", "crate/open/a.pyu", "open", &api);
    let shared = caller(
        &mut w,
        "crate/shared",
        "crate/shared/a.pyu",
        "share",
        &secret,
    );
    for child in [&tied, &open, &shared] {
        caller(
            &mut w,
            "crate",
            "crate/lib.pyu",
            &format!("use_{}", child.name),
            child,
        );
    }
    caller(&mut w, "other", "other/a.pyu", "elsewhere", &shared);
    (w, secret)
}

#[test]
fn only_a_child_the_parent_alone_uses_and_that_reaches_its_private_parts_is_tied() {
    let (w, secret) = family();

    let found = w.messages("design/no-conjoined-modules", json!({}));

    // `open` uses the public `api`, `shared` has a second user, and neither
    // `crate` nor `other` has a parent.
    assert_eq!(
        found,
        [format!(
            "crate/tied and crate share private implementation ({}); merge them, or move what both use behind one owner",
            secret.name
        )]
    );
}
