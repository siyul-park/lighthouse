//! Suppression directives are read from the comments of the language they are
//! in: a Rust fence of a Markdown document holds Rust comments, and a Markdown
//! document holds HTML comments.

use crate::support::{lighthouse, read, write};
use lighthouse_test_support::entry;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::mcp::Client;

const INJECTION: &str = "injections = [{ id = \"markdown-code\", files = [\"**/*.md\"], select = \"$..?(@.kind == 'code_block')\", languageFrom = \"$.lang\", context = { example = true, info = { select = \"$.info\" } } }]\n";

fn project(files: &[(&str, &str)]) -> TempDir {
    let config = format!(
        "plugins = [{}, {}]\nextends = [\"core/recommended\"]\n{INJECTION}[rules]\n\"design/exported-doc\" = \"warn\"\n",
        entry(&lighthouse_test_support::lang_go()),
        entry(&lighthouse_test_support::lang_markdown()),
    );
    let dir = crate::support::project(&config, files);
    write(&dir, "go.mod", "module example.com/demo\n\ngo 1.22\n");
    dir
}

fn check(dir: &TempDir) -> Value {
    Client::start(dir.path())
        .tool(
            "check",
            json!({"rule": ["design/exported-doc", "core/no-unused-directive"], "detail": "full"}),
        )
        .unwrap()
}

fn rules(found: &Value) -> Vec<&str> {
    found["findings"]
        .as_array()
        .map(|all| all.iter().filter_map(|f| f["rule"].as_str()).collect())
        .unwrap_or_default()
}

#[test]
fn a_directive_in_a_fence_is_read_with_the_syntax_of_the_fence() {
    let dir = project(&[(
        "README.md",
        "# Doc\n\n```go\npackage sample\n\nfunc Open() {} // lighthouse:disable-line design/exported-doc -- shown\n\nfunc Close() {}\n```\n",
    )]);

    let found = check(&dir);

    assert_eq!(found["counts"]["allowed"], 1, "{found}");
    assert_eq!(
        rules(&found)
            .iter()
            .filter(|r| **r == "design/exported-doc")
            .count(),
        1,
        "{found}"
    );
}

/// `*` of an injection's `files` crosses `/`, unlike that of an override.
#[test]
fn an_injection_pattern_without_a_slash_selects_a_host_file_in_a_directory() {
    let dir = project(&[(
        "docs/a.md",
        "# Doc\n\n```go\npackage sample\n\nfunc Open() {}\n```\n",
    )]);
    let config = dir.path().join("lighthouse.toml");
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, text.replace("**/*.md", "*.md")).unwrap();

    let found = check(&dir);

    assert_eq!(found["status"], "findings", "{found}");
    assert_eq!(rules(&found), ["design/exported-doc"], "{found}");
}

fn messages(found: &Value, rule: &str) -> Vec<String> {
    found["findings"]
        .as_array()
        .map(|all| {
            all.iter()
                .filter(|f| f["rule"] == rule)
                .filter_map(|f| f["message"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn a_rule_of_the_pack_of_a_listed_plugin_is_a_rule_of_the_catalog() {
    let dir = project(&[(
        "main.go",
        "package main\n\n// lighthouse:disable-next-line go/cross-build -- builds elsewhere\nfunc main() {}\n\n// lighthouse:disable-next-line go/no-such-rule -- a typo\nfunc other() {}\n",
    )]);

    let said = messages(&check(&dir), "core/no-unused-directive");

    assert_eq!(said.len(), 2, "{said:?}");
    assert!(
        said[0].contains("go/cross-build` suppresses nothing"),
        "{said:?}"
    );
    assert!(
        said[1].contains("go/no-such-rule` names no rule of the catalog"),
        "{said:?}"
    );
}

/// A project of Markdown and YAML files whose limit is three lines.
fn documents(files: &[(&str, &str)]) -> TempDir {
    let config = format!(
        "plugins = [{}, {}]\nextends = [\"core/recommended\"]\n[rules]\n\"core/max-lines\" = {{ level = \"warn\", params = {{ max = 3 }} }}\n",
        entry(&lighthouse_test_support::lang_markdown()),
        entry(&lighthouse_test_support::lang_yaml()),
    );
    crate::support::project(&config, files)
}

#[test]
fn a_directive_in_an_html_comment_or_a_yaml_comment_suppresses_a_finding_of_the_file() {
    let dir = documents(&[
        (
            "a.md",
            "<!-- lighthouse:disable core/max-lines -- a long reference -->\n# Title\n\nline\nline\nline\n",
        ),
        (
            "b.yaml",
            "# lighthouse:disable core/max-lines -- a long table\na: 1\nb: 2\nc: 3\nd: 4\n",
        ),
        ("c.yaml", "a: 1\nb: 2\nc: 3\nd: 4\n"),
    ]);

    let found = check_rules(&dir, &["core/max-lines"]);

    assert_eq!(found["counts"]["allowed"], 2, "{found}");
    let files: Vec<&str> = found["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["location"]["path"].as_str())
        .collect();
    assert!(files.contains(&"c.yaml"), "{found}");
    assert!(
        !files.contains(&"a.md") && !files.contains(&"b.yaml"),
        "{found}"
    );
}

#[test]
fn a_directive_of_a_document_without_a_reason_or_with_nothing_to_suppress_is_reported() {
    let dir = documents(&[
        (
            "a.md",
            "<!-- lighthouse:disable-next-line core/max-lines -->\n# Title\n",
        ),
        (
            "b.yaml",
            "# lighthouse:disable-next-line core/max-lines -- stale\nkey: value\n",
        ),
    ]);

    let found = check_rules(
        &dir,
        &[
            "core/directive-reason",
            "core/no-unused-directive",
            "core/max-lines",
        ],
    );

    // lighthouse.toml is over the limit of three lines too.
    let mut rules = rules(&found);
    rules.retain(|rule| *rule != "core/max-lines");
    rules.sort_unstable();
    assert_eq!(
        rules,
        ["core/directive-reason", "core/no-unused-directive"],
        "{found}"
    );
}

#[test]
fn an_id_the_catalog_does_not_know_is_not_removed_by_a_fix_and_a_known_one_is() {
    let typo = "# lighthouse:disable-next-line core/max-linez -- a typo\nkey: value\n";
    let stale = "# lighthouse:disable-next-line core/max-lines -- stale\nkey: value\n";
    let dir = documents(&[("typo.yaml", typo), ("stale.yaml", stale)]);

    let found = check_rules(&dir, &["core/no-unused-directive", "core/max-lines"]);
    let known: Vec<(&str, &Value)> = found["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["location"]["path"].as_str().unwrap(),
                &f["evidence"]["known"],
            )
        })
        .collect();
    assert!(known.contains(&("typo.yaml", &json!(false))), "{found}");
    assert!(known.contains(&("stale.yaml", &json!(true))), "{found}");

    lighthouse(dir.path())
        .args([
            "check",
            "--fix",
            "--unsafe-fixes",
            "--rule",
            "core/no-unused-directive",
            "--rule",
            "core/max-lines",
        ])
        .output()
        .unwrap();

    assert_eq!(
        read(&dir, "typo.yaml"),
        typo,
        "no edit says what the id should be"
    );
    assert_eq!(
        read(&dir, "stale.yaml"),
        "key: value\n",
        "the stale directive is removed"
    );
}

fn check_rules(dir: &TempDir, ids: &[&str]) -> Value {
    Client::start(dir.path())
        .tool("check", json!({"rule": ids, "detail": "full"}))
        .unwrap()
}

#[test]
fn a_directive_in_a_fence_that_suppresses_nothing_is_reported_like_any_other() {
    let dir = project(&[(
        "README.md",
        "# Doc\n\n```go\npackage sample\n\n// lighthouse:disable-next-line design/exported-doc -- shown\n\nfunc Open() {}\n```\n",
    )]);

    let said = messages(&check(&dir), "core/no-unused-directive");

    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].contains("design/exported-doc` suppresses nothing"),
        "{said:?}"
    );
}

#[test]
fn a_finding_a_directive_allows_is_remembered_and_listed_with_its_directive() {
    let dir = project(&[(
        "a.go",
        "package sample\n\nfunc Open() {} // lighthouse:disable-line design/exported-doc -- kept for the wire\n",
    )]);
    let mut client = Client::start(dir.path());
    let found = client
        .tool(
            "check",
            json!({"rule": ["design/exported-doc"], "detail": "full"}),
        )
        .unwrap();
    assert_eq!(found["counts"]["allowed"], 1, "{found}");

    let listed = client
        .tool("review_list", json!({"status": "suppressed"}))
        .unwrap();
    let text = listed.to_string();
    assert!(text.contains("inSource"), "{listed}");
    assert!(text.contains("design/exported-doc"), "{listed}");

    let fingerprint = listed["groups"][0]["files"]["a.go"][0][2]
        .as_str()
        .unwrap()
        .to_owned();
    let shown = client
        .tool("review_show", json!({"fingerprint": fingerprint}))
        .unwrap();
    assert_eq!(shown["standing"], "allowed", "{shown}");
    assert_eq!(shown["suppression"]["line"], 3, "{shown}");
    assert_eq!(shown["suppression"]["justification"], "kept for the wire");

    let rule = client
        .tool("rule_show", json!({"id": "design/exported-doc"}))
        .unwrap();
    assert_eq!(rule["suppressions"]["inSource"], 1, "{rule}");
}
