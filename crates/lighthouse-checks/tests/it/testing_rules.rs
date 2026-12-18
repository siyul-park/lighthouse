//! The test-contract rules over synthetic projects.

use crate::support::{Subject, World};
use lighthouse_checks::Checks;
use lighthouse_model::ucm::{ReferenceKind, Resolution, Symbol, SymbolKind, TestStyle, Visibility};
use serde_json::{Value, json};

const EXTERNAL: &str = "testing/public-boundary";
const MISSING: &str = "testing/no-missing-owner";
const DUPLICATE: &str = "testing/no-duplicate-owner";

fn check(w: &World, rule: &str, options: Value) -> Vec<(String, u32)> {
    let testing = Checks::new(
        &lighthouse_test_support::composition(),
        "testing",
        lighthouse_test_support::bundled(),
    )
    .unwrap();
    w.check_in(
        &Subject {
            plugin: &testing,
            id: "testing",
        },
        rule,
        options,
    )
}

/// What `testing/no-duplicate-owner` reports: a symbol with more than one owner test.
fn duplicates(w: &World, options: Value) -> Vec<(String, u32)> {
    check(w, DUPLICATE, options)
}

/// A package `m` with public `Get` and `Put`, an external test module `m[test]`
/// and the given tests, each calling the named symbol.
fn package(tests: &[(&str, Option<&str>)]) -> (World, Vec<Symbol>) {
    let mut w = World::default();
    w.module("m", Some("m"), None);
    w.module("m[test]", Some("m_test"), Some("m"));
    let get = w.func("m", "Get", "m/a.ucm");
    let put = w.func("m", "Put", "m/a.ucm");
    let mut made = vec![get.clone(), put.clone()];
    for (name, calls) in tests {
        let test = w.symbol("m[test]", name, SymbolKind::Test, "m/a_test.ucm");
        let target = match *calls {
            Some("Get") => Some(&get),
            Some("Put") => Some(&put),
            _ => None,
        };
        if let Some(target) = target {
            w.edge(ReferenceKind::Call, &test, target);
        }
        w.test_case(&test, &target.into_iter().collect::<Vec<_>>());
        made.push(test);
    }
    (w, made)
}

#[test]
fn missing_owner_flags_a_public_symbol_no_test_touches() {
    let (w, _) = package(&[("TestGet", Some("Get"))]);
    assert_eq!(w.names(&check(&w, MISSING, json!({}))), ["Put"]);
}

#[test]
fn missing_owner_accepts_a_named_owner_or_a_test_that_uses_the_symbol() {
    let (w, _) = package(&[("TestGet", None), ("TestPutFlow", Some("Put"))]);
    assert!(check(&w, MISSING, json!({})).is_empty());
}

#[test]
fn missing_owner_judges_only_modules_with_tests_and_public_symbols() {
    let mut w = World::default();
    w.module("m", None, None);
    w.func("m", "Get", "m/a.ucm");
    assert!(check(&w, MISSING, json!({})).is_empty(), "no tests at all");

    let (mut w, made) = package(&[("TestGet", Some("Get"))]);
    let put = made[1].clone();
    w.private(&put);
    assert!(check(&w, MISSING, json!({})).is_empty(), "private symbol");
    w.symbols
        .iter_mut()
        .find(|s| s.id == put.id)
        .unwrap()
        .visibility = Visibility::Internal;
    assert!(
        check(&w, MISSING, json!({ "include_internal": false })).is_empty(),
        "internal when the option is off"
    );
    assert_eq!(
        w.names(&check(&w, MISSING, json!({ "include_internal": true }))),
        ["Put"]
    );
}

#[test]
fn missing_owner_counts_a_member_use_for_its_type_and_exempts_hooks() {
    let (mut w, _) = package(&[("TestGet", None)]);
    let ty = w.symbol("m", "Store", SymbolKind::Type, "m/a.ucm");
    let method = w.member(&ty, "Load", SymbolKind::Method, "m/a.ucm");
    w.member(&ty, "String", SymbolKind::Method, "m/a.ucm");
    let found = w.names(&check(&w, MISSING, json!({})));
    assert_eq!(found, ["Put", "Store", "Load"]);
    let test = w
        .symbols
        .iter()
        .find(|s| s.name == "TestGet")
        .unwrap()
        .clone();
    w.edge(ReferenceKind::Call, &test, &method);
    let found = w.names(&check(&w, MISSING, json!({})));
    assert_eq!(
        found,
        ["Put"],
        "Store is tested through Load; String is a hook"
    );
}

#[test]
fn duplicate_owner_flags_variants_of_one_symbol() {
    let (mut w, _) = package(&[
        ("TestGet", None),
        ("TestGet_Missing", None),
        ("TestPut", None),
    ]);
    assert_eq!(w.names(&duplicates(&w, json!({}))), ["Get"]);
    w.naming = Some(json!({ "variants": false }));
    let exact_only = duplicates(&w, json!({}));
    assert!(exact_only.is_empty());
}

#[test]
fn duplicate_owner_judges_internal_symbols_only_when_asked() {
    let (mut w, made) = package(&[("TestGet", None), ("TestGet_Missing", None)]);
    let get = made[0].clone();
    w.symbols
        .iter_mut()
        .find(|s| s.id == get.id)
        .unwrap()
        .visibility = Visibility::Internal;
    assert!(
        duplicates(&w, json!({ "include_internal": false })).is_empty(),
        "internal when the option is off"
    );
    assert_eq!(
        w.names(&duplicates(&w, json!({ "include_internal": true }))),
        ["Get"]
    );
}

#[test]
fn duplicate_owner_lets_a_longer_name_belong_to_the_method() {
    let mut w = World::default();
    w.module("m", None, None);
    w.module("m[test]", None, Some("m"));
    let ty = w.symbol("m", "Store", SymbolKind::Type, "m/a.ucm");
    w.member(&ty, "Get", SymbolKind::Method, "m/a.ucm");
    for name in ["TestStore", "TestStore_Get", "TestStore_Get_Missing"] {
        let test = w.symbol("m[test]", name, SymbolKind::Test, "m/a_test.ucm");
        w.test_case(&test, &[]);
    }
    let found = w.names(&duplicates(&w, json!({})));
    assert_eq!(found, ["Get"], "Store has one owner; Get has two");
}

#[test]
fn duplicate_owner_reads_snake_case_names() {
    let mut w = World::default();
    w.module("c", None, None);
    w.module("c[test:a]", None, Some("c"));
    w.module("c[test:b]", None, Some("c"));
    w.func("c", "parse_header", "c/a.ucm");
    for module in ["c[test:a]", "c[test:b]"] {
        let test = w.symbol(module, "parse_header", SymbolKind::Test, "c/tests/a.ucm");
        w.test_case(&test, &[]);
    }
    w.naming = Some(json!({ "prefix": "", "snakeCase": true, "variants": false }));
    assert_eq!(w.names(&duplicates(&w, json!({}))), ["parse_header"]);
}

/// A package with a private function reached by a test file of the package.
fn internal(external: bool) -> World {
    let mut w = World::default();
    w.module("m", None, None);
    let test_module = if external { "m[test]" } else { "m" };
    if external {
        w.module("m[test]", None, Some("m"));
    }
    let hidden = w.func("m", "hidden", "m/a.ucm");
    w.private(&hidden);
    let test = w.symbol(test_module, "TestHidden", SymbolKind::Test, "m/a_test.ucm");
    w.edge(ReferenceKind::Call, &test, &hidden);
    w
}

#[test]
fn external_flags_an_internal_test_file_that_reaches_private_symbols() {
    let w = internal(false);
    assert_eq!(
        check(&w, EXTERNAL, json!({})),
        [("m/a_test.ucm".to_owned(), 2)]
    );
}

#[test]
fn external_accepts_external_packages_and_public_use() {
    assert!(check(&internal(true), EXTERNAL, json!({})).is_empty());

    let mut w = internal(false);
    let hidden = w.symbols[0].clone();
    w.symbols[0].visibility = Visibility::Public;
    let _ = hidden;
    assert!(
        check(&w, EXTERNAL, json!({})).is_empty(),
        "only public symbols used"
    );
}

#[test]
fn missing_owner_exempts_data_types_and_trait_impl_methods() {
    let (mut w, _) = package(&[("TestGet", Some("Get")), ("TestPut", Some("Put"))]);
    let data = w.symbol("m", "Data", SymbolKind::Type, "m/a.ucm");
    w.member(&data, "field", SymbolKind::Field, "m/a.ucm");
    let object = w.symbol("m", "Object", SymbolKind::Type, "m/a.ucm");
    let mut via_trait = w.member(&object, "fmt", SymbolKind::Method, "m/a.ucm");
    via_trait.id = lighthouse_model::ucm::SymbolId::new(
        "m",
        &["Object", "Display"],
        "fmt",
        SymbolKind::Method,
    );
    *w.symbols.last_mut().unwrap() = via_trait.clone();
    w.summarize(&via_trait, 1, &[]);
    w.implement(&via_trait.id);
    let found = w.names(&check(&w, MISSING, json!({})));
    assert_eq!(
        found,
        ["Object"],
        "Data has no methods; fmt is a trait impl"
    );
    let all = w.names(&check(&w, MISSING, json!({ "include_data_types": true })));
    assert_eq!(all, ["Data", "Object"]);
}

/// A crate `c` with a private submodule `c::sub` that declares `parse`, and an
/// integration-test module of the crate root with the named tests.
fn crate_with_submodule(tests: &[&str]) -> (World, Symbol) {
    let mut w = World::default();
    w.module("c", None, None);
    w.module("c/sub", None, None);
    w.module("c[test:api]", None, Some("c"));
    let parse = w.func("c/sub", "parse", "c/sub.ucm");
    for name in tests {
        let test = w.symbol("c[test:api]", name, SymbolKind::Test, "c/tests/api.ucm");
        w.test_case(&test, &[]);
    }
    (w, parse)
}

/// The crate with the naming convention of Rust.
fn rust_crate(tests: &[&str]) -> (World, Symbol) {
    let (mut w, parse) = crate_with_submodule(tests);
    w.naming =
        Some(json!({ "prefix": "", "snakeCase": true, "variants": false, "ancestors": true }));
    (w, parse)
}

#[test]
fn missing_owner_credits_integration_tests_of_the_crate_root_to_its_submodules() {
    let (w, _) = rust_crate(&["parse"]);
    assert!(check(&w, MISSING, json!({})).is_empty());
    let (w, _) = rust_crate(&["other"]);
    assert_eq!(w.names(&check(&w, MISSING, json!({}))), ["parse"]);
}

#[test]
fn missing_owner_accepts_a_heuristic_reference_from_test_code() {
    let (mut w, parse) = rust_crate(&["other"]);
    let test = w
        .symbols
        .iter()
        .find(|s| s.name == "other")
        .unwrap()
        .clone();
    w.edge(ReferenceKind::Read, &test, &parse);
    w.references.last_mut().unwrap().resolution = Resolution::Heuristic;
    assert!(check(&w, MISSING, json!({})).is_empty());
}

#[test]
fn missing_owner_credits_ancestor_tests_only_when_asked() {
    let (mut w, _) = rust_crate(&["parse"]);
    w.naming =
        Some(json!({ "prefix": "", "snakeCase": true, "variants": false, "ancestors": false }));
    assert_eq!(w.names(&check(&w, MISSING, json!({}))), ["parse"]);
}

#[test]
fn duplicate_owner_keeps_names_within_one_module() {
    let (mut w, _) = rust_crate(&["parse"]);
    w.naming = Some(json!({ "prefix": "", "snakeCase": true, "variants": false }));
    assert!(duplicates(&w, json!({})).is_empty());
}

/// A package `module` of two functions, `names` in the order `src` declares
/// them, and its test module: the tests named in `order` each call the
/// function they are named after.
fn tested_pair(w: &mut World, module: &str, names: [&str; 2], files: [&str; 2], order: [&str; 2]) {
    let test_module = format!("{module}[test]");
    w.module(module, Some(module), None);
    w.module(&test_module, Some(&test_module), Some(module));
    let targets: Vec<Symbol> = names.iter().map(|n| w.func(module, n, files[0])).collect();
    for name in order {
        let test = w.symbol(&test_module, name, SymbolKind::Test, files[1]);
        let target = &targets[usize::from(!name.ends_with(names[0]))];
        w.edge(ReferenceKind::Call, &test, target);
        w.test_case(&test, &[target]);
    }
}

#[test]
fn file_layout_judges_each_test_by_the_naming_of_its_own_language() {
    let mut w = World::default();
    tested_pair(
        &mut w,
        "g",
        ["Get", "Put"],
        ["g/a.ucm", "g/a_test.ucm"],
        ["TestPut", "TestGet"],
    );
    tested_pair(
        &mut w,
        "p",
        ["get", "put"],
        ["p/a.pyu", "p/a_pytest.pyu"],
        ["test_put", "test_get"],
    );

    // The index of owner tests is built once per run, by whichever file is
    // checked first: every run answers alike.
    for run in 0..8 {
        let mut found = check(&w, "testing/file-layout", json!({}));
        found.sort();
        let files: Vec<&str> = found.iter().map(|(file, _)| file.as_str()).collect();
        assert_eq!(files, ["g/a_test.ucm", "p/a_pytest.pyu"], "run {run}");
    }
}

const STYLE: &str = "testing/consistent-case-style";

/// The tests `testing/consistent-case-style` suspects, by name, in a world
/// of `tests`: a test, the name of its owner (a class or a `describe`) and its
/// case style.
fn mixed(tests: &[(&str, Option<&str>, TestStyle)]) -> Vec<String> {
    let mut w = World::default();
    w.module("m", Some("m"), None);
    w.module("m[test]", Some("m_test"), Some("m"));
    let mut owners: Vec<Symbol> = Vec::new();
    for (name, owner, style) in tests {
        let test = match owner {
            None => w.symbol("m[test]", name, SymbolKind::Test, "m/a_test.ucm"),
            Some(owner) => {
                let owner = match owners.iter().find(|o| o.name == *owner) {
                    Some(found) => found.clone(),
                    None => {
                        let made = w.symbol("m[test]", owner, SymbolKind::Type, "m/a_test.ucm");
                        owners.push(made.clone());
                        made
                    }
                };
                w.member(&owner, name, SymbolKind::Test, "m/a_test.ucm")
            }
        };
        w.test_case(&test, &[]);
        w.test_style(&test, *style);
    }
    let testing = Checks::new(
        &lighthouse_test_support::composition(),
        "testing",
        lighthouse_test_support::bundled(),
    )
    .unwrap();
    let subject = Subject {
        plugin: &testing,
        id: "testing",
    };
    let mut names: Vec<String> = w
        .candidates(lighthouse_test_support::bundled(), &[(&subject, STYLE)])
        .iter()
        .filter_map(|d| d.message.split(' ').next().map(str::to_owned))
        .collect();
    names.sort();
    names
}

#[test]
fn style_mix_suspects_tests_of_both_styles_at_one_level() {
    use TestStyle::{Scenario, Table};
    let suspected = mixed(&[("plain", None, Scenario), ("cases", None, Table)]);
    assert_eq!(suspected, ["cases", "plain"]);
    let in_a_class = mixed(&[
        ("plain", Some("Group"), Scenario),
        ("cases", Some("Group"), Table),
    ]);
    assert_eq!(in_a_class, ["cases", "plain"]);
}

#[test]
fn style_mix_does_not_mix_the_tests_of_different_owners() {
    use TestStyle::{Scenario, Table};
    let apart = mixed(&[
        ("plain", Some("First"), Scenario),
        ("cases", Some("Second"), Table),
    ]);
    assert!(apart.is_empty(), "{apart:?}");
    let beside_a_class = mixed(&[("plain", None, Scenario), ("cases", Some("Group"), Table)]);
    assert!(beside_a_class.is_empty(), "{beside_a_class:?}");
}
