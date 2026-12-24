//! `symbol.users`, the `definition` of a written type, `symbol.optional` and the
//! `design/parameter-object` attribute, read as a rule reads them.

use lighthouse_model::ucm::{ReferenceKind, Symbol, SymbolKind, TypeRef};
use serde_json::json;

use crate::{function_attributes::flagged, support::World};

const TAKEN: &str = "object.params.exists(p, p.definition != null && p.definition.parameter_object != null && p.definition.parameter_object.function == object.id)";

/// The names of the `select` subjects of `world` for which `condition` holds.
fn found(world: &World, select: &str, condition: &str) -> Vec<String> {
    let found: Vec<_> = flagged(world, select, condition, &json!({}))
        .into_iter()
        .collect();
    world.names(&found)
}

/// A type `name` of kind `kind` with three fields.
fn record(w: &mut World, name: &str, kind: SymbolKind) -> Symbol {
    let record = w.symbol("m", name, kind, "m/a.ucm");
    for field in ["a", "b", "c"] {
        w.member(&record, field, SymbolKind::Field, "m/a.ucm");
    }
    record
}

/// `build`, the one function that takes a `Request`.
fn requested() -> (World, Symbol, Symbol) {
    let mut w = World::default();
    let request = record(&mut w, "Request", SymbolKind::Type);
    let build = w.func("m", "build", "m/a.ucm");
    w.takes(&build, &request);
    (w, request, build)
}

#[test]
fn a_type_only_one_function_takes_is_its_parameter_object() {
    let (w, ..) = requested();
    assert_eq!(found(&w, "function", TAKEN), ["build"]);
}

#[test]
fn a_type_of_a_file_no_rule_judges_is_read_too() {
    let mut w = World::default();
    w.files.insert("m/a_test.ucm".to_owned(), true);
    let fixture = w.symbol("m", "Fixture", SymbolKind::Type, "m/a_test.ucm");
    w.member(&fixture, "a", SymbolKind::Field, "m/a_test.ucm");
    let build = w.func("m", "build", "m/a.ucm");
    w.takes(&build, &fixture);
    assert_eq!(found(&w, "function", TAKEN), ["build"]);
}

#[test]
fn an_options_interface_is_one_too() {
    let mut w = World::default();
    let options = record(&mut w, "Options", SymbolKind::Interface);
    let build = w.func("m", "build", "m/a.ucm");
    w.takes(&build, &options);
    assert_eq!(found(&w, "function", TAKEN), ["build"]);
}

#[test]
fn a_type_taken_twice_by_one_function_is_still_its_own() {
    let (mut w, request, build) = requested();
    w.takes(&build, &request);
    assert_eq!(found(&w, "function", TAKEN), ["build"]);
}

#[test]
fn a_second_taker_makes_it_no_parameter_object() {
    let (mut w, request, _) = requested();
    let other = w.func("m", "other", "m/a.ucm");
    w.takes(&other, &request);
    assert!(found(&w, "function", TAKEN).is_empty());
}

#[test]
fn a_taker_that_names_the_type_through_an_alias_counts() {
    let (mut w, request, _) = requested();
    let other = w.func("m", "other", "m/a.ucm");
    // The signature resolves the alias; the body holds no use of the type.
    w.takes(&other, &request);
    w.references.pop();
    assert!(found(&w, "function", TAKEN).is_empty());
    assert_eq!(
        found(
            &w,
            "symbol",
            "object.name == 'Request' && object.users.filter(u, u.takes).size() == 2"
        ),
        ["Request"]
    );
}

#[test]
fn a_type_with_a_method_or_with_no_field_is_none() {
    let (mut w, request, _) = requested();
    w.member(&request, "run", SymbolKind::Method, "m/a.ucm");
    assert!(found(&w, "function", TAKEN).is_empty());

    let mut w = World::default();
    let empty = w.symbol("m", "Empty", SymbolKind::Type, "m/a.ucm");
    let build = w.func("m", "build", "m/a.ucm");
    w.takes(&build, &empty);
    assert!(found(&w, "function", TAKEN).is_empty());
}

#[test]
fn its_users_are_what_touches_it_or_a_field_outside_tests() {
    let (mut w, request, build) = requested();
    let caller = w.func("m", "caller", "m/a.ucm");
    w.edge(ReferenceKind::Call, &caller, &build);
    w.edge(ReferenceKind::Read, &caller, &request);
    let test = w.func("m", "check", "m/a_test.ucm");
    w.edge(ReferenceKind::Read, &test, &request);
    let other = w.func("m", "elsewhere", "m/a.ucm");
    let field = w.symbols.iter().find(|s| s.name == "b").unwrap().clone();
    w.edge(ReferenceKind::Read, &other, &field);
    assert_eq!(
        found(
            &w,
            "symbol",
            &format!(
                "object.name == 'Request' && object.parameter_object.users == ['{}', '{}']",
                caller.id.as_str(),
                other.id.as_str()
            )
        ),
        ["Request"]
    );
}

#[test]
fn users_are_who_uses_a_declaration_ascending() {
    let mut w = World::default();
    let used = w.func("m", "used", "m/a.ucm");
    let b = w.func("m", "b", "m/a.ucm");
    let a = w.func("m", "a", "m/a_test.ucm");
    w.edge(ReferenceKind::Call, &b, &used);
    w.edge(ReferenceKind::Read, &a, &used);
    w.edge(ReferenceKind::Call, &used, &used);
    assert_eq!(
        found(
            &w,
            "symbol",
            &format!(
                "object.users.map(u, u.id) == ['{}', '{}'] && object.users.map(u, u.test) == [true, false] && object.users.map(u, u.caller) == [false, true] && object.users.all(u, !u.takes)",
                a.id.as_str(),
                b.id.as_str()
            )
        ),
        ["used"]
    );
}

#[test]
fn a_written_type_has_the_definition_it_names() {
    let (mut w, _, build) = requested();
    let summary = w
        .summaries
        .iter_mut()
        .find(|s| s.symbol == build.id)
        .unwrap();
    // A slice names nothing; a foreign type names what the project lacks.
    for (text, symbol) in [("[]Request", None), ("io.Reader", Some("io::Reader"))] {
        summary.signature.params.push(TypeRef {
            text: text.to_owned(),
            symbol: symbol.map(str::to_owned),
            exported: None,
        });
    }
    assert_eq!(
        found(
            &w,
            "function",
            "object.params.map(p, p.definition == null ? '' : p.definition.name) == ['Request', '', '']"
        ),
        ["build"]
    );
}

#[test]
fn a_field_that_may_be_left_out_is_optional() {
    let (mut w, ..) = requested();
    w.symbols
        .iter_mut()
        .find(|s| s.name == "b")
        .unwrap()
        .optional = true;
    assert_eq!(found(&w, "symbol", "object.optional"), ["b"]);
}
