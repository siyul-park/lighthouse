//! The vocabulary the ordering checks share, as the natives tell it: what a
//! declaration is, who owns a member and what follows what in a file.

use lighthouse_model::ucm::{MODULE_BODY, SymbolId, SymbolKind};
use serde_json::json;

use crate::{
    rules::local,
    support::{Subject, World, at},
};

/// What a probe over every symbol of `world` says of each: its name, whether it
/// is a declaration, its owner and the name of the one after it.
fn told(world: &World) -> Vec<String> {
    let plugin = local(
        "symbol",
        "select: symbol\nwhere: 'true'\nmessage: \"{{ object.name }} {{ object.declaration }} [{{ object.owner_key }}] {{ object.next == null ? '' : object.next.name }}\"",
    )
    .unwrap();
    let subject = Subject {
        plugin: &plugin,
        id: "local",
    };
    let mut told = world.messages_in(&subject, "local/probe", json!({}));
    told.sort();
    told
}

#[test]
fn a_declaration_is_followed_by_the_next_of_its_module_in_source_order() {
    let mut w = World::default();
    let store = w.symbol("m", "Store", SymbolKind::Type, "m/a.ucm");
    w.member(&store, "id", SymbolKind::Field, "m/a.ucm");
    w.func("m/inner", "Nested", "m/a.ucm");
    w.func("m", "Open", "m/a.ucm");
    w.func("m", "Get", "m/a.ucm");

    assert_eq!(
        told(&w),
        [
            "Get true [] ",
            "Nested true [] ",
            "Open true [] Get",
            "Store true [] Open",
            "id false [m::Store#type] ",
        ]
    );
}

#[test]
fn the_declarations_of_a_test_file_are_all_in_source_order() {
    let mut w = World::default();
    let late = w.func("m", "late", "m/a_test.ucm");
    let case = w.func("m", "TestLate", "m/a_test.ucm");
    let early = w.func("m", "early", "m/a_test.ucm");
    for (symbol, line) in [(&late, 9), (&case, 5), (&early, 2)] {
        let place = w.places.iter_mut().find(|p| p.symbol == symbol.id);
        place.unwrap().span = at(line);
    }

    assert_eq!(
        told(&w),
        [
            "TestLate true [] late",
            "early true [] TestLate",
            "late true [] ",
        ]
    );
}

#[test]
fn a_member_is_owned_by_its_type_or_the_written_path_of_its_id() {
    let mut w = World::default();
    let store = w.symbol("m", "Store", SymbolKind::Type, "m/a.ucm");
    w.member(&store, "Get", SymbolKind::Method, "m/a.ucm");
    w.func("m", "Put", "m/a.ucm");
    let elsewhere = w.symbols.last_mut().unwrap();
    elsewhere.kind = SymbolKind::Method;
    elsewhere.id = SymbolId::parse("m::Other::Put#method").unwrap();
    let id = elsewhere.id.clone();
    w.places.last_mut().unwrap().symbol = id;

    assert_eq!(
        told(&w),
        [
            "Get true [m::Store#type] Put",
            "Put true [m::Other] ",
            "Store true [] Get",
        ]
    );
}

#[test]
fn a_field_a_member_of_an_interface_and_a_module_body_are_no_declarations() {
    let mut w = World::default();
    let store = w.symbol("m", "Store", SymbolKind::Type, "m/a.ucm");
    let reader = w.symbol("m", "Reader", SymbolKind::Interface, "m/a.ucm");
    w.member(&store, "id", SymbolKind::Field, "m/a.ucm");
    w.member(&reader, "Read", SymbolKind::Method, "m/a.ucm");
    w.func("m", MODULE_BODY, "m/a.ucm");

    let told = told(&w);

    for (name, is_declaration) in [
        ("Store", true),
        ("Reader", true),
        ("id", false),
        ("Read", false),
        (MODULE_BODY, false),
    ] {
        let said = format!("{name} {is_declaration} ");
        assert!(told.iter().any(|line| line.starts_with(&said)), "{told:?}");
    }
}
