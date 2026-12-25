//! The syntax trees of host files: what an injection selects from, however
//! deep a file nests.

use std::path::PathBuf;

use crate::support::{json, lighthouse, project, write};
use lighthouse_test_support::{
    entry, lang_go, lang_markdown, lang_python, lang_rust, lang_typescript,
};
use serde_json::{Value, json};
use tempfile::TempDir;

/// What `check` says of the project at `dir`, of the rule that asks exported
/// names for a comment.
fn checked(dir: &TempDir) -> Value {
    let out = lighthouse(dir.path())
        .args(["check", "--no-store", "--rule", "design/exported-doc"])
        .args(["--format", "json", "--detail", "full"])
        .output()
        .unwrap();
    json(&out)
}

/// The files of the findings of `found`, and the file and reason of each gap.
fn said(found: &Value) -> (Vec<Value>, Vec<(Value, String)>) {
    let list = |key: &str| found[key].as_array().cloned().unwrap_or_default();
    (
        list("findings")
            .iter()
            .map(|finding| finding["location"]["path"].clone())
            .collect(),
        list("incomplete")
            .iter()
            .map(|gap| (gap["path"].clone(), gap["reason"].to_string()))
            .collect(),
    )
}

#[test]
fn a_long_concatenation_does_not_cost_the_package_its_analysis() {
    let config = format!(
        "plugins = [{}]\nextends = [\"design/recommended\"]\ninjections = [{{ id = \"none\", files = [\"*.go\"], select = \"$..?(@.kind == 'Nothing')\", language = \"cel\" }}]\n",
        entry(&lang_go()),
    );
    let terms = vec!["\"a\""; 130].join(" + ");
    let dir = project(
        &config,
        &[(
            "q.go",
            &format!("// Package d is one.\npackage d\n\nfunc Q() string {{ return {terms} }}\n"),
        )],
    );
    write(&dir, "go.mod", "module example.com/d\n\ngo 1.26\n");

    let (findings, gaps) = said(&checked(&dir));

    assert_eq!(gaps, []);
    assert_eq!(findings, [json!("q.go")]);
}

#[test]
fn a_tree_above_the_bound_costs_only_the_injections_of_its_file() {
    let config = format!(
        "plugins = [{}, {}]\nextends = [\"design/recommended\"]\ninjections = [{{ id = \"code\", files = [\"*.md\"], select = \"$..?(@.kind == 'code_block')\", language = \"go\" }}]\n",
        entry(&lang_go()),
        entry(&lang_markdown()),
    );
    let fence = "```go\npackage p\n\nfunc Plain() {}\n```\n";
    let deep = format!("{}text\n\n{fence}", "> ".repeat(254));
    let dir = project(&config, &[("deep.md", &deep), ("flat.md", fence)]);
    write(&dir, "go.mod", "module example.com/demo\n\ngo 1.26\n");

    let (findings, gaps) = said(&checked(&dir));

    assert_eq!(findings, [json!("flat.md")]);
    assert_eq!(gaps.len(), 1, "{gaps:?}");
    assert_eq!(gaps[0].0, json!("deep.md"));
    assert!(gaps[0].1.contains("nests deeper"), "{gaps:?}");
}

/// What `check` says of the project at `dir` of one Go file, whose strings
/// `select` picks as CEL, and whose regions have `context`.
fn go_project(select: &str, context: &str, source: &str) -> TempDir {
    let config = format!(
        "plugins = [{}]\nextends = [\"design/recommended\"]\ninjections = [{{ id = \"cel\", files = [\"*.go\"], select = \"{select}\", language = \"cel\"{context} }}]\n",
        entry(&lang_go()),
    );
    let dir = project(&config, &[("q.go", source)]);
    write(&dir, "go.mod", "module example.com/d\n\ngo 1.26\n");
    dir
}

fn checked_go(source: &str) -> (Vec<Value>, Vec<(Value, String)>) {
    said(&checked(&go_project(PASSED, "", source)))
}

/// The first argument of every call of `check` of a Go file at the root.
const PASSED: &str = "$..?(@.to == '.::check').arguments[0]";

const PACKAGE: &str = "// Package d is one.\npackage d\n\nfunc check(string) {}\n\n";

/// A host file of a language that gives syntax trees with a broken expression
/// behind an escape, and where it is told: where the string starts in the
/// host, and the place in what it holds.
struct BrokenCel {
    plugin: fn() -> PathBuf,
    /// The manifest and the source, `q` in its name.
    files: [(&'static str, &'static str); 2],
    select: &'static str,
    told: [&'static str; 2],
}

/// The first argument of every call of `check` of the crate `d`.
const RUST_PASSED: &str = "$..?(@.to == 'd::check#function').arguments[0]";

const CRATE: &str =
    "[package]\nname = \"d\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[lib]\npath = \"q.rs\"\n";

const fn rust_broken(
    source: &'static str,
    select: &'static str,
    told: [&'static str; 2],
) -> BrokenCel {
    BrokenCel {
        plugin: lang_rust,
        files: [("Cargo.toml", CRATE), ("q.rs", source)],
        select,
        told,
    }
}

/// The first argument of every call of `check` of a Python module `q`, and of
/// a TypeScript one.
const SCRIPT_PASSED: &str = "$..?(@.to == 'q::check#function').arguments[0]";

const fn python_broken(
    source: &'static str,
    select: &'static str,
    told: [&'static str; 2],
) -> BrokenCel {
    BrokenCel {
        plugin: lang_python,
        files: [("pyproject.toml", ""), ("q.py", source)],
        select,
        told,
    }
}

const fn typescript_broken(source: &'static str, told: [&'static str; 2]) -> BrokenCel {
    BrokenCel {
        plugin: lang_typescript,
        files: [("tsconfig.json", "{}"), ("q.ts", source)],
        select: SCRIPT_PASSED,
        told,
    }
}

const BROKEN: [BrokenCel; 14] = [
    BrokenCel {
        plugin: lang_go,
        files: [
            ("go.mod", "module example.com/d\n\ngo 1.26\n"),
            (
                "q.go",
                "// Package d is one.\npackage d\n\nfunc check(string) {}\n\nfunc init() { check(\"\\\"a\\\" + )\") }\n",
            ),
        ],
        select: PASSED,
        told: ["at 6:22 does not parse", "<input>:1:7"],
    },
    // Behind an escape.
    rust_broken(
        "pub fn init() { check(\"\\\"a\\\" + )\"); }\nfn check(_: &str) {}\n",
        RUST_PASSED,
        ["at 1:24 does not parse", "<input>:1:7"],
    ),
    // A raw string.
    rust_broken(
        "pub fn init() { check(r#\"\"a\" + )\"#); }\nfn check(_: &str) {}\n",
        RUST_PASSED,
        ["at 1:26 does not parse", "<input>:1:7"],
    ),
    // A string in a macro no reference names.
    rust_broken(
        "pub fn init() { sqlx::query!(\"\\\"a\\\" + )\"); }\n",
        "$..?(@.kind == 'Macro' && @.children[0].children[1].children[0].name == 'query').arguments[0]",
        ["at 1:31 does not parse", "<input>:1:7"],
    ),
    // Behind a byte order mark, which is no column.
    rust_broken(
        "\u{feff}pub fn init() { check(\"\\\"a\\\" + )\"); }\nfn check(_: &str) {}\n",
        RUST_PASSED,
        ["at 1:24 does not parse", "<input>:1:7"],
    ),
    // Over two lines that end in CRLF.
    rust_broken(
        "pub fn init() { check(\"1 +\r\n2 +\"); }\r\nfn check(_: &str) {}\r\n",
        RUST_PASSED,
        ["at 1:24 does not parse", "<input>:2:4"],
    ),
    // Behind an escape.
    python_broken(
        "def check(_): pass\ncheck(\"\\\"a\\\" + )\")\n",
        SCRIPT_PASSED,
        ["at 2:8 does not parse", "<input>:1:7"],
    ),
    // Two strings that are one, behind a byte order mark and a form feed.
    python_broken(
        "\u{feff}def check(_): pass\n\u{c}check(\"1 \" \"+\")\n",
        SCRIPT_PASSED,
        ["at 2:9 does not parse", "<input>:1:4"],
    ),
    // A string in a call no reference names.
    python_broken(
        "import sqlx\nsqlx.query(\"\\\"a\\\" + )\")\n",
        "$..?(@.kind == 'Call' && @.children[0].name == 'query').arguments[0]",
        ["at 2:13 does not parse", "<input>:1:7"],
    ),
    // Over two lines that end in CRLF.
    python_broken(
        "def check(_): pass\r\ncheck(\"\"\"1 +\r\n2 +\"\"\")\r\n",
        SCRIPT_PASSED,
        ["at 2:10 does not parse", "<input>:2:4"],
    ),
    // Behind an escape.
    typescript_broken(
        "function check(_: string) {}\ncheck(\"\\\"a\\\" + )\");\n",
        ["at 2:8 does not parse", "<input>:1:7"],
    ),
    // Behind a byte order mark, which is no column.
    typescript_broken(
        "\u{feff}function check(_: string) {} check(\"\\\"a\\\" + )\");\n",
        ["at 1:37 does not parse", "<input>:1:7"],
    ),
    // A template that a tag reads.
    typescript_broken(
        "function check(_: TemplateStringsArray) {}\ncheck`\\\"a\\\" + )`;\n",
        ["at 2:7 does not parse", "<input>:1:7"],
    ),
    // Over two lines that end in CRLF.
    typescript_broken(
        "function check(_: string) {}\r\ncheck(`1 +\r\n2 +`);\r\n",
        ["at 2:8 does not parse", "<input>:2:4"],
    ),
];

#[test]
fn broken_cel_in_a_string_of_a_code_host_is_told_where_it_is() {
    for case in BROKEN {
        let config = format!(
            "plugins = [{}]\nextends = [\"design/recommended\"]\ninjections = [{{ id = \"cel\", files = [\"q.*\"], select = \"{}\", language = \"cel\" }}]\n",
            entry(&(case.plugin)()),
            case.select,
        );
        let dir = project(&config, &case.files);

        let (_, gaps) = said(&checked(&dir));

        assert_eq!(gaps.len(), 1, "{gaps:?}");
        for told in case.told {
            assert!(gaps[0].1.contains(told), "{gaps:?}");
        }
    }
}

#[test]
fn an_interpolated_string_costs_no_other_of_its_file() {
    let source = format!(
        "{PACKAGE}func init() {{\n\tcheck(\"1 +\")\n\tcheck(\"a\" + name)\n}}\n\nvar name = \"b\"\n"
    );

    let (_, gaps) = checked_go(&source);

    assert_eq!(gaps.len(), 2, "{gaps:?}");
    assert!(
        gaps.iter()
            .any(|gap| gap.1.contains("at 7:9 does not parse")),
        "{gaps:?}"
    );
    assert!(
        gaps.iter()
            .any(|gap| gap.1.contains("line 8: selected node")),
        "{gaps:?}"
    );
}

#[test]
fn a_string_over_crlf_lines_is_read() {
    let source = format!("{PACKAGE}func init() {{ check(`1 +\n2 +`) }}\n").replace('\n', "\r\n");

    let (_, gaps) = checked_go(&source);

    assert_eq!(gaps.len(), 1, "{gaps:?}");
    assert!(gaps[0].1.contains("<input>:2:4"), "{gaps:?}");
}

/// The fingerprint of each finding of `check` on the unread value that a CEL
/// string below `above` declares.
fn fingerprints_below(above: &str) -> Vec<String> {
    let source = format!("{PACKAGE}func init() {{\n{above}\tcheck(\"[1].map(x, x + 1)\")\n}}\n");
    let context = ", context = { variable = { value = \"$.text\" } }";
    fingerprints(&go_project(PASSED, context, &source))
}

/// The fingerprint of each finding of the rule of unread values at `dir`.
fn fingerprints(dir: &TempDir) -> Vec<String> {
    let out = lighthouse(dir.path())
        .args(["check", "--no-store", "--rule", "design/no-unused-symbol"])
        .args(["--format", "json", "--detail", "full"])
        .output()
        .unwrap();
    json(&out)["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| finding["fingerprint"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn a_statement_above_a_cel_string_keeps_the_fingerprints_of_its_findings() {
    let before = fingerprints_below("");
    let after = fingerprints_below("\tprintln(\"above\")\n");

    assert!(!before.is_empty());
    assert_eq!(before, after);
}

/// A host whose CEL strings declare a value below `{above}`, in a function of
/// its `q`.
struct Below {
    plugin: fn() -> PathBuf,
    files: [&'static str; 2],
    manifest: &'static str,
    source: &'static str,
    statement: &'static str,
    select: &'static str,
}

const BELOW: [Below; 3] = [
    Below {
        plugin: lang_rust,
        files: ["Cargo.toml", "q.rs"],
        manifest: CRATE,
        source: "fn check(_: &str) {}\n\npub fn init() {\n{above}    check(\"[1].map(x, x + 1)\");\n}\n",
        statement: "    println!(\"above\");\n",
        select: RUST_PASSED,
    },
    Below {
        plugin: lang_python,
        files: ["pyproject.toml", "q.py"],
        manifest: "",
        source: "def check(_): pass\n\ndef init():\n{above}    check(\"[1].map(x, x + 1)\")\n",
        statement: "    print(\"above\")\n",
        select: SCRIPT_PASSED,
    },
    Below {
        plugin: lang_typescript,
        files: ["tsconfig.json", "q.ts"],
        manifest: "{}",
        source: "function check(_: string) {}\n\nexport function init() {\n{above}  check(\"[1].map(x, x + 1)\");\n}\n",
        statement: "  console.log(\"above\");\n",
        select: SCRIPT_PASSED,
    },
];

fn fingerprints_of(host: &Below, above: &str) -> Vec<String> {
    let [manifest, file] = host.files;
    let config = format!(
        "plugins = [{}]\nextends = [\"design/recommended\"]\ninjections = [{{ id = \"cel\", files = [\"q.*\"], select = \"{}\", language = \"cel\", context = {{ variable = {{ value = \"$.text\" }} }} }}]\n",
        entry(&(host.plugin)()),
        host.select,
    );
    let source = host.source.replace("{above}", above);
    let dir = project(&config, &[(manifest, host.manifest), (file, &source)]);
    fingerprints(&dir)
}

#[test]
fn a_statement_above_a_cel_string_of_a_code_host_keeps_its_fingerprints() {
    for host in BELOW {
        let before = fingerprints_of(&host, "");
        let after = fingerprints_of(&host, host.statement);

        assert!(!before.is_empty(), "{}", host.files[1]);
        assert_eq!(before, after, "{}", host.files[1]);
    }
}

/// A host with a tree above the bound beside a broken string: `deep` nests
/// further than a tree may, `broken` has CEL that does not parse.
struct Deep {
    plugin: fn() -> PathBuf,
    ext: &'static str,
    manifest: (&'static str, &'static str),
    deep: String,
    broken: &'static str,
    strings: &'static str,
}

#[test]
fn a_file_above_the_bound_costs_only_its_own_injections() {
    // Each parenthesis or term is a node: two levels of JSON.
    let sum = vec!["1"; 300].join(" + ");
    let hosts = [
        Deep {
            plugin: lang_rust,
            ext: "rs",
            manifest: ("Cargo.toml", CRATE),
            deep: format!(
                "pub const DEEP: u8 = {}1{};\n",
                "(".repeat(300),
                ")".repeat(300)
            ),
            broken: "mod deep;\npub const BROKEN: &str = \"1 +\";\n",
            strings: "@.kind == 'LitStr'",
        },
        Deep {
            plugin: lang_python,
            ext: "py",
            manifest: ("pyproject.toml", ""),
            deep: format!("DEEP = {sum}\n"),
            broken: "BROKEN = \"1 +\"\n",
            strings: "@.kind == 'Constant' && @.text != 'none'",
        },
        Deep {
            plugin: lang_typescript,
            ext: "ts",
            manifest: ("tsconfig.json", "{}"),
            deep: format!("export const DEEP = {sum};\n"),
            broken: "export const BROKEN = \"1 +\";\n",
            strings: "@.kind == 'StringLiteral'",
        },
    ];
    for host in hosts {
        let config = format!(
            "plugins = [{}]\nextends = [\"design/recommended\"]\ninjections = [{{ id = \"cel\", files = [\"*.{}\"], select = \"$..?({})\", language = \"cel\" }}]\n",
            entry(&(host.plugin)()),
            host.ext,
            host.strings,
        );
        let (q, deep) = (format!("q.{}", host.ext), format!("deep.{}", host.ext));
        let dir = project(
            &config,
            &[host.manifest, (&q, host.broken), (&deep, &host.deep)],
        );

        let (_, gaps) = said(&checked(&dir));

        assert_eq!(gaps.len(), 2, "{gaps:?}");
        assert!(
            gaps.iter()
                .any(|gap| gap.0 == json!(deep) && gap.1.contains("nests deeper")),
            "{gaps:?}"
        );
        assert!(
            gaps.iter()
                .any(|gap| gap.0 == json!(q) && gap.1.contains("does not parse")),
            "{gaps:?}"
        );
    }
}
