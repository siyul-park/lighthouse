//! `symbol.configures` and `symbol.test_role`, read off what the real
//! providers say of a declaration.

use serde_json::json;
use tempfile::TempDir;

use crate::{cache_fixtures::write, mcp::Client};

/// A language, the files of a project in it and the values expected.
type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a [&'a str]);

const PROBE: &str = "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/probe\nspec:\n  title: Probe\n  context: A probe.\n  scope: { subject: symbol, tests: include }\n  requirement: A probe MUST hold.\n  severity: error\n  check:\n    type: cel\n    select: symbol\n    where: VALUE != ''\n    message: '{{ object.name }}={{ VALUE }}'\n  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{ path: a.txt, body: x }]\n      expect: [{ line: 1 }]\n    - name: good\n      language: text\n      kind: valid\n      files: [{ path: a.txt, body: x }]\n";

/// What `field` says of each declaration of `files` that it says anything of,
/// as `name=value`, sorted; `None` without the plugin.
fn values(language: &str, field: &str, files: &[(&str, &str)]) -> Option<Vec<String>> {
    let plugin = match language {
        "go" => lighthouse_test_support::lang_go()?,
        "python" => lighthouse_test_support::lang_python()?,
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
    let probe = PROBE.replace("VALUE", &format!("object.{field}"));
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
        "configures",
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
        if let Some(found) = values(language, "test_role", files) {
            assert_eq!(found, expected, "{language}");
        }
    }
}
