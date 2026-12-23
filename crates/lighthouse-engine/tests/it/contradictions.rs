//! The search for contradictions between rules starts only for a run in
//! which a rule reads `rule.conflicts`.

use std::{
    fs,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use lighthouse_engine::{ContradictionSearch, Engine};
use lighthouse_spec::Config;
use lighthouse_test_support::{bundled, registry};

const READING: &str = "core/no-contradictory-rules";
const NOT_READING: &str = "core/rule-naming";
const CANDIDATES: &str = "core/no-conflicting-rules";

/// An engine over a project that writes one rule of the bundled catalog,
/// with both rules on, searching with a test that counts its questions.
fn engine() -> (Engine, Arc<AtomicUsize>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("rules/design")).unwrap();
    fs::write(
        dir.path().join("rules/design/top-down-order.yaml"),
        "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: design/top-down-order\n",
    )
    .unwrap();
    let config = Config::parse_inline(&format!(
        "plugins = [\"core\"]\n[rules.\"{READING}\"]\nlevel = \"error\"\n[rules.\"{NOT_READING}\"]\nlevel = \"warn\"\n[rules.\"{CANDIDATES}\"]\nlevel = \"warn\"\n"
    ))
    .unwrap();
    let asked = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&asked);
    let search = ContradictionSearch::new(
        Arc::new(bundled().clone()),
        Arc::new(move |rule: &lighthouse_spec::Rule| {
            counted.fetch_add(1, Ordering::SeqCst);
            rule.id().starts_with("design/")
        }),
    );
    let engine = Engine::new(registry(), config, bundled(), dir.path())
        .unwrap()
        .with_contradictions(search);
    (engine, asked, dir)
}

#[test]
fn a_run_without_the_rule_never_starts_the_search() {
    let (engine, asked, _dir) = engine();

    let run = engine.check(&[], &[NOT_READING.to_owned()]).unwrap();

    assert!(run.diagnostics.is_empty());
    assert_eq!(asked.load(Ordering::SeqCst), 0);
}

#[test]
fn a_run_with_the_rule_starts_the_search() {
    let (engine, asked, _dir) = engine();

    let run = engine.check(&[], &[READING.to_owned()]).unwrap();

    assert!(run.diagnostics.is_empty());
    assert!(asked.load(Ordering::SeqCst) > 0);
}

#[test]
fn a_run_with_the_rule_about_declared_conflicts_starts_the_search_too() {
    let (engine, asked, _dir) = engine();

    let run = engine.check(&[], &[CANDIDATES.to_owned()]).unwrap();

    assert!(run.diagnostics.is_empty());
    assert!(asked.load(Ordering::SeqCst) > 0);
}

#[test]
fn engine_with_contradictions_keeps_the_search_it_is_given() {
    let (engine, asked, _dir) = engine();

    let run = engine.check(&[], &[READING.to_owned()]).unwrap();

    assert!(run.notices.is_empty(), "{:?}", run.notices);
    assert!(asked.load(Ordering::SeqCst) > 0);
}

#[test]
fn a_search_that_cannot_be_done_in_full_is_a_notice_naming_the_language_and_why() {
    let (engine, _asked, _dir) = engine();
    let everything = ContradictionSearch::new(Arc::new(bundled().clone()), Arc::new(|_| true));
    let engine = engine.with_contradictions(everything);

    let run = engine.check(&[], &[READING.to_owned()]).unwrap();

    let told = run.notices.iter().any(|n| {
        n.starts_with("the search for contradictions is incomplete: ")
            && n.contains("no renderer for")
    });
    assert!(told, "{:?}", run.notices);
}

#[test]
fn engine_contradictions() {
    let (engine, asked, _dir) = engine();

    let found = engine.contradictions().unwrap();

    assert!(found.found.is_empty(), "{:?}", found.found);
    assert!(asked.load(Ordering::SeqCst) > 0 || found.notices.is_empty());
}

#[test]
fn engine_language_of() {
    let config = Config::parse_inline(&format!(
        "plugins = [{{ id = \"lang-rust\", path = {:?} }}]\n",
        lighthouse_test_support::lang_rust().display().to_string()
    ))
    .unwrap();
    let registry = lighthouse_test_support::pooled(registry, &config)();
    let config = config.enabling(registry.manifests().iter().map(|m| m.id.as_str()));
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(registry, config, bundled(), dir.path()).unwrap();

    assert_eq!(engine.language_of(Path::new("src/lib.rs")), Some("rust"));
    assert_eq!(
        engine.language_of(Path::new("notices.txt")),
        Some("text"),
        "the fallback claims what no language does"
    );
}

#[test]
fn engine_comments() {
    let config = Config::parse_inline(&format!(
        "plugins = [{{ id = \"lang-rust\", path = {:?} }}]\n",
        lighthouse_test_support::lang_rust().display().to_string()
    ))
    .unwrap();
    let registry = lighthouse_test_support::pooled(registry, &config)();
    let config = config.enabling(registry.manifests().iter().map(|m| m.id.as_str()));
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(registry, config, bundled(), dir.path()).unwrap();

    let rust = engine.comments("rust").expect("rust declares comments");

    assert_eq!(rust.line_comment.as_deref(), Some("//"));
    assert!(engine.comments("no-such-language").is_none());
}
