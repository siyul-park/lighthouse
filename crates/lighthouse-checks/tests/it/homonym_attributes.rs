//! `symbol.homonyms`, and what `design/consistent-terms` makes of it.

use lighthouse_checks::Checks;
use lighthouse_model::ucm::SymbolKind;
use serde_json::json;

use crate::{
    func_attributes::flagged,
    support::{Subject, World},
};

/// `Account` in five modules: two public in production, one private, one of
/// test code and one in generated code; and a public `Ledger` of one module.
fn accounts() -> World {
    let mut w = World::default();
    for (module, file) in [
        ("a", "a/a.ucm"),
        ("b", "b/b.ucm"),
        ("c", "c/c.ucm"),
        ("d", "d/d_test.ucm"),
        ("e", "e/e.ucm"),
    ] {
        w.symbol(module, "Account", SymbolKind::Type, file);
    }
    let private = w.symbols[2].clone();
    w.private(&private);
    w.files.insert("e/e.ucm".to_owned(), true);
    w.symbol("a", "Ledger", SymbolKind::Type, "a/a.ucm");
    w.func("b", "Ledger", "b/b.ucm");
    w
}

#[test]
fn homonyms_are_every_other_type_and_interface_of_the_name() {
    let count = |condition: &str| flagged(&accounts(), "symbol", condition, &json!({})).len();

    // The test file and the generated one are no subjects of the check.
    assert_eq!(
        count("object.kind == 'type' && size(object.homonyms) == 4"),
        3
    );
    assert_eq!(
        count("object.homonyms.exists(h, h.visibility == 'private')"),
        2,
        "a private one is stated, for who asks"
    );
    assert_eq!(
        count("object.name == 'Ledger' && size(object.homonyms) > 0"),
        0
    );
}

#[test]
fn consistent_terms_asks_about_public_production_types_of_other_modules() {
    let catalog = lighthouse_test_support::bundled();
    let design = Checks::new(&lighthouse_test_support::composition(), "design", catalog).unwrap();
    let subject = Subject {
        plugin: &design,
        id: "design",
    };

    let found: Vec<(String, String)> = accounts()
        .candidates(catalog, &[(&subject, "design/consistent-terms")])
        .into_iter()
        .map(|d| (d.file.to_string_lossy().into_owned(), d.message))
        .collect();

    let also = |module: &str| {
        format!(
            "Account is also exported by {module}::Account#type; review whether it names the same concept"
        )
    };
    assert_eq!(
        found,
        [
            ("a/a.ucm".to_owned(), also("b")),
            ("b/b.ucm".to_owned(), also("a")),
        ]
    );
}
