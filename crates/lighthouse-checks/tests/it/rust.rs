//! The bundled rules through the Rust provider. That their Rust examples pass
//! is `rule test`'s to say, which the gate runs.

use std::{fs, path::Path};

use lighthouse_engine::Engine;
use lighthouse_model::Fingerprint;
use lighthouse_plugin::Registry;
use lighthouse_spec::Config;

fn config() -> Config {
    let plugin = lighthouse_test_support::lang_rust();
    Config::parse_inline(&format!(
        "plugins = [{{ id = \"lang-rust\", path = {:?} }}]",
        plugin.to_str().unwrap()
    ))
    .unwrap()
}

fn registry() -> Registry {
    let mut registry = lighthouse_test_support::registry();
    let config = config();
    lighthouse_rpc::register(&mut registry, &config, Path::new("."), Path::new("."), &[]).unwrap();
    registry
}

#[test]
fn the_design_rules_have_rust_examples() {
    let catalog = lighthouse_test_support::bundled();
    for id in [
        "design/complexity",
        "design/exported-doc",
        "design/no-redundant-symbol",
    ] {
        let rule = catalog.rule(id).unwrap();
        let rust: Vec<_> = rule
            .examples
            .iter()
            .filter(|e| e.language == "rust")
            .collect();
        assert!(
            rust.iter()
                .any(|e| e.kind == lighthouse_spec::ExampleKind::Valid)
                && rust
                    .iter()
                    .any(|e| e.kind == lighthouse_spec::ExampleKind::Invalid),
            "{id} lacks a valid and an invalid Rust example"
        );
    }
}

/// A rule that lists languages owes no example to another one, and one that
/// lists none has examples that run in any language (`text`).
#[test]
fn a_language_a_rule_does_not_list_asks_nothing_of_it() {
    let catalog = lighthouse_test_support::bundled();
    let failures = crate::support::tester(registry, catalog)
        .language("cobol")
        .check_all();
    assert!(failures.is_empty(), "{failures:?}");
    assert!(
        catalog
            .rules()
            .filter(|d| d.automated() && !d.languages.is_empty())
            .all(|d| !d.applies_to("cobol"))
    );
}

/// Fingerprints of the `design/exported-doc` findings of a one-file crate,
/// keyed by message.
fn exported_doc_findings(source: &str) -> Vec<(String, Fingerprint)> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("src/lib.rs"), source).unwrap();
    let plugin = lighthouse_test_support::lang_rust();
    let config = Config::parse_inline(&format!(
        "plugins = [{{ id = \"lang-rust\", path = {:?} }}, \"design\"]\n[rules]\n\"design/exported-doc\" = \"warn\"\n",
        plugin.to_str().unwrap()
    ))
    .unwrap();
    let mut registry = lighthouse_test_support::registry();
    lighthouse_rpc::register(&mut registry, &config, dir.path(), dir.path(), &[]).unwrap();
    let engine = Engine::new(
        registry,
        config,
        lighthouse_test_support::bundled(),
        dir.path(),
    )
    .unwrap();
    let outcome = engine.check(&[], &[]).unwrap();
    assert!(outcome.incomplete.is_empty(), "{:?}", outcome.incomplete);
    outcome
        .diagnostics
        .into_iter()
        .map(|d| (d.message, d.fingerprint))
        .collect()
}

#[test]
fn fingerprints_differ_between_symbols() {
    let found = exported_doc_findings("pub fn open() {}\n\npub fn close() {}\n");
    assert_ne!(found[0].1, found[1].1);
}
