//! The cases of a test as the testing rules judge them, over the Go and the
//! TypeScript providers: what is reported, and what is left to a model.

use std::{
    fs,
    path::{Path, PathBuf},
};

use lighthouse_engine::{Engine, ModelOptions};
use lighthouse_spec::Config;

const DEPTH: &str = "testing/max-case-depth";
const STYLE: &str = "testing/consistent-case-style";
const POLL: &str = "testing/no-assertion-in-poll";

/// The lines of the findings and of the candidates of one rule.
struct Judged {
    findings: Vec<(String, u32)>,
    candidates: Vec<(String, u32)>,
}

fn judged(plugin: (&str, &Path), files: &[(&str, &str)], rule: &str) -> Judged {
    let root = tempfile::tempdir().unwrap();
    for (path, text) in files {
        let path = root.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let (id, dir) = plugin;
    let config = Config::parse_inline(&format!(
        "plugins = [{{ id = {id:?}, path = {:?} }}, \"testing\"]\nextends = [\"testing/recommended\"]\n",
        dir.to_str().unwrap()
    ))
    .unwrap();
    let mut registry = lighthouse_test_support::registry();
    lighthouse_rpc::register(&mut registry, &config, Path::new("."), Path::new("."), &[]).unwrap();
    let engine = Engine::new(
        registry,
        config,
        lighthouse_test_support::bundled(),
        root.path(),
    )
    .unwrap()
    .with_models(ModelOptions::candidates_only());
    let run = engine.check(&[], &[rule.to_owned()]).unwrap();
    assert!(run.incomplete.is_empty(), "{:?}", run.incomplete);
    let lines = |found: &[lighthouse_model::Diagnostic]| {
        let mut lines: Vec<(String, u32)> = found
            .iter()
            .map(|d| (lighthouse_model::slashed(&d.file), d.span.start.line))
            .collect();
        lines.sort();
        lines
    };
    Judged {
        findings: lines(&run.diagnostics),
        candidates: lines(&run.reviews),
    }
}

fn go(tests: &str, rule: &str) -> Option<Judged> {
    let plugin: PathBuf = lighthouse_test_support::lang_go()?;
    let test = format!("package sample\n\nimport \"testing\"\n\n{tests}");
    Some(judged(
        ("lang-go", &plugin),
        &[
            ("go.mod", "module sample\n\ngo 1.23\n"),
            ("sample.go", "package sample\n"),
            ("sample_test.go", &test),
        ],
        rule,
    ))
}

fn typescript(tests: &str, rule: &str) -> Option<Judged> {
    let plugin: PathBuf = lighthouse_test_support::lang_typescript()?;
    Some(judged(
        ("lang-typescript", &plugin),
        &[
            ("package.json", "{ \"name\": \"demo\" }\n"),
            ("a.test.ts", tests),
        ],
        rule,
    ))
}

const TABLE: &str = "func TestTable(t *testing.T) {
	for _, c := range []struct{ name string }{{\"a\"}} {
		t.Run(c.name, func(t *testing.T) {})
	}
}
";

#[test]
fn a_table_test_beside_a_helper_is_no_candidate() {
    let Some(found) = go(&format!("{TABLE}\nfunc helper() {{}}\n"), STYLE) else {
        return;
    };

    assert_eq!(found.candidates, []);
}

#[test]
fn a_scenario_test_beside_a_table_test_is_left_to_a_model() {
    let scenario = "func TestOne(t *testing.T) {\n\tt.Run(\"one\", func(t *testing.T) {})\n}\n";
    let Some(found) = go(&format!("{TABLE}\n{scenario}"), STYLE) else {
        return;
    };

    assert_eq!(found.findings, []);
    assert_eq!(found.candidates.len(), 2, "{:?}", found.candidates);
}

#[test]
fn tests_of_different_suites_are_not_paired() {
    let tests = "type A struct{}

type B struct{}

func (A) TestTable(t *testing.T) {
	for _, c := range []struct{ name string }{{\"a\"}} {
		t.Run(c.name, func(t *testing.T) {})
	}
}

func (B) TestOne(t *testing.T) {
	t.Run(\"one\", func(t *testing.T) {})
}
";
    let Some(found) = go(tests, STYLE) else {
        return;
    };

    assert_eq!(found.candidates, []);
}

#[test]
fn a_method_named_like_a_test_is_no_case() {
    let tests = "import { describe, expect, it } from \"vitest\";

describe(\"x\", () => {
  it(\"y\", () => {
    const s = \"a\";
    expect(/a/.test(s)).toBe(true);
    expect(/a/.test(\"a\")).toBe(true);
  });
});
";
    let Some(depth) = typescript(tests, DEPTH) else {
        return;
    };
    let style = typescript(tests, STYLE).unwrap();

    assert_eq!(depth.findings, []);
    assert_eq!(style.findings, []);
    assert_eq!(style.candidates, []);
}

#[test]
fn modifiers_and_default_imports_are_cases() {
    let nested = |outer: &str, middle: &str, inner: &str| {
        format!(
            "{outer}(\"a\", () => {{\n  {middle}(\"b\", () => {{\n    {inner}(\"c\", () => {{}});\n  }});\n}});\n"
        )
    };
    let vitest = "import { describe, it, test } from \"vitest\";\n\n";
    let chains = [
        (
            "describe.skipIf(process.env.CI)",
            "describe.runIf(true)",
            "it.fails",
        ),
        ("describe.sequential", "describe.for([1])", "test.for([1])"),
        ("test.describe.serial", "test.describe.parallel", "test"),
    ];
    for (outer, middle, inner) in chains {
        let source = format!("{vitest}{}", nested(outer, middle, inner));
        let Some(found) = typescript(&source, DEPTH) else {
            return;
        };
        assert_eq!(found.findings, [("a.test.ts".to_owned(), 3)], "{source}");
    }
    let source = format!(
        "import test from \"ava\";\n\n{}",
        nested("test", "test", "test")
    );
    assert_eq!(
        typescript(&source, DEPTH).unwrap().findings,
        [("a.test.ts".to_owned(), 3)]
    );
}

/// Whether the one TypeScript test of `source` is a table, told by whether it
/// is paired with a scenario test beside it.
fn is_table(source: &str) -> Option<bool> {
    let source = format!(
        "import {{ describe, it }} from \"vitest\";\n\n{source}\n\ndescribe(\"peer\", () => {{\n  it(\"one\", () => {{}});\n}});\n"
    );
    let found = typescript(&source, STYLE)?;
    assert_eq!(found.findings, [], "TypeScript has the review arm only");
    Some(!found.candidates.is_empty())
}

#[test]
fn the_style_of_a_typescript_test() {
    let cases = [
        ("it(\"plain\", () => {});", false),
        ("it.each([[1], [2]])(\"rows %s\", (n) => {});", true),
        (
            "it.each`\n  a | b\n  ${1} | ${2}\n`(\"rows\", ({ a }) => {});",
            true,
        ),
        (
            "describe(\"g\", () => {\n  it.each([[1]])(\"rows %s\", (n) => {});\n});",
            true,
        ),
        (
            "describe(\"g\", () => {\n  it.each`\n  a\n  ${1}\n`(\"rows\", () => {});\n});",
            true,
        ),
        (
            "describe(\"g\", () => {\n  it(\"plain\", () => {});\n});",
            false,
        ),
        (
            "describe(\"outer\", () => {\n  it(\"plain\", () => {});\n  describe(\"inner\", () => {\n    it.each([[1]])(\"rows %s\", (n) => {});\n  });\n});",
            false,
        ),
        (
            "describe(\"builder\", () => {\n  const rows = it.each([[1], [2]]);\n  it(\"plain\", () => {});\n});",
            false,
        ),
        (
            "describe(\"outer\", () => {\n  it(\"plain\", () => {});\n  describe(\"inner\", () => {\n    for (const row of [[1], [2]]) it(\"row\", () => {});\n  });\n});",
            false,
        ),
        (
            "const name = \"rows\";\ndescribe(\"computed\", () => {\n  it.each([[1]])(name, (n) => {});\n});",
            true,
        ),
        (
            "describe.skipIf(process.env.CI)(\"g\", () => {\n  it(\"plain\", () => {});\n});",
            false,
        ),
        ("it.skipIf(process.env.CI)(\"plain\", () => {});", false),
        // Two cases the provider's own style flag called scenarios. A case
        // directly under the test is now a table by its name or its `each`,
        // a suite like any other; the style only suspects, a model decides.
        (
            "describe(\"outer\", () => {\n  it(\"plain\", () => {});\n  describe.each([[1]])(\"inner %s\", (n) => {});\n});",
            true,
        ),
        (
            "const name = \"inner\";\ndescribe(\"outer\", () => {\n  it(\"plain\", () => {});\n  describe(name, () => {});\n});",
            true,
        ),
    ];
    for (source, table) in cases {
        let Some(found) = is_table(source) else {
            return;
        };
        assert_eq!(found, table, "{source}");
    }
}

#[test]
fn a_typescript_describe_that_mixes_styles_is_left_to_a_model() {
    let source = "import { describe, it } from \"vitest\";

describe(\"get\", () => {
  it(\"handles empty\", () => {});
  it.each([[1]])(\"measures %s\", (n) => {});
});
";
    let Some(found) = typescript(source, STYLE) else {
        return;
    };

    assert_eq!(found.findings, []);
    assert_eq!(found.candidates, [("a.test.ts".to_owned(), 3)]);
}

#[test]
fn a_parametrized_python_test_beside_a_plain_one_is_left_to_a_model() {
    let Some(plugin) = lighthouse_test_support::lang_python() else {
        return;
    };
    let source = "import pytest


def test_empty() -> None:
    pass


@pytest.mark.parametrize(\"text\", [\"a\"])
def test_measures(text: str) -> None:
    pass


def helper() -> None:
    pass
";

    let found = judged(("lang-python", &plugin), &[("test_a.py", source)], STYLE);

    assert_eq!(found.findings, []);
    let file = "test_a.py".to_owned();
    assert_eq!(found.candidates, [(file.clone(), 4), (file, 8)]);
}

/// The part of testify the poll rule names by default, vendored so that its
/// import paths are the real ones and nothing is downloaded.
const TESTIFY: &str = "package require

import \"testing\"

type Assertions struct{}

func New(t *testing.T) *Assertions { return &Assertions{} }

func (a *Assertions) Eventually(cond func() bool) { cond() }

func (a *Assertions) NoError(err error) {}

func Eventually(t *testing.T, cond func() bool) { cond() }

func Eventuallyf(t *testing.T, cond func() bool, msg string) { cond() }

func Neverf(t *testing.T, cond func() bool, msg string) { cond() }

func NoError(t *testing.T, err error) {}

func ObjectsAreEqual(a, b any) bool { return a == b }
";

/// The findings of the poll rule in one test function with `body`.
fn polled(body: &str) -> Option<Vec<u32>> {
    let plugin: PathBuf = lighthouse_test_support::lang_go()?;
    let test = format!(
        "package sample

import (
\t\"testing\"

\t\"github.com/stretchr/testify/require\"
)

func run() (int, error) {{ return 1, nil }}

func TestRun(t *testing.T) {{
{body}}}
"
    );
    let found = judged(
        ("lang-go", &plugin),
        &[
            (
                "go.mod",
                "module example.com/sample\n\ngo 1.23\n\nrequire github.com/stretchr/testify v1.0.0\n",
            ),
            (
                "vendor/modules.txt",
                "# github.com/stretchr/testify v1.0.0\n## explicit; go 1.23\ngithub.com/stretchr/testify/require\n",
            ),
            (
                "vendor/github.com/stretchr/testify/require/require.go",
                TESTIFY,
            ),
            ("sample_test.go", &test),
        ],
        POLL,
    );
    Some(found.findings.into_iter().map(|(_, line)| line).collect())
}

/// The code of issue #20: an assertion inside the condition of a default poller.
#[test]
fn an_assertion_in_a_testify_poll_is_reported() {
    let body = "\trequire.Eventually(t, func() bool {
\t\tgot, err := run()
\t\trequire.NoError(t, err)
\t\treturn got == 1
\t})
";
    let Some(found) = polled(body) else {
        return;
    };

    assert_eq!(found, [14]);
}

#[test]
fn formatted_and_method_pollers_of_testify_are_pollers() {
    let body = "\trequire.Eventuallyf(t, func() bool {
\t\trequire.NoError(t, nil)
\t\treturn true
\t}, \"wait\")
\trequire.Neverf(t, func() bool {
\t\trequire.NoError(t, nil)
\t\treturn false
\t}, \"wait\")
\trequire.New(t).Eventually(func() bool {
\t\trequire.New(t).NoError(nil)
\t\treturn true
\t})
";
    let Some(found) = polled(body) else {
        return;
    };

    assert_eq!(found, [13, 17, 21]);
}

#[test]
fn a_comparison_or_a_constructor_of_testify_asserts_nothing() {
    let body = "\trequire.Eventually(t, func() bool {
\t\trequire.New(t)
\t\treturn require.ObjectsAreEqual(1, 1)
\t})
";
    let Some(found) = polled(body) else {
        return;
    };

    assert_eq!(found, Vec::<u32>::new());
}
