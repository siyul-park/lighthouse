//! The syntax trees of host files: what an injection selects from, however
//! deep a file nests.

use crate::support::{json, lighthouse, project, write};
use lighthouse_test_support::{entry, lang_go, lang_markdown};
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
