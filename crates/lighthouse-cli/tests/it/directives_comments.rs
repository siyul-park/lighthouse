//! Suppression directives are read from the comments of the language they are
//! in: a Rust fence of a Markdown document holds Rust comments, and a Markdown
//! document holds HTML comments.

use serde_json::{Value, json};
use tempfile::TempDir;

use crate::{cache_fixtures::write, mcp::Client};

const INJECTION: &str = "injections = [{ id = \"markdown-code\", files = [\"**/*.md\"], select = \"$..?(@.kind == 'code_block')\", languageFrom = \"$.lang\", context = { example = true, info = { select = \"$.info\" } } }]\n";

fn project(files: &[(&str, &str)]) -> Option<TempDir> {
    let go = lighthouse_test_support::lang_go()?;
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project(&format!(
            "plugins = [{{ id = \"lang-go\", path = {:?} }}, {{ id = \"lang-markdown\", path = {:?} }}]\nextends = [\"core/recommended\"]\n{INJECTION}[rules]\n\"design/exported-doc\" = \"warn\"\n",
            go.to_str().unwrap(),
            lighthouse_test_support::lang_markdown().to_str().unwrap(),
        )),
    );
    write(dir.path(), "go.mod", "module example.com/demo\n\ngo 1.22\n");
    for (name, text) in files {
        write(dir.path(), name, text);
    }
    Some(dir)
}

fn check(dir: &TempDir) -> Value {
    Client::start(dir.path())
        .tool(
            "check",
            json!({"rule": ["design/exported-doc", "core/no-unused-allow"], "detail": "full"}),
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
    let Some(dir) = project(&[(
        "README.md",
        "# Doc\n\n```go\npackage sample\n\nfunc Open() {} // lighthouse:disable-line design/exported-doc -- shown\n\nfunc Close() {}\n```\n",
    )]) else {
        return;
    };

    let found = check(&dir);

    assert_eq!(found["summary"]["allowed"], 1, "{found}");
    assert_eq!(
        rules(&found)
            .iter()
            .filter(|r| **r == "design/exported-doc")
            .count(),
        1,
        "{found}"
    );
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
    let Some(dir) = project(&[(
        "main.go",
        "package main\n\n// lighthouse:disable-next-line go/cross-build -- builds elsewhere\nfunc main() {}\n\n// lighthouse:disable-next-line go/no-such-rule -- a typo\nfunc other() {}\n",
    )]) else {
        return;
    };

    let said = messages(&check(&dir), "core/no-unused-allow");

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
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project(&format!(
            "plugins = [{{ id = \"lang-markdown\", path = {:?} }}, {{ id = \"lang-yaml\", path = {:?} }}]\nextends = [\"core/recommended\"]\n[rules]\n\"core/max-lines\" = {{ level = \"warn\", params = {{ max = 3 }} }}\n",
            lighthouse_test_support::lang_markdown().to_str().unwrap(),
            lighthouse_test_support::lang_yaml().to_str().unwrap(),
        )),
    );
    for (name, text) in files {
        write(dir.path(), name, text);
    }
    dir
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

    assert_eq!(found["summary"]["allowed"], 2, "{found}");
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
            "core/allow-reason",
            "core/no-unused-allow",
            "core/max-lines",
        ],
    );

    // lighthouse.toml is over the limit of three lines too.
    let mut rules = rules(&found);
    rules.retain(|rule| *rule != "core/max-lines");
    rules.sort_unstable();
    assert_eq!(
        rules,
        ["core/allow-reason", "core/no-unused-allow"],
        "{found}"
    );
}

#[test]
fn an_id_the_catalog_does_not_know_is_not_removed_by_a_fix_and_a_known_one_is() {
    let typo = "# lighthouse:disable-next-line core/max-linez -- a typo\nkey: value\n";
    let stale = "# lighthouse:disable-next-line core/max-lines -- stale\nkey: value\n";
    let dir = documents(&[("typo.yaml", typo), ("stale.yaml", stale)]);

    let found = check_rules(&dir, &["core/no-unused-allow", "core/max-lines"]);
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

    crate::review::lighthouse(dir.path())
        .args([
            "check",
            "--fix",
            "--unsafe-fixes",
            "--rule",
            "core/no-unused-allow",
            "--rule",
            "core/max-lines",
        ])
        .output()
        .unwrap();

    let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap();
    assert_eq!(
        read("typo.yaml"),
        typo,
        "no edit says what the id should be"
    );
    assert_eq!(
        read("stale.yaml"),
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
    let Some(dir) = project(&[(
        "README.md",
        "# Doc\n\n```go\npackage sample\n\n// lighthouse:disable-next-line design/exported-doc -- shown\n\nfunc Open() {}\n```\n",
    )]) else {
        return;
    };

    let said = messages(&check(&dir), "core/no-unused-allow");

    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].contains("design/exported-doc` suppresses nothing"),
        "{said:?}"
    );
}

#[test]
fn a_finding_a_directive_allows_is_remembered_and_listed_with_its_directive() {
    let Some(dir) = project(&[(
        "a.go",
        "package sample\n\nfunc Open() {} // lighthouse:disable-line design/exported-doc -- kept for the wire\n",
    )]) else {
        return;
    };
    let mut client = Client::start(dir.path());
    let found = client
        .tool(
            "check",
            json!({"rule": ["design/exported-doc"], "detail": "full"}),
        )
        .unwrap();
    assert_eq!(found["summary"]["allowed"], 1, "{found}");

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
    assert_eq!(shown["allowance"]["line"], 3, "{shown}");
    assert_eq!(shown["allowance"]["justification"], "kept for the wire");

    let rule = client
        .tool("rule_show", json!({"id": "design/exported-doc"}))
        .unwrap();
    assert_eq!(rule["suppressions"]["inSource"], 1, "{rule}");
}
