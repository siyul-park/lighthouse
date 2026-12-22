//! `symbol.constructs` and the `design/constructor` attribute, read as a rule
//! reads them.

use lighthouse_model::ucm::{Symbol, SymbolKind, TypeRef};
use serde_json::json;

use crate::{func_attributes::flagged, support::World};

/// The names of the functions of `world` for which `condition` holds.
fn found(world: &World, condition: &str) -> Vec<String> {
    let found: Vec<_> = flagged(world, "function", condition, &json!({}))
        .into_iter()
        .collect();
    world.names(&found)
}

/// Makes `function` construct, returning `ty`.
fn returns(w: &mut World, function: &Symbol, ty: &Symbol) {
    let summary = w
        .summaries
        .iter_mut()
        .find(|s| s.symbol == function.id)
        .unwrap();
    summary.constructs = true;
    summary.signature.results.push(TypeRef {
        text: ty.name.clone(),
        symbol: Some(ty.id.qualified().to_owned()),
        exported: None,
    });
}

#[test]
fn a_function_constructs_as_its_provider_states() {
    let mut w = World::default();
    let server = w.symbol("m", "Server", SymbolKind::Type, "m/a.ucm");
    let make = w.func("m", "make", "m/a.ucm");
    w.func("m", "run", "m/a.ucm");
    returns(&mut w, &make, &server);

    assert_eq!(found(&w, "object.constructs"), ["make"]);
}

#[test]
fn a_constructor_builds_the_type_it_returns() {
    let mut w = World::default();
    let program = w.symbol("m", "Program", SymbolKind::Type, "m/a.ucm");
    let new = w.func("m", "New", "m/a.ucm");
    returns(&mut w, &new, &program);

    assert_eq!(
        found(
            &w,
            "object.constructor.named && object.constructor.type == 'Program'"
        ),
        ["New"]
    );
}

#[test]
fn a_name_says_the_type_as_the_file_declares_it_or_a_method_names_it() {
    let mut w = World::default();
    let server = w.symbol("m", "server", SymbolKind::Type, "m/a.ucm");
    w.func("m", "newServer", "m/a.ucm");
    w.func("m", "newClient", "m/a.ucm");
    let elsewhere = w.symbol("m", "pool", SymbolKind::Type, "m/b.ucm");
    w.member(&elsewhere, "run", SymbolKind::Method, "m/a.ucm");
    w.func("m", "newPool", "m/a.ucm");
    let _ = server;

    assert_eq!(
        found(&w, "object.constructor.type == 'server'"),
        ["newServer"]
    );
    assert_eq!(
        found(&w, "object.constructor.type == 'Client'"),
        ["newClient"]
    );
    assert_eq!(found(&w, "object.constructor.type == 'pool'"), ["newPool"]);
}

#[test]
fn a_type_of_another_file_is_read_as_the_name_says_it() {
    let mut w = World::default();
    w.symbol("m", "server", SymbolKind::Type, "m/b.ucm");
    w.func("m", "newServer", "m/a.ucm");

    assert_eq!(
        found(&w, "object.constructor.type == 'Server'"),
        ["newServer"]
    );
}

#[test]
fn a_constructor_without_a_name_to_read_builds_its_owner_else_itself() {
    let mut w = World::default();
    let server = w.symbol("m", "Server", SymbolKind::Type, "m/a.ucm");
    w.member(&server, "New", SymbolKind::Method, "m/a.ucm");
    w.func("m", "new", "m/a.ucm");

    assert_eq!(found(&w, "object.constructor.type == 'Server'"), ["New"]);
    assert_eq!(found(&w, "object.constructor.type == 'new'"), ["new"]);
}

#[test]
fn a_function_that_neither_constructs_nor_is_named_so_builds_nothing() {
    let mut w = World::default();
    w.func("m", "newton", "m/a.ucm");
    w.func("m", "run", "m/a.ucm");

    assert_eq!(
        found(
            &w,
            "!object.constructor.named && object.constructor.type == ''"
        ),
        ["newton", "run"]
    );
}

#[test]
fn a_project_names_its_own_constructors() {
    let mut w = World::default();
    w.func("m", "MakeServer", "m/a.ucm");
    w.func("m", "NewServer", "m/a.ucm");
    w.attributes = Some(json!({ "design/constructor": { "prefixes": ["Make"] } }));

    assert_eq!(found(&w, "object.role == 'constructor'"), ["MakeServer"]);
}

#[test]
fn a_prefix_names_a_constructor_only_as_a_whole_word() {
    let mut w = World::default();
    for name in ["New", "NewStore", "new_in", "New2", "Newton", "newline"] {
        w.func("m", name, "m/a.ucm");
    }

    assert_eq!(
        found(&w, "object.constructor.named"),
        ["New", "NewStore", "new_in", "New2"]
    );
}
