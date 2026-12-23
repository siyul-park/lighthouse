//! The findings, messages and evidence of the bundled rules whose values are
//! computed in the rule that reads them, over real sources.

use std::{fs, path::Path};

use lighthouse_engine::Engine;
use lighthouse_spec::Config;
use serde_json::{Value, json};

/// Leaves a test of Go sources where no Go toolchain runs, as `go.rs` does.
macro_rules! needs_go {
    () => {
        if lighthouse_test_support::lang_go().is_none() {
            return;
        }
    };
}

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
    needs_go!();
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
    needs_go!();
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
    needs_go!();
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
    needs_go!();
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
            // Only the suffix of the file name names a test file: a directory
            // may end in it too.
            ("pkg_test.go/enter_arm64.go", "package pkg\n"),
            (
                "pkg_test.go/enter_other.go",
                "//go:build !arm64\n\npackage pkg\n",
            ),
            ("pkg_test.go/enter_other_test.go", &test_of("TestF", "pkg")),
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
    needs_go!();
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

const RESPONSIBILITY: &str = "design/single-responsibility";

fn cohesion(source: &str) -> Vec<String> {
    findings(
        RESPONSIBILITY,
        &[("Cargo.toml", CARGO), ("src/lib.rs", source)],
    )
    .into_iter()
    .map(|f| f.2)
    .collect()
}

/// A type of two groups of methods, `extra` in its `impl` and `after` the
/// `impl`.
fn store(extra: &str, after: &str) -> String {
    format!(
        "pub struct Store {{\n    a: Vec<i32>,\n    b: Vec<i32>,\n}}\n\nimpl Store {{\n    pub fn add_item(&mut self, x: i32) {{ self.a.push(x) }}\n    pub fn count_items(&self) -> usize {{ self.a.len() }}\n    pub fn add_name(&mut self, x: i32) {{ self.b.push(x) }}\n    pub fn count_names(&self) -> usize {{ self.b.len() }}\n{extra}}}\n{after}"
    )
}

fn split(groups: &str) -> Vec<String> {
    let count = groups.split(" | ").count();
    vec![format!(
        "Store's methods form {count} unrelated groups ({groups}); split Store along them"
    )]
}

#[test]
fn methods_that_share_no_field_and_no_call_are_groups_the_largest_first() {
    assert_eq!(
        cohesion(&store("", "")),
        split("add_item, count_items | add_name, count_names")
    );
    let third = "    pub fn last_name(&self) -> Option<&i32> { self.b.last() }\n";
    assert_eq!(
        cohesion(&store(third, "")),
        split("add_name, count_names, last_name | add_item, count_items")
    );
}

#[test]
fn a_method_that_touches_nothing_is_no_group() {
    let stateless = "    pub fn version() -> i32 { 1 }\n";
    assert_eq!(
        cohesion(&store(stateless, "")),
        split("add_item, count_items | add_name, count_names")
    );
}

#[test]
fn a_method_that_implements_a_contract_joins_no_groups() {
    let display = "\nimpl std::fmt::Display for Store {\n    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {\n        write!(f, \"{}{}\", self.a.len(), self.b.len())\n    }\n}\n";
    assert_eq!(
        cohesion(&store("", display)),
        split("add_item, count_items | add_name, count_names")
    );
}

#[test]
fn an_interface_is_one_group() {
    let source = "pub trait Store {\n    fn add_item(&mut self);\n    fn count_items(&self);\n    fn add_name(&mut self);\n    fn count_names(&self);\n}\n";
    assert_eq!(cohesion(source), Vec::<String>::new());
}

#[test]
fn a_call_that_can_only_be_guessed_joins_methods() {
    let calling = "    pub fn sync(&self) -> usize { self.b.len() }\n    pub fn flush(&self) -> usize {\n        let other = peer();\n        other.sync();\n        self.a.len()\n    }\n";
    let apart = store(calling, "");
    let joined = cohesion(&apart);
    assert_eq!(joined, Vec::<String>::new(), "{joined:?}");
}

#[test]
fn a_method_whose_only_tie_is_to_itself_is_no_group() {
    let recursive = "    pub fn walk(n: u32) { if n > 0 { Self::walk(n - 1) } }\n";
    assert_eq!(
        cohesion(&store(recursive, "")),
        split("add_item, count_items | add_name, count_names")
    );
}

#[test]
fn a_call_joins_methods_and_a_field_one_method_uses_is_a_group_in_go_too() {
    needs_go!();
    let go = |methods: &str| {
        let source = format!(
            "package sample\n\ntype Store struct {{\n\titems []int\n\tnames []string\n}}\n\nfunc (s *Store) Add(x int) {{ s.items = append(s.items, x) }}\n\nfunc (s *Store) Sum() int {{ return len(s.items) }}\n\n{methods}"
        );
        let files = [("go.mod", "module example.com/app\n"), ("p.go", &source)];
        findings(RESPONSIBILITY, &files)
    };
    let apart = go(
        "func (s *Store) Name() string { return s.names[0] }\n\nfunc (s *Store) Put(x int) { s.Add(x) }\n",
    );
    assert_eq!(
        messages(&apart),
        ["Store's methods form 2 unrelated groups (Add, Put, Sum | Name); split Store along them"],
        "{apart:#?}"
    );
    let joined = go(
        "func (s *Store) Name() string { return s.names[s.Sum()] }\n\nfunc (s *Store) Put(x int) { s.Add(x) }\n",
    );
    assert_eq!(joined, []);
}

#[test]
fn a_type_of_too_many_public_methods_is_named_first_and_the_rest_are_counted() {
    let methods: String = (0..11)
        .map(|i| format!("    pub fn m{i}(&self) -> i32 {{ self.a }}\n"))
        .collect();
    let display = "\nimpl std::fmt::Display for Big {\n    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {\n        write!(f, \"{}\", self.a)\n    }\n}\n";
    let source = format!(
        "pub struct Big {{\n    a: i32,\n}}\n\nimpl Big {{\n{methods}}}\n{display}\n{}",
        store("", "")
    );
    let found = findings(
        RESPONSIBILITY,
        &[("Cargo.toml", CARGO), ("src/lib.rs", &source)],
    );
    assert_eq!(
        messages(&found),
        [
            "Big has 11 public methods (max 10): review whether it has several responsibilities; split by responsibility (+1 more types)"
        ],
        "{found:#?}"
    );
    assert_eq!(found[0].1, 1);
    assert_eq!(
        found[0].3,
        json!({ "kind": "members", "types": ["sample::Big#type", "sample::Store#type"] })
    );
}

const FILE: &str = "design/owner-file";

/// The `share` of the finding of the method `own` of `Store`, declared away
/// from it in a file that also declares `extra`, and whose root declares
/// `outside`; `None` when the file is the type's own.
fn share(own: &str, extra: &str, outside: &str) -> Option<f64> {
    let lib = format!("mod store;\nmod total;\n{outside}");
    let total = format!(
        "use crate::store::Store;\n\nimpl Store {{\n    pub fn total(&self) -> i32 {{ {own} }}\n}}\n\n{extra}\npub fn one() -> i32 {{ 1 }}\npub fn two() -> i32 {{ 2 }}\npub fn three() -> i32 {{ 3 }}\npub fn four() -> i32 {{ 4 }}\npub fn five() -> i32 {{ 5 }}\npub fn six() -> i32 {{ 6 }}\n"
    );
    let found = findings(
        FILE,
        &[
            ("Cargo.toml", CARGO),
            ("src/lib.rs", &lib),
            ("src/store.rs", "pub struct Store;\n"),
            ("src/total.rs", &total),
        ],
    );
    assert!(found.len() <= 1, "{found:#?}");
    found.first().map(|f| f.3["share"].as_f64().unwrap())
}

#[test]
fn the_helpers_only_the_types_methods_reach_count_toward_it() {
    let one = "fn helper() -> i32 { 1 }\n";
    assert_eq!(share("helper()", one, ""), Some(2.0 / 8.0));
    let chain = "fn helper() -> i32 { deeper() }\nfn deeper() -> i32 { 1 }\n";
    assert_eq!(share("helper()", chain, ""), Some(3.0 / 9.0));
    let both = "fn helper() -> i32 { shared() }\nfn other() -> i32 { shared() }\nfn shared() -> i32 { 1 }\n";
    assert_eq!(share("helper() + other()", both, ""), Some(4.0 / 10.0));
}

#[test]
fn a_function_something_else_uses_is_no_helper() {
    let by_function = "fn helper() -> i32 { 1 }\npub fn also() -> i32 { helper() }\n";
    assert_eq!(share("helper()", by_function, ""), Some(1.0 / 9.0));
    let outside = "pub(crate) fn peek() -> i32 { crate::total::helper() }\n";
    let visible = "pub(super) fn helper() -> i32 { 1 }\n";
    assert_eq!(share("helper()", visible, outside), Some(1.0 / 8.0));
    let by_dead = "fn helper() -> i32 { 1 }\nfn unused() -> i32 { helper() }\n";
    assert_eq!(share("helper()", by_dead, ""), Some(1.0 / 9.0));
}

#[test]
fn a_ring_of_helpers_nothing_of_the_type_calls_is_not_reached() {
    let ring = "fn ping(n: i32) -> i32 { pong(n) }\nfn pong(n: i32) -> i32 { ping(n) }\n";
    assert_eq!(share("1", ring, ""), Some(1.0 / 9.0));
}

#[test]
fn a_helper_that_a_ring_nothing_enters_calls_is_not_the_types_own() {
    let ring = "fn helper() -> i32 { 1 }\nfn ping(n: i32) -> i32 { pong(n) + helper() }\nfn pong(n: i32) -> i32 { ping(n) }\n";
    assert_eq!(share("helper()", ring, ""), Some(1.0 / 10.0));
}

#[test]
fn a_private_type_is_a_helper_with_its_methods() {
    let local = "struct Scratch;\nimpl Scratch {\n    fn fill(&self) -> i32 { self.drain() }\n    fn drain(&self) -> i32 { 1 }\n}\n";
    assert_eq!(share("Scratch.fill()", local, ""), Some(3.0 / 9.0));
    let used_elsewhere = format!("{local}pub fn also() -> i32 {{ Scratch.fill() }}\n");
    assert_eq!(
        share("Scratch.fill()", &used_elsewhere, ""),
        Some(1.0 / 10.0)
    );
}

#[test]
fn a_file_whose_functions_are_the_types_own_is_its_file() {
    let many = "fn a() -> i32 { 1 }\nfn b() -> i32 { 1 }\nfn c() -> i32 { 1 }\nfn d() -> i32 { 1 }\nfn e() -> i32 { 1 }\n";
    assert_eq!(share("a() + b() + c() + d() + e()", many, ""), None);
}

#[test]
fn a_guessed_use_outside_the_file_takes_a_helper_away() {
    let scratch = "struct Scratch;\nimpl Scratch {\n    fn fill(&self) -> i32 { 1 }\n}\n";
    let outside =
        "pub(crate) fn peek() -> i32 {\n    let other = unknown();\n    other.fill()\n}\n";
    assert_eq!(share("Scratch.fill()", scratch, ""), Some(2.0 / 8.0));
    assert_eq!(share("Scratch.fill()", scratch, outside), Some(1.0 / 8.0));
}

/// The `home_methods` and `methods` of the finding of `Store.Total`, declared
/// away from `Store`, which has the methods `at_home` in its own file and `away`
/// in the file `path`; `None` when there is no finding.
fn homes(at_home: &[&str], path: &str, away: &[&str]) -> Option<(i64, i64)> {
    let source = |filler: &str, names: &[&str]| {
        let declared: String = names
            .iter()
            .map(|n| format!("func (Store) {n}() int {{ return 1 }}\n"))
            .collect();
        format!("package sample\n\n{declared}\nfunc {filler}() int {{ return 1 }}\n")
    };
    let store = source("kept", at_home) + "type Store struct{}\n";
    let mut files = vec![
        ("go.mod", "module example.com/app\n"),
        ("store.go", store.as_str()),
    ];
    let total =
        source("one", &["Total"]) + "func two() int { return 2 }\nfunc three() int { return 3 }\n";
    files.push(("total.go", &total));
    let more = source("four", away);
    files.push((path, &more));
    let found = findings(FILE, &files);
    let found = found.iter().find(|f| f.2.starts_with("Store.Total "))?;
    let count = |key: &str| found.3[key].as_i64().unwrap();
    Some((count("home_methods"), count("methods")))
}

#[test]
fn a_type_with_few_of_its_methods_at_home_is_split_by_concern() {
    needs_go!();
    let away = ["M1", "M2", "M3", "M4"];
    assert_eq!(homes(&[], "far.go", &[]), Some((0, 1)));
    assert_eq!(homes(&["A"], "far.go", &away[..3]), Some((1, 5)), "a fifth");
    assert_eq!(homes(&["A"], "far.go", &away), None, "fewer than a fifth");
    assert_eq!(
        homes(&["A"], "far_test.go", &away),
        Some((1, 2)),
        "test methods do not count"
    );
}
