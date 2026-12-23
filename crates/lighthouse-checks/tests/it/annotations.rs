//! Source annotations, finding identity and finding attributes, through the engine
//! and the Rust provider.

use std::fs;

use lighthouse_engine::{Engine, Run};
use lighthouse_model::Severity;
use lighthouse_spec::Config;

/// Checks a one-file crate with the design and core rules plus `rules`.
pub(crate) fn check(source: &str, rules: &str) -> Run {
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
        "plugins = [{{ id = \"lang-rust\", path = {:?} }}, \"design\", \"core\"]\n\
         extends = [\"core/recommended\"]\n[rules]\n{rules}",
        plugin.to_str().unwrap()
    ))
    .unwrap();
    let mut registry = lighthouse_test_support::registry();
    lighthouse_rpc::register(&mut registry, &config, dir.path(), dir.path(), &[]).unwrap();
    let outcome = Engine::new(
        registry,
        config,
        lighthouse_test_support::bundled(),
        dir.path(),
    )
    .unwrap()
    .check(&[], &[])
    .unwrap();
    assert!(outcome.incomplete.is_empty(), "{:?}", outcome.incomplete);
    outcome
}

pub(crate) const DOC_RULE: &str = "\"design/exported-doc\" = \"warn\"\n";

pub(crate) fn rules_of(outcome: &Run) -> Vec<&str> {
    outcome
        .diagnostics
        .iter()
        .map(|d| d.rule_id.as_str())
        .collect()
}

#[test]
fn an_allow_annotation_suppresses_the_finding_it_is_attached_to() {
    let outcome = check(
        "// lighthouse:disable-next-line design/exported-doc -- documented at its origin\npub fn open() {}\n",
        DOC_RULE,
    );
    assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
    assert_eq!(outcome.suppressed.len(), 1);
    let allowed = &outcome.suppressed[0];
    assert_eq!(allowed.diagnostic.rule_id, "design/exported-doc");
    assert_eq!(
        allowed.suppression.justification,
        "documented at its origin"
    );

    let elsewhere = check(
        "// lighthouse:disable-next-line design/exported-doc -- only the next one\npub fn open() {}\n\npub fn close() {}\n",
        DOC_RULE,
    );
    assert_eq!(rules_of(&elsewhere), ["design/exported-doc"]);
    assert_eq!(elsewhere.diagnostics[0].span.start.line, 4);
    assert_eq!(elsewhere.suppressed.len(), 1);
}

#[test]
fn an_allow_annotation_covers_every_severity_and_names_the_rules_it_does_not_use() {
    let outcome = check(
        "// lighthouse:disable-next-line design/exported-doc, design/no-mutable-globals -- generated\npub fn open() {}\n",
        "\"design/exported-doc\" = \"error\"\n\"design/no-mutable-globals\" = \"warn\"\n",
    );
    assert_eq!(rules_of(&outcome), ["core/no-unused-allow"]);
    assert!(
        outcome.diagnostics[0]
            .message
            .contains("design/no-mutable-globals")
    );
    assert_eq!(outcome.suppressed.len(), 1);
    assert_eq!(outcome.suppressed[0].diagnostic.severity, Severity::Error);
    assert_eq!(outcome.exit_code(false, false), 0);
}

#[test]
fn an_annotation_without_a_reason_is_ignored_and_reported() {
    let outcome = check(
        "// lighthouse:disable-next-line design/exported-doc\npub fn open() {}\n",
        DOC_RULE,
    );
    assert_eq!(
        rules_of(&outcome),
        ["core/allow-reason", "design/exported-doc"]
    );
    assert!(outcome.suppressed.is_empty());
    assert_eq!(outcome.diagnostics[0].severity, Severity::Error);
    assert_eq!(outcome.diagnostics[0].span.start.line, 1);
}

#[test]
fn an_annotation_that_suppresses_nothing_is_reported_as_unused() {
    let outcome = check(
        "// lighthouse:disable-next-line design/exported-doc -- stale\n/// Documented.\npub fn open() {}\n",
        DOC_RULE,
    );
    assert_eq!(rules_of(&outcome), ["core/no-unused-allow"]);
    assert_eq!(outcome.diagnostics[0].severity, Severity::Warn);
    assert!(
        outcome.diagnostics[0]
            .message
            .contains("design/exported-doc")
    );

    let disabled = check(
        "// lighthouse:disable-next-line design/exported-doc -- the rule is off\npub fn open() {}\n",
        "",
    );
    assert_eq!(rules_of(&disabled), ["core/no-unused-allow"]);
}

#[test]
fn prose_mentioning_the_marker_is_not_an_annotation() {
    let outcome = check(
        "// Write lighthouse:disable-next-line design/exported-doc -- why, to allow a finding.\npub fn open() {}\n",
        DOC_RULE,
    );
    assert_eq!(rules_of(&outcome), ["design/exported-doc"]);
    assert!(outcome.suppressed.is_empty());
}

fn banner_in(name: &str) -> String {
    format!("fn {name}() {{\n    // ======== helpers ========\n    let _ = 1;\n}}\n\n")
}

#[test]
fn identical_findings_in_different_symbols_keep_their_fingerprints_when_one_goes() {
    let rules = "\"design/no-noise-comment\" = \"warn\"\n\"core/formatted\" = \"off\"\n";
    let all = check(
        &format!("{}{}{}", banner_in("a"), banner_in("b"), banner_in("c")),
        rules,
    );
    assert_eq!(all.diagnostics.len(), 3, "{:?}", all.diagnostics);
    let fingerprints: Vec<_> = all.diagnostics.iter().map(|d| &d.fingerprint).collect();
    assert_ne!(fingerprints[0], fingerprints[1]);
    assert_ne!(fingerprints[1], fingerprints[2]);
    assert!(all.attributes[fingerprints[1]].get("ordinal").is_none());

    let without_a = check(&format!("{}{}", banner_in("b"), banner_in("c")), rules);
    let remaining: Vec<_> = without_a
        .diagnostics
        .iter()
        .map(|d| &d.fingerprint)
        .collect();
    assert_eq!(remaining, [fingerprints[1], fingerprints[2]]);
}

#[test]
fn identical_findings_in_one_symbol_rest_on_an_ordinal_and_say_so() {
    let outcome = check(
        "fn a() {\n    // ======== helpers ========\n    let _ = 1;\n    // ======== helpers ========\n    let _ = 2;\n}\n",
        "\"design/no-noise-comment\" = \"warn\"\n",
    );
    assert_eq!(outcome.diagnostics.len(), 2);
    for d in &outcome.diagnostics {
        assert_eq!(outcome.attributes[&d.fingerprint]["ordinal"], true);
    }
    assert_ne!(
        outcome.diagnostics[0].fingerprint,
        outcome.diagnostics[1].fingerprint
    );
}

#[test]
fn attributes_describe_the_subject_with_callers_split_and_file_measures() {
    let outcome = check("pub fn open() {}\n", DOC_RULE);
    let attributes = &outcome.attributes[&outcome.diagnostics[0].fingerprint];
    assert_eq!(attributes["language"], "rust");
    assert_eq!(attributes["kind"], "function");
    assert_eq!(attributes["callers_same_module"], 0);
    assert_eq!(attributes["callers_other_module"], 0);

    let long = "// a\n".repeat(5);
    let lines = check(
        &format!("{long}pub fn open() {{}}\n"),
        "\"core/max-lines\" = { level = \"warn\", params = { max = 2 } }\n",
    );
    let finding = lines
        .diagnostics
        .iter()
        .find(|d| d.rule_id == "core/max-lines" && d.file.ends_with("lib.rs"))
        .unwrap();
    let file = &lines.attributes[&finding.fingerprint]["file"];
    assert_eq!(file["lines"], 6);
    assert_eq!(file["path"], "src/lib.rs");
    assert!(file.get("measures").is_none(), "{file}");
}

#[test]
fn a_finding_about_a_symbol_records_its_measures_whatever_the_rules_read() {
    let outcome = check("pub fn open() {}\n", DOC_RULE);

    let attributes = &outcome.attributes[&outcome.diagnostics[0].fingerprint];

    assert_eq!(attributes["measures"]["metrics/function"]["lines"], 1);
}

#[test]
fn outcome_lists_configured_rules_and_the_params_each_finding_ran_with() {
    let outcome = check(
        "pub fn open() {}\n",
        "\"design/exported-doc\" = \"warn\"\n\"core/max-lines\" = { level = \"warn\", params = { max = 1 } }\n",
    );
    assert!(outcome.active.contains(&"design/exported-doc".to_owned()));
    assert!(outcome.active.contains(&"core/max-lines".to_owned()));
    let doc = outcome
        .diagnostics
        .iter()
        .find(|d| d.rule_id == "design/exported-doc")
        .unwrap();
    assert!(outcome.params[&doc.fingerprint].is_empty());
}
