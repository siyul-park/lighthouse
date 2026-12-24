//! `symbol.test_of`: the symbol a test is the owner test of, read as a rule reads
//! it.

use lighthouse_model::ucm::{ReferenceKind, Symbol, SymbolKind};
use serde_json::json;

use crate::{function_attributes::flagged_in, support::World};

const TESTS: &str = ", tests: include";

/// The names of the symbols `name` of `object.test_of` is, for each test of
/// `world`, as `<test> <owned>` pairs for the owners in `owners`; a test with no
/// owner is `<test> -`.
fn owned(world: &World, owners: &[&str]) -> Vec<String> {
    let of = |condition: &str| {
        world.names(
            &flagged_in(
                world,
                "symbol",
                TESTS,
                &format!("object.kind == 'test' && {condition}"),
                &json!({}),
            )
            .into_iter()
            .collect::<Vec<_>>(),
        )
    };
    let mut found: Vec<String> = of("(!has(object.test_of) || object.test_of == null)")
        .into_iter()
        .map(|test| format!("{test} -"))
        .collect();
    for owner in owners {
        found.extend(
            of(&format!(
                "has(object.test_of) && object.test_of != null && object.test_of.name == '{owner}'"
            ))
            .into_iter()
            .map(|test| format!("{test} {owner}")),
        );
    }
    found.sort();
    found
}

/// A world with module `m` declared: tests are found by their modules.
fn module() -> World {
    let mut w = World::default();
    w.module("m", Some("m"), None);
    w
}

fn test(w: &mut World, name: &str, file: &str, uses: &[&Symbol]) -> Symbol {
    let test = w.symbol("m", name, SymbolKind::Test, file);
    w.test_case(&test, uses);
    test
}

#[test]
fn a_test_owns_the_symbol_its_name_says_when_it_uses_it() {
    let mut w = module();
    let get = w.func("m", "Get", "m/a.ucm");
    let put = w.func("m", "Put", "m/a.ucm");
    test(&mut w, "TestGet", "m/a_test.ucm", &[&get]);
    test(&mut w, "TestPut", "m/a_test.ucm", &[]);
    test(&mut w, "TestAll", "m/a_test.ucm", &[&put]);

    assert_eq!(
        owned(&w, &["Get", "Put"]),
        ["TestAll -", "TestGet Get", "TestPut -"]
    );
}

#[test]
fn a_use_of_a_member_of_a_type_is_a_use_of_the_type() {
    let mut w = module();
    let store = w.symbol("m", "Store", SymbolKind::Type, "m/a.ucm");
    let get = w.member(&store, "Get", SymbolKind::Method, "m/a.ucm");
    test(&mut w, "TestStore", "m/a_test.ucm", &[&get]);

    assert_eq!(owned(&w, &["Store"]), ["TestStore Store"]);
}

#[test]
fn of_several_owners_the_one_in_the_paired_file_is_taken() {
    // A function and a method of the type of the same spelling: the name
    // `TestStore_Get` names both the method and the function `Store_Get`.
    let mut w = module();
    let store = w.symbol("m", "Store", SymbolKind::Type, "m/a.ucm");
    let method = w.member(&store, "Get", SymbolKind::Method, "m/a.ucm");
    let function = w.func("m", "Store_Get", "m/b.ucm");
    test(
        &mut w,
        "TestStore_Get",
        "m/b_test.ucm",
        &[&method, &function],
    );

    assert_eq!(
        owned(&w, &["Get", "Store_Get"]),
        ["TestStore_Get Store_Get"]
    );
}

#[test]
fn of_several_owners_elsewhere_the_first_by_id_is_taken() {
    let mut w = module();
    let function = w.func("m", "Store_Get", "m/b.ucm");
    let store = w.symbol("m", "Store", SymbolKind::Type, "m/a.ucm");
    let method = w.member(&store, "Get", SymbolKind::Method, "m/a.ucm");
    test(
        &mut w,
        "TestStore_Get",
        "m/c_test.ucm",
        &[&function, &method],
    );

    assert_eq!(owned(&w, &["Get", "Store_Get"]), ["TestStore_Get Get"]);
}

#[test]
fn a_type_of_generated_or_test_code_is_not_owned_through_a_member() {
    let mut w = module();
    let generated = w.symbol("m", "Gen", SymbolKind::Type, "m/gen.ucm");
    w.files.insert("m/gen.ucm".to_owned(), true);
    let made = w.member(&generated, "Run", SymbolKind::Method, "m/a.ucm");
    let fake = w.symbol("m", "Fake", SymbolKind::Type, "m/fake_test.ucm");
    let faked = w.member(&fake, "Run", SymbolKind::Method, "m/a.ucm");
    test(&mut w, "TestGen", "m/a_test.ucm", &[&made]);
    test(&mut w, "TestFake", "m/a_test.ucm", &[&faked]);

    assert_eq!(owned(&w, &["Gen", "Fake"]), ["TestFake -", "TestGen -"]);
}

#[test]
fn an_owner_elsewhere_is_taken_unless_the_test_uses_its_own_source_file() {
    let mut w = module();
    let get = w.func("m", "Get", "m/a.ucm");
    test(&mut w, "TestGet", "m/b_test.ucm", &[&get]);
    assert_eq!(owned(&w, &["Get"]), ["TestGet Get"]);

    let mut w = module();
    let get = w.func("m", "Get", "m/a.ucm");
    let other = w.func("m", "other", "m/b.ucm");
    test(&mut w, "TestGet", "m/b_test.ucm", &[&get, &other]);
    assert_eq!(owned(&w, &["Get"]), ["TestGet -"]);
}

#[test]
fn generated_and_test_code_is_owned_by_no_test() {
    let mut w = module();
    let generated = w.func("m", "Gen", "m/gen.ucm");
    w.files.insert("m/gen.ucm".to_owned(), true);
    let helper = w.func("m", "Help", "m/help_test.ucm");
    test(&mut w, "TestGen", "m/a_test.ucm", &[&generated]);
    test(&mut w, "TestHelp", "m/a_test.ucm", &[&helper]);

    assert_eq!(owned(&w, &[]), ["TestGen -", "TestHelp -"]);
}

#[test]
fn a_snake_case_test_owns_the_function_it_names() {
    let mut w = module();
    let get = w.func("m", "get", "m/a.pyu");
    let t = w.symbol("m", "test_get", SymbolKind::Test, "m/a_pytest.pyu");
    w.edge(ReferenceKind::Call, &t, &get);

    assert_eq!(owned(&w, &["get"]), ["test_get get"]);
}

#[test]
fn a_test_of_an_ancestor_module_owns_when_the_convention_says_so() {
    let mut w = module();
    w.module("m/sub", Some("sub"), None);
    w.module("m[test]", Some("m_test"), Some("m"));
    let get = w.func("m/sub", "Get", "m/sub/a.ucm");
    let t = w.symbol("m[test]", "TestGet", SymbolKind::Test, "m/a_test.ucm");
    w.test_case(&t, &[&get]);
    assert_eq!(owned(&w, &["Get"]), ["TestGet -"]);

    w.naming = Some(json!({ "ancestors": true }));
    assert_eq!(owned(&w, &["Get"]), ["TestGet Get"]);
}
