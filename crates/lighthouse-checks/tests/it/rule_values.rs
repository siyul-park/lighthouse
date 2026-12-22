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

const CONJOINED: &str = "design/no-conjoined-modules";
const CARGO: &str = "[package]\nname = \"sample\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";

/// The findings of a crate whose root is `lib` and whose module `part` is `part`,
/// with the `others` beside them.
fn conjoined(lib: &str, part: &str, others: &[(&str, &str)]) -> Vec<Found> {
    let mut files = vec![
        ("Cargo.toml", CARGO),
        ("src/lib.rs", lib),
        ("src/part.rs", part),
    ];
    files.extend_from_slice(others);
    findings(CONJOINED, &files)
}

const ROOT: &str =
    "mod part;\n\nfn secret() -> i32 { 1 }\n\npub fn run() -> i32 { part::work() }\n";
const PART: &str = "pub fn work() -> i32 { super::secret() + 1 }\n";

#[test]
fn a_parent_and_the_child_that_only_it_uses_share_private_members() {
    let found = conjoined(ROOT, PART, &[]);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(
        found[0].2,
        "part and sample share private implementation (secret); merge them, or move what both use behind one owner"
    );
    assert_eq!(
        found[0].3,
        json!({ "kind": "conjoined", "parent": "sample", "reaches": ["sample::secret#function"] })
    );
}

#[test]
fn a_reached_method_is_named_by_itself_and_fields_are_reached_too() {
    let lib = "mod part;\n\npub struct S { f: i32 }\n\nimpl S {\n    fn m(&self) -> i32 { self.f }\n}\n\npub fn run(s: S) -> i32 { part::work(s) }\n";
    let part = "pub fn work(s: super::S) -> i32 { s.m() + s.f }\n";
    let found = conjoined(lib, part, &[]);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(
        found[0].3["reaches"],
        json!(["sample::S::f#field", "sample::S::m#method"])
    );
    assert!(found[0].2.contains("(f);"), "{}", found[0].2);
    let found = conjoined(lib, "pub fn work(s: super::S) -> i32 { s.m() }\n", &[]);
    assert!(found[0].2.contains("(m);"), "{found:#?}");
}

#[test]
fn a_second_user_of_the_child_unties_it() {
    let lib = "mod other;\nmod part;\n\nfn secret() -> i32 { 1 }\n\npub fn run() -> i32 { part::work() + other::more() }\n";
    let other = "pub fn more() -> i32 { crate::part::work() }\n";
    assert_eq!(conjoined(lib, PART, &[("src/other.rs", other)]), []);
}

#[test]
fn a_test_that_uses_the_child_is_no_second_user() {
    let other = "#[test]\nfn works() {\n    assert_eq!(sample::part::work(), 2);\n}\n";
    let lib = "pub mod part;\n\nfn secret() -> i32 { 1 }\n\npub fn run() -> i32 { part::work() }\n";
    assert_eq!(conjoined(lib, PART, &[("tests/works.rs", other)]).len(), 1);
}

#[test]
fn a_parent_that_does_not_call_the_child_is_not_tied_to_it() {
    let lib = "pub mod part;\n\nfn secret() -> i32 { 1 }\n\npub fn run() -> i32 { secret() }\n";
    assert_eq!(conjoined(lib, PART, &[]), []);
}

const OWNER: &str = "testing/owner-file";

fn test_of(name: &str, package: &str) -> String {
    format!("package {package}\n\nimport \"testing\"\n\nfunc {name}(t *testing.T) {{}}\n")
}

#[test]
fn a_test_file_named_after_no_source_file_of_its_directory_is_unpaired() {
    let test = test_of("TestA", "p_test");
    let found = findings(
        OWNER,
        &[
            ("go.mod", "module example.com/app\n"),
            ("p/p.go", "package p\n"),
            ("p/helpers_test.go", &test),
            // Named after the source file of its directory, from the external
            // test package.
            ("p/p_test.go", &test_of("TestB", "p_test")),
            // No source file to be named after.
            ("examples/anything_test.go", &test_of("TestC", "examples")),
            // Platform variants share a stem, and so does their test file.
            ("asm/enter_arm64.go", "package asm\n"),
            ("asm/enter_other.go", "//go:build !arm64\n\npackage asm\n"),
            ("asm/enter_test.go", &test_of("TestD", "asm")),
            ("asm/bench_test.go", &test_of("TestE", "asm")),
        ],
    );
    assert_eq!(
        messages(&found),
        ["test file p/helpers_test.go has no source file helpers.go"],
        "{found:#?}"
    );
}

#[test]
fn a_warm_run_follows_the_source_files_of_the_directory() {
    let dir = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[
            ("go.mod", "module example.com/app\n"),
            ("p/p.go", "package p\n"),
            ("p/helpers_test.go", &test_of("TestA", "p")),
        ],
    );
    let run = || report(dir.path(), OWNER, Some(cache.path())).len();
    assert_eq!(run(), 1);
    write(dir.path(), &[("p/helpers.go", "package p\n")]);
    assert_eq!(run(), 0);
    fs::remove_file(dir.path().join("p/helpers.go")).unwrap();
    assert_eq!(run(), 1);
}
