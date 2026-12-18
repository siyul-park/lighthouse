//! Where the findings of a `reference` rule go: every source module is
//! judged, and a finding is reported at the identifier of the reference.

use crate::{
    rules::{found, local, scoped},
    support::{Subject, World},
};
use lighthouse_checks::Checks;
use lighthouse_model::ucm::{ReferenceKind, SymbolKind};
use serde_json::json;

const IMPORTS_INFRA: &str = "select: reference\nwhere: 'object.kind == \"import\" && object.to.module == \"infra\"'\nmessage: 'imports infra'";

/// A project with a module `infra` that declares a function.
fn world() -> World {
    let mut w = World::default();
    w.module("infra", None, None);
    w.func("infra", "Save", "infra/a.ucm");
    w
}

fn imports_infra(scope: &str) -> Checks {
    local(scope, IMPORTS_INFRA).unwrap()
}

fn imports_infra_in(tests: &str) -> Checks {
    let scope = format!("{{ subject: reference, tests: {tests} }}");
    scoped(&scope, IMPORTS_INFRA).unwrap()
}

#[test]
fn an_import_of_a_module_without_symbols_is_judged_at_its_site() {
    let mut w = world();
    w.module("root", None, None);
    w.import_in("root/lib.ucm", "root", "infra", Some(7));
    let found = found(&imports_infra("reference"), &w);
    assert_eq!(found, [("root/lib.ucm".to_owned(), 7)]);
}

#[test]
fn a_reference_of_a_symbol_is_reported_at_its_site() {
    let plugin = local(
        "reference",
        "select: reference\nwhere: 'object.kind == \"call\"'\nmessage: 'calls'",
    )
    .unwrap();
    let mut w = world();
    let run = w.func("domain", "Run", "domain/a.ucm");
    let save = w.func("infra", "Other", "infra/a.ucm");
    w.edge_at(ReferenceKind::Call, &run, &save, 12);
    assert_eq!(found(&plugin, &w), [("domain/a.ucm".to_owned(), 12)]);
}

#[test]
fn an_import_from_a_test_file_is_out_of_a_scope_that_excludes_tests() {
    let mut w = world();
    w.module("root", None, None);
    w.import_in("root/lib_test.ucm", "root", "infra", Some(2));
    assert!(found(&imports_infra_in("exclude"), &w).is_empty());
    assert_eq!(
        found(&imports_infra_in("include"), &w),
        [("root/lib_test.ucm".to_owned(), 2)]
    );
}

#[test]
fn layers_report_a_forbidden_import_of_a_root_that_declares_nothing() {
    let mut w = World::default();
    for path in ["app", "infra/db"] {
        w.module(path, None, None);
    }
    w.symbol("infra/db", "db", SymbolKind::Function, "infra/db/a.ucm");
    w.import_in("app/lib.ucm", "app", "infra/db", Some(3));
    let options = json!({ "forbidden": [{ "from": "app", "to": "infra/**" }] });
    assert_eq!(
        w.check("design/layers", options),
        [("app/lib.ucm".to_owned(), 3)]
    );
}

#[test]
fn the_id_of_a_reference_counts_the_equal_ones_of_its_holder_and_a_module_holds_by_its_file() {
    let plugin = local(
        "reference",
        "select: reference\nwhere: 'true'\nmessage: '{{ object.id }}'",
    )
    .unwrap();
    let mut w = world();
    w.module("root", None, None);
    w.import_in("root/lib.ucm", "root", "infra", Some(1));
    w.import_in("root/lib.ucm", "root", "infra", Some(4));
    let run = w.func("root", "Run", "root/lib.ucm");
    let save = w.func("infra", "Other", "infra/a.ucm");
    w.edge_at(ReferenceKind::Call, &run, &save, 6);
    w.edge_at(ReferenceKind::Call, &run, &save, 8);
    let subject = Subject {
        plugin: &plugin,
        id: "local",
    };
    let mut ids = w.messages_in(&subject, "local/probe", json!({}));
    ids.sort();
    assert_eq!(
        ids,
        [
            "root/lib.ucm#import#infra#1",
            "root/lib.ucm#import#infra#2",
            "root::Run#function#call#infra::Other#1",
            "root::Run#function#call#infra::Other#2",
        ]
        .map(String::from)
    );
}
