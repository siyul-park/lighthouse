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
