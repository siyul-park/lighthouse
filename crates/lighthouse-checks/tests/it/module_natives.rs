//! The `imports` and `tests` of a module, read by cel checks over a synthetic
//! project.

use lighthouse_model::ucm::SymbolKind;
use serde_json::json;

use crate::{function_attributes::flagged, support::World};

/// The first files of the modules of `world` for which `condition` holds.
fn modules(world: &World, condition: &str) -> Vec<String> {
    flagged(world, "module", condition, &json!({}))
        .into_iter()
        .map(|(file, _)| file)
        .collect()
}

/// `crate` (two files' imports), a child `crate/a`, and the test modules of
/// `crate` and of `other`.
fn project() -> World {
    let mut w = World::default();
    for (module, file) in [
        ("crate", "crate/lib.ucm"),
        ("crate/a", "crate/a/a.ucm"),
        ("other", "other/o.ucm"),
        ("lone", "lone/l.ucm"),
    ] {
        w.module(module, Some(module), None);
        w.func(module, "f", file);
    }
    w.import("crate", "z/lib");
    w.import("crate", "a/lib");
    w.import("crate", "z/lib");
    w.import("other", "crate");
    for (test_module, tested, file) in [
        ("crate[test]", "crate", "crate/lib_test.ucm"),
        ("other[test]", "other", "other/o_test.ucm"),
    ] {
        w.module(test_module, Some(test_module), Some(tested));
        let test = w.symbol(test_module, "TestF", SymbolKind::Test, file);
        w.test_case(&test, &[]);
    }
    w
}

#[test]
fn the_imports_of_a_module_are_its_distinct_import_paths_ascending() {
    let w = project();
    assert_eq!(
        modules(&w, "object.imports == ['a/lib', 'z/lib']"),
        ["crate/lib.ucm"]
    );
    assert_eq!(modules(&w, "object.imports == ['crate']"), ["other/o.ucm"]);
    assert_eq!(
        modules(&w, "object.path == 'lone' && object.imports == []"),
        ["lone/l.ucm"]
    );
}

#[test]
fn the_tests_of_a_module_are_the_modules_testing_it_or_one_that_holds_it() {
    let w = project();
    assert_eq!(
        modules(&w, "object.tests == ['crate[test]']"),
        ["crate/a/a.ucm", "crate/lib.ucm"],
        "a child is tested by the tests of the module that holds it"
    );
    assert_eq!(
        modules(
            &w,
            "object.path == 'other' && object.tests == ['other[test]']"
        ),
        ["other/o.ucm"]
    );
    assert_eq!(
        modules(&w, "object.path == 'lone' && object.tests == []"),
        ["lone/l.ucm"]
    );
}
