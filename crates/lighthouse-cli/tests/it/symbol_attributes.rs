//! What rules read of a declaration off what the real providers say of it:
//! `configures`, `test_role`, `flat_dispatch` and `body`.

use serde_json::json;
use tempfile::TempDir;

use crate::{cache_fixtures::write, mcp::Client};

/// A language, the files of a project in it and the values expected.
type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a [&'a str]);

const PROBE: &str = "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/probe\nspec:\n  title: Probe\n  context: A probe.\n  scope: { subject: symbol, tests: include }\n  requirement: A probe MUST hold.\n  severity: error\n  check:\n    type: cel\n    select: SUBJECT\n    where: WHERE\n    message: '{{ object.name }}={{ VALUE }}'\n  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{ path: a.txt, body: x }]\n      expect: [{ line: 1 }]\n    - name: good\n      language: text\n      kind: valid\n      files: [{ path: a.txt, body: x }]\n";

const CONFIGURES: (&str, &str, &str) = ("symbol", "object.configures != ''", "object.configures");
const TEST_ROLE: (&str, &str, &str) = ("symbol", "object.test_role != ''", "object.test_role");
const FLAT: (&str, &str, &str) = ("function", "object.flat_dispatch", "\"flat\"");
const BODY: (&str, &str, &str) = (
    "function",
    "object.body != null",
    "string(object.body.start.line) + \":\" + string(object.body.start.col) + \"-\" \
     + string(object.body.end.line) + \":\" + string(object.body.end.col)",
);

/// What `value` says of each `subject` of `files` that `holds` selects, as
/// `name=value`, sorted; `None` without the plugin.
fn values(
    language: &str,
    (subject, holds, value): (&str, &str, &str),
    files: &[(&str, &str)],
) -> Option<Vec<String>> {
    let plugin = match language {
        "go" => lighthouse_test_support::lang_go()?,
        "python" => lighthouse_test_support::lang_python()?,
        "rust" => lighthouse_test_support::lang_rust(),
        _ => lighthouse_test_support::lang_typescript()?,
    };
    let dir: TempDir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project(&format!(
            "plugins = [{{ id = \"lang-{language}\", path = {:?} }}]\n[rules]\n\"local/probe\" = \"error\"\n",
            plugin.to_str().unwrap(),
        )),
    );
    let probe = PROBE
        .replace("SUBJECT", subject)
        .replace("WHERE", holds)
        .replace("VALUE", value);
    write(dir.path(), ".lighthouse/rules/probe.yaml", &probe);
    for (name, text) in files {
        write(dir.path(), name, text);
    }
    let found = Client::start(dir.path())
        .tool("check", json!({"rule": ["local/probe"], "detail": "full"}))
        .unwrap();
    let mut values: Vec<String> = found["findings"]
        .as_array()
        .unwrap_or_else(|| panic!("{found}"))
        .iter()
        .map(|f| f["message"].as_str().unwrap().to_owned())
        .collect();
    values.sort();
    Some(values)
}

#[test]
fn an_option_configures_the_type_of_its_own_package() {
    let options = "package sample\n\nimport (\n\t\"log\"\n\t\"testing\"\n)\n\ntype options struct{ name string }\n\ntype Option func(*options)\n\ntype Server struct{ name string }\n\ntype List[T any] struct{ items []T }\n\nvar _ = log.Printf\nvar _ testing.TB\n";
    let builders = "package sample\n\nimport \"log\"\n\nfunc WithName(n string) Option { return func(o *options) { o.name = n } }\n\nfunc Written(n string) func(*options) { return func(o *options) { o.name = n } }\n\nfunc ByValue() func(Server) { return func(Server) {} }\n\nfunc Generic[T any](v T) func(*List[T]) { return func(l *List[T]) { l.items = append(l.items, v) } }\n\nfunc Foreign() func(*log.Logger) { return func(*log.Logger) {} }\n\nfunc Slice() func([]options) { return func([]options) {} }\n\nfunc Plain() string { return \"\" }\n";
    let Some(found) = values(
        "go",
        CONFIGURES,
        &[
            ("go.mod", "module example.com/demo\n\ngo 1.22\n"),
            ("sample/options.go", options),
            ("sample/with.go", builders),
        ],
    ) else {
        return;
    };

    assert_eq!(
        found,
        [
            "ByValue=Server",
            "Generic=List",
            "WithName=options",
            "Written=options",
        ]
    );
}

#[test]
fn a_test_role_is_read_as_the_language_states_it() {
    let go = "package sample\n\nimport \"testing\"\n\nconst limit = 1\n\ntype row struct{ n int }\n\nfunc check(tb testing.TB) {}\n\nfunc build() row { return row{} }\n\nfunc TestIt(t *testing.T) {}\n";
    let typescript = "import { equal as same } from \"node:assert/strict\";\nimport { expect } from \"chai\";\n\nconst LIMIT = 1;\n\nfunction aliased(): void {\n  same(1, LIMIT);\n}\n\nfunction expecting(): void {\n  expect(1).to.equal(1);\n}\n\nfunction build(): number {\n  return 1;\n}\n";
    let python = "LIMIT = 1\n\n\ndef check(value):\n    assert value\n\n\ndef raising(value):\n    with pytest.raises(ValueError):\n        value()\n\n\ndef build():\n    return 1\n\n\nclass Plain:\n    pass\n\n\nclass TestOuter:\n    def test_one(self):\n        check(1)\n";
    let cases: [Case<'_>; 3] = [
        (
            "go",
            &[
                ("go.mod", "module example.com/demo\n\ngo 1.22\n"),
                ("sample_test.go", go),
            ],
            &[
                "build=fixture",
                "check=test-helper",
                "limit=fixture",
                "row=fixture",
            ],
        ),
        (
            "typescript",
            &[("sample.test.ts", typescript)],
            &[
                "LIMIT=fixture",
                "aliased=test-helper",
                "build=fixture",
                "expecting=test-helper",
            ],
        ),
        (
            "python",
            &[("test_sample.py", python)],
            &[
                "LIMIT=fixture",
                "Plain=fixture",
                "build=fixture",
                "check=test-helper",
                "raising=test-helper",
            ],
        ),
    ];
    for (language, files, expected) in cases {
        if let Some(found) = values(language, TEST_ROLE, files) {
            assert_eq!(found, expected, "{language}");
        }
    }
}

#[test]
fn a_dispatch_stays_flat_behind_an_early_return_or_raise_and_not_behind_a_call() {
    let go = "package sample\n\nfunc log() {}\n\nfunc Returns(n int) int {\n\tif n < 0 {\n\t\treturn 0\n\t}\n\tswitch n {\n\tcase 1:\n\t\treturn 1\n\t}\n\treturn 2\n}\n\nfunc Raises(n int) int {\n\tif n < 0 {\n\t\tpanic(n)\n\t}\n\tswitch n {\n\tcase 1:\n\t\treturn 1\n\t}\n\treturn 2\n}\n\nfunc Calls(n int) int {\n\tif n < 0 {\n\t\tlog()\n\t}\n\tswitch n {\n\tcase 1:\n\t\treturn 1\n\t}\n\treturn 2\n}\n";
    let typescript = "function log(): void {}\n\nexport function returns(n: number): number {\n  if (n < 0) return 0;\n  switch (n) {\n    case 1:\n      return 1;\n  }\n  return 2;\n}\n\nexport function raises(n: number): number {\n  if (n < 0) throw new Error(\"n\");\n  switch (n) {\n    case 1:\n      return 1;\n  }\n  return 2;\n}\n\nexport function calls(n: number): number {\n  if (n < 0) log();\n  switch (n) {\n    case 1:\n      return 1;\n  }\n  return 2;\n}\n";
    let python = "def log():\n    pass\n\n\ndef returns(n):\n    if n < 0:\n        return 0\n    match n:\n        case 1:\n            return 1\n    return 2\n\n\ndef raises(n):\n    if n < 0:\n        raise ValueError(n)\n    match n:\n        case 1:\n            return 1\n    return 2\n\n\ndef calls(n):\n    if n < 0:\n        log()\n    match n:\n        case 1:\n            return 1\n    return 2\n";
    let rust = "fn log() {}\n\npub fn returns(n: i32) -> i32 {\n    if n < 0 {\n        return 0;\n    }\n    match n {\n        1 => 1,\n        _ => 2,\n    }\n}\n\npub fn raises(n: i32) -> i32 {\n    if n < 0 {\n        panic!(\"n\");\n    }\n    match n {\n        1 => 1,\n        _ => 2,\n    }\n}\n\npub fn calls(n: i32) -> i32 {\n    if n < 0 {\n        log();\n    }\n    match n {\n        1 => 1,\n        _ => 2,\n    }\n}\n";
    let manifest = "[package]\nname = \"sample\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";
    let cases: [Case<'_>; 4] = [
        (
            "go",
            &[
                ("go.mod", "module example.com/demo\n\ngo 1.22\n"),
                ("sample.go", go),
            ],
            &["Raises=flat", "Returns=flat"],
        ),
        (
            "typescript",
            &[("sample.ts", typescript)],
            &["raises=flat", "returns=flat"],
        ),
        (
            "python",
            &[("sample.py", python)],
            &["raises=flat", "returns=flat"],
        ),
        (
            "rust",
            &[("Cargo.toml", manifest), ("src/lib.rs", rust)],
            &["raises=flat", "returns=flat"],
        ),
    ];
    for (language, files, expected) in cases {
        if let Some(found) = values(language, FLAT, files) {
            assert_eq!(found, expected, "{language}");
        }
    }
}

#[test]
fn a_body_is_where_the_parser_states_it_and_absent_without_one() {
    let typescript = "export const arrow = (n: number) => n;\n\nexport function over(n: number): void;\nexport function over(n: unknown): void {}\n\ndeclare function outside(): void;\n";
    let python = "double = lambda n: n * 2\n\n\ndef long(\n    n,\n): return n\n";
    let cases: [Case<'_>; 2] = [
        (
            "typescript",
            &[("sample.ts", typescript)],
            &["arrow=1:37-1:38", "over=4:40-4:42"],
        ),
        (
            "python",
            &[("sample.py", python)],
            &["double=1:20-1:25", "long=6:4-6:12"],
        ),
    ];
    for (language, files, expected) in cases {
        if let Some(found) = values(language, BODY, files) {
            assert_eq!(found, expected, "{language}");
        }
    }
}
