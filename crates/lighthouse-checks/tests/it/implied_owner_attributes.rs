//! The `design/implied-owner` attribute, read as a rule reads it.

use lighthouse_model::ucm::{ReferenceKind, Symbol, SymbolKind};
use serde_json::json;

use crate::{func_attributes::flagged, support::World};

/// The names of the functions of `world` for which `condition` holds.
fn found(world: &World, condition: &str) -> Vec<String> {
    let found: Vec<_> = flagged(world, "function", condition, &json!({}))
        .into_iter()
        .collect();
    world.names(&found)
}

const IMPLIED: &str = "object.implied_owner != null";

/// A type `name`, a method `run` of it that calls `helper`, a private free
/// function.
fn called(w: &mut World, name: &str) -> (Symbol, Symbol, Symbol) {
    let owner = w.symbol("m", name, SymbolKind::Type, "m/a.ucm");
    let method = w.member(&owner, "run", SymbolKind::Method, "m/a.ucm");
    let helper = w.func("m", "helper", "m/a.ucm");
    w.private(&helper);
    w.edge(ReferenceKind::Call, &method, &helper);
    (owner, method, helper)
}

#[test]
fn a_helper_that_takes_the_type_of_its_callers_is_its_method_in_all_but_name() {
    let mut w = World::default();
    let (server, _, helper) = called(&mut w, "Server");
    w.takes(&helper, &server);

    assert_eq!(
        found(
            &w,
            "object.implied_owner != null && object.implied_owner.name == 'Server' \
             && object.implied_owner.id == 'm::Server#type' && object.implied_owner.taken"
        ),
        ["helper"]
    );
}

#[test]
fn a_helper_that_uses_a_member_of_the_type_is_one_too() {
    let mut w = World::default();
    let (server, _, helper) = called(&mut w, "Server");
    let port = w.member(&server, "port", SymbolKind::Field, "m/a.ucm");
    w.edge(ReferenceKind::Read, &helper, &port);

    assert_eq!(
        found(
            &w,
            "object.implied_owner != null && object.implied_owner.used && !object.implied_owner.taken"
        ),
        ["helper"]
    );
}

#[test]
fn a_helper_that_neither_takes_nor_uses_the_type_is_no_method_of_it() {
    let mut w = World::default();
    called(&mut w, "Server");

    assert!(found(&w, IMPLIED).is_empty());
}

#[test]
fn callers_of_two_types_or_a_free_caller_imply_no_owner() {
    let mut w = World::default();
    let (server, _, helper) = called(&mut w, "Server");
    w.takes(&helper, &server);
    let client = w.symbol("m", "Client", SymbolKind::Type, "m/a.ucm");
    let send = w.member(&client, "send", SymbolKind::Method, "m/a.ucm");
    w.edge(ReferenceKind::Call, &send, &helper);
    assert!(found(&w, IMPLIED).is_empty(), "two types");

    let mut w = World::default();
    let (server, _, helper) = called(&mut w, "Server");
    w.takes(&helper, &server);
    let main = w.func("m", "start", "m/a.ucm");
    w.edge(ReferenceKind::Call, &main, &helper);
    assert!(found(&w, IMPLIED).is_empty(), "a free caller");
}

#[test]
fn a_test_caller_does_not_count() {
    let mut w = World::default();
    w.files.insert("m/a_test.ucm".to_owned(), false);
    let (server, _, helper) = called(&mut w, "Server");
    w.takes(&helper, &server);
    let check = w.func("m", "check", "m/a_test.ucm");
    w.edge(ReferenceKind::Call, &check, &helper);

    assert_eq!(found(&w, IMPLIED), ["helper"]);
}

#[test]
fn an_owner_the_project_does_not_declare_is_implied_by_taking_it_only() {
    let mut w = World::default();
    let (foreign, _, helper) = called(&mut w, "External");
    let port = w.member(&foreign, "port", SymbolKind::Method, "m/a.ucm");
    w.edge(ReferenceKind::Call, &helper, &port);
    // The type is written as the owner but declared nowhere.
    let at = w.symbols.iter().position(|s| s.id == foreign.id).unwrap();
    w.symbols.remove(at);
    w.places.remove(at);
    assert!(found(&w, IMPLIED).is_empty(), "used");

    w.takes(&helper, &foreign);
    assert_eq!(found(&w, IMPLIED), ["helper"], "taken");
}
