//! The findings, messages and evidence of the bundled rules whose values are
//! computed in the rule that reads them, over real sources.

use std::{fs, path::Path};

use lighthouse_engine::Engine;
use lighthouse_spec::Config;
use serde_json::{Value, json};

/// A finding: its file, line, message and evidence.
type Found = (String, u32, String, Value);

fn config() -> Config {
    let plugins: Vec<String> = [
        ("lang-go", lighthouse_test_support::lang_go()),
        ("lang-rust", Some(lighthouse_test_support::lang_rust())),
        (
            "lang-typescript",
            lighthouse_test_support::lang_typescript(),
        ),
        ("lang-python", lighthouse_test_support::lang_python()),
    ]
    .into_iter()
    .filter_map(|(id, path)| Some(format!("{{ id = \"{id}\", path = {:?} }}", path?.to_str()?)))
    .collect();
    Config::parse_inline(&format!(
        "plugins = [{}, \"design\", \"testing\"]\nextends = [\"design/recommended\", \"testing/recommended\"]\n",
        plugins.join(", ")
    ))
    .unwrap()
}

fn write(root: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

/// What `rule` reports of the project under `root`, with the result cache at
/// `cache` when given.
fn report(root: &Path, rule: &str, cache: Option<&Path>) -> Vec<Found> {
    let config = config();
    let mut registry = lighthouse_test_support::registry();
    lighthouse_rpc::register(&mut registry, &config, Path::new("."), Path::new("."), &[]).unwrap();
    let mut engine =
        Engine::new(registry, config, lighthouse_test_support::bundled(), root).unwrap();
    if let Some(dir) = cache {
        engine = engine.with_cache(dir.to_path_buf(), u64::MAX);
    }
    let run = engine.check(&[], &[rule.to_owned()]).unwrap();
    assert!(run.incomplete.is_empty(), "{:?}", run.incomplete);
    let mut found: Vec<Found> = run
        .diagnostics
        .into_iter()
        .map(|d| {
            (
                d.file.to_string_lossy().into_owned(),
                d.span.start.line,
                d.message,
                d.evidence,
            )
        })
        .collect();
    found.sort_by_key(|f| (f.0.clone(), f.1, f.2.clone()));
    found
}

fn findings(rule: &str, files: &[(&str, &str)]) -> Vec<Found> {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), files);
    report(dir.path(), rule, None)
}

fn messages(found: &[Found]) -> Vec<&str> {
    found.iter().map(|f| f.2.as_str()).collect()
}

const DETACHED: &str = "design/no-detached-comment";

#[test]
fn a_banner_is_comment_lines_of_rules_and_region_marks_only() {
    let source = "package sample\n\n// ----------\n\nfunc A() {}\n\n// MARK: x\n\nfunc B() {}\n\n/* ==== */\n\nfunc C() {}\n\n// ---- helpers ----\n\nfunc D() {}\n\n// #region one\n\nfunc E() {}\n\n// =====\n// #endregion\n\nfunc F() {}\n\n// ====\n// text\n\nfunc G() {}\n";
    let found = findings(
        DETACHED,
        &[("go.mod", "module example.com/app\n"), ("p.go", source)],
    );
    let lines: Vec<u32> = found.iter().map(|f| f.1).collect();
    // The `*/` of a block comment is no part of a rule line.
    assert_eq!(lines, [11, 15, 28], "{found:#?}");
    assert_eq!(
        found[1].2,
        "comment above D is separated from it by 1 blank line(s)"
    );
    assert_eq!(found[1].3["comment"], json!("// ---- helpers ----"));
}

const QUALIFIER: &str = "design/no-redundant-qualifier";

/// The message of the qualifier finding of an exported type `symbol` in a Go
/// package of the directory `dir` whose clause names it `package`.
fn qualified(dir: &str, package: &str, symbol: &str) -> Vec<String> {
    let path = format!("{dir}/a.go");
    let source = format!("package {package}\n\ntype {symbol} struct{{}}\n");
    findings(
        QUALIFIER,
        &[("go.mod", "module example.com/app\n"), (&path, &source)],
    )
    .into_iter()
    .map(|f| f.2)
    .collect()
}

fn repeats(name: &str, module: &str) -> Vec<String> {
    vec![format!(
        "type {name} repeats its module name `{module}`; callers already write it"
    )]
}

#[test]
fn a_name_repeats_the_words_of_its_module_name_however_the_module_is_spelled() {
    for (module, symbol) in [
        ("HTTPServer", "HTTPServerOptions"),
        ("aBCd", "A_BCdOptions"),
        ("_x_", "XOptions"),
        ("v2Beta", "V2BetaOptions"),
        ("snake_case", "SnakeCaseOptions"),
    ] {
        assert_eq!(
            qualified("p", module, symbol),
            repeats(symbol, module),
            "{module}"
        );
    }
}

#[test]
fn the_declared_name_is_asked_before_the_last_segment_of_the_path() {
    assert_eq!(
        qualified("my-mod", "other", "MyModOptions"),
        repeats("MyModOptions", "my-mod")
    );
    assert_eq!(
        qualified("my-mod", "other", "OtherOptions"),
        repeats("OtherOptions", "other")
    );
    assert_eq!(
        qualified("my-mod", "other", "Options"),
        Vec::<String>::new()
    );
}
