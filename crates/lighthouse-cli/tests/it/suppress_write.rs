//! `review resolve --suppress` by a person writes the directive where the
//! finding is, in the form each language declares, and routes the suppression
//! to the judgment log when the target cannot hold one.

use std::{fs, path::PathBuf};

use serde_json::Value;
use tempfile::TempDir;

use crate::{
    cache_fixtures::write,
    review::{lighthouse, records, stdout},
};

const NAME_WORDS: &str = "design/max-name-words";
const INJECTION: &str = "injections = [{ id = \"markdown-code\", files = [\"**/*.md\"], select = \"$..?(@.kind == 'code_block')\", languageFrom = \"$.lang\", context = { example = true, info = { select = \"$.info\" } } }]\n";

/// A project of the languages in `plugins`, with `top` lines of project
/// configuration and `rules` of rule configuration.
fn project(
    plugins: &[(&str, PathBuf)],
    (top, rules): (&str, &str),
    files: &[(&str, &str)],
) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let listed: Vec<String> = plugins
        .iter()
        .map(|(id, path)| format!("{{ id = \"{id}\", path = {:?} }}", path.to_str().unwrap()))
        .collect();
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project(&format!(
            "plugins = [{}]\nextends = [\"design/recommended\", \"design/strict\"]\n{top}[rules]\n{rules}",
            listed.join(", ")
        )),
    );
    write(
        dir.path(),
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    write(dir.path(), "go.mod", "module example.com/demo\n\ngo 1.22\n");
    for (name, text) in files {
        write(dir.path(), name, text);
    }
    dir
}

fn rust(rules: &str, files: &[(&str, &str)]) -> TempDir {
    project(
        &[("lang-rust", lighthouse_test_support::lang_rust())],
        ("", rules),
        files,
    )
}

/// The fingerprint of the finding of `rule` in `file`, after a check.
fn fingerprint(dir: &TempDir, rule: &str, file: &str) -> String {
    let out = stdout(lighthouse(dir.path()).args([
        "check", "--format", "json", "--detail", "full", "--rule", rule,
    ]));
    let found = records(&out)[0]["findings"].as_array().cloned().unwrap();
    found
        .iter()
        .find(|f| f["rule"] == rule && f["location"]["path"] == file)
        .unwrap_or_else(|| panic!("no {rule} finding in {file}: {out}"))["fingerprint"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// `review resolve --suppress` by the person at the keyboard, as JSON.
fn suppress(dir: &TempDir, rule: &str, file: &str, why: &str) -> Value {
    let fingerprint = fingerprint(dir, rule, file);
    let output = lighthouse(dir.path())
        .args([
            "review",
            "resolve",
            &fingerprint,
            "--judgment",
            "fail",
            "--suppress",
            why,
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{out}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    records(&out).remove(0)
}

fn read(dir: &TempDir, file: &str) -> String {
    fs::read_to_string(dir.path().join(file)).unwrap()
}

/// How many findings of `rule` a later check still reports, and how many a
/// directive allows.
fn reported(dir: &TempDir, rule: &str) -> (usize, u64) {
    let out = stdout(lighthouse(dir.path()).args([
        "check", "--format", "json", "--detail", "full", "--rule", rule,
    ]));
    let found = records(&out).remove(0);
    (
        found["findings"].as_array().map_or(0, Vec::len),
        found["summary"]["allowed"].as_u64().unwrap_or(0),
    )
}

#[test]
fn a_rust_finding_gets_a_directive_above_its_declaration_after_the_doc() {
    let dir = rust(
        "",
        &[(
            "src/lib.rs",
            "/// Runs.\npub fn run_the_whole_thing_now() {}\n",
        )],
    );

    let said = suppress(&dir, NAME_WORDS, "src/lib.rs", "a wire name");

    assert_eq!(said["suppression"]["kind"], "inSource", "{said}");
    assert_eq!(said["suppression"]["file"], "src/lib.rs");
    assert_eq!(said["suppression"]["line"], 2);
    assert_eq!(
        read(&dir, "src/lib.rs"),
        "/// Runs.\n// lighthouse:disable-next-line design/max-name-words -- a wire name\npub fn run_the_whole_thing_now() {}\n"
    );
    assert_eq!(reported(&dir, NAME_WORDS), (0, 1));
    let log = read(&dir, ".lighthouse/judgments.jsonl");
    assert!(
        !log.contains("\"Suppression\""),
        "no record for a directive: {log}"
    );
}

#[test]
fn a_finding_in_a_file_at_its_line_limit_is_suppressed_in_the_log_and_says_why() {
    let source = "/// Runs.\npub fn run_the_whole_thing_now() {}\n";
    let dir = rust(
        "\"core/max-lines\" = { level = \"warn\", params = { max = 2 } }\n",
        &[("src/lib.rs", source)],
    );

    let said = suppress(&dir, NAME_WORDS, "src/lib.rs", "a wire name");

    assert_eq!(said["suppression"]["kind"], "external", "{said}");
    let refused = said["suppression"]["refused"].as_str().unwrap();
    assert!(refused.contains("core/max-lines"), "{refused}");
    assert_eq!(read(&dir, "src/lib.rs"), source, "nothing was written");
    assert_eq!(reported(&dir, NAME_WORDS), (0, 0), "the log hides it");
    assert!(
        read(&dir, ".lighthouse/judgments.jsonl").contains("a wire name"),
        "the external suppression is recorded"
    );
}

#[test]
fn a_toml_or_yaml_file_gets_a_file_directive_before_its_first_line_of_content() {
    let dir = project(
        &[
            ("lang-toml", lighthouse_test_support::lang_toml()),
            ("lang-yaml", lighthouse_test_support::lang_yaml()),
        ],
        (
            "",
            "\"core/max-lines\" = { level = \"warn\", params = { max = 3 } }\n",
        ),
        &[
            ("a.toml", "# the table\n\na = 1\nb = 2\nc = 3\nd = 4\n"),
            ("b.yaml", "a: 1\nb: 2\nc: 3\nd: 4\n"),
        ],
    );

    let toml = suppress(&dir, "core/max-lines", "a.toml", "a long table");
    let yaml = suppress(&dir, "core/max-lines", "b.yaml", "a long table");

    assert_eq!(toml["suppression"]["kind"], "inSource", "{toml}");
    assert_eq!(yaml["suppression"]["kind"], "inSource", "{yaml}");
    assert_eq!(
        read(&dir, "a.toml"),
        "# the table\n\n# lighthouse:disable core/max-lines -- a long table\na = 1\nb = 2\nc = 3\nd = 4\n"
    );
    assert_eq!(
        read(&dir, "b.yaml"),
        "# lighthouse:disable core/max-lines -- a long table\na: 1\nb: 2\nc: 3\nd: 4\n"
    );
}

#[test]
fn a_markdown_file_gets_an_own_line_comment_after_its_front_matter() {
    let dir = project(
        &[("lang-markdown", lighthouse_test_support::lang_markdown())],
        (
            "",
            "\"core/max-lines\" = { level = \"warn\", params = { max = 4 } }\n",
        ),
        &[("a.md", "---\ntitle: A\n---\n# Title\n\nline\nline\n")],
    );

    let said = suppress(&dir, "core/max-lines", "a.md", "a long reference");

    assert_eq!(said["suppression"]["kind"], "inSource", "{said}");
    assert_eq!(
        read(&dir, "a.md"),
        "---\ntitle: A\n---\n<!-- lighthouse:disable core/max-lines -- a long reference -->\n# Title\n\nline\nline\n"
    );
}

#[test]
fn a_disable_after_the_front_matter_of_a_document_covers_the_whole_file() {
    let dir = project(
        &[("lang-markdown", lighthouse_test_support::lang_markdown())],
        (
            "",
            "\"core/max-lines\" = { level = \"warn\", params = { max = 1 } }\n",
        ),
        &[(
            "a.md",
            "---\ntitle: A\n---\n<!-- lighthouse:disable core/max-lines -- a long reference -->\n# Title\n",
        )],
    );

    // The finding is on line 2, in the front matter.
    let out = stdout(lighthouse(dir.path()).args(["check", "--format", "json", "a.md"]));
    let found = records(&out).remove(0);
    assert_eq!(found["counts"]["allowed"], 1, "{found}");
    assert_eq!(found["status"], "clean", "{found}");
}

#[test]
fn a_go_finding_gets_a_blank_comment_line_between_its_doc_and_the_directive() {
    let Some(go) = lighthouse_test_support::lang_go() else {
        return;
    };
    let dir = project(
        &[("lang-go", go)],
        ("", ""),
        &[(
            "a.go",
            "package sample\n\n// RunTheWholeThingNow runs.\nfunc RunTheWholeThingNow() {}\n",
        )],
    );

    let said = suppress(&dir, NAME_WORDS, "a.go", "a wire name");

    assert_eq!(said["suppression"]["kind"], "inSource", "{said}");
    assert_eq!(
        read(&dir, "a.go"),
        "package sample\n\n// RunTheWholeThingNow runs.\n//\n//lighthouse:disable-next-line design/max-name-words -- a wire name\nfunc RunTheWholeThingNow() {}\n"
    );
    assert_eq!(reported(&dir, NAME_WORDS), (0, 1));
    if let Ok(out) = std::process::Command::new("gofmt")
        .args(["-l", "a.go"])
        .current_dir(dir.path())
        .output()
    {
        assert_eq!(String::from_utf8_lossy(&out.stdout), "", "gofmt is a no-op");
    }
}

#[test]
fn a_go_directive_goes_after_the_directives_the_doc_already_ends_in() {
    let Some(go) = lighthouse_test_support::lang_go() else {
        return;
    };
    let dir = project(
        &[("lang-go", go)],
        ("", ""),
        &[(
            "a.go",
            "package sample\n\n// RunTheWholeThingNow runs.\n//\n//go:noinline\nfunc RunTheWholeThingNow() {}\n",
        )],
    );

    suppress(&dir, NAME_WORDS, "a.go", "a wire name");

    assert_eq!(
        read(&dir, "a.go"),
        "package sample\n\n// RunTheWholeThingNow runs.\n//\n//go:noinline\n//lighthouse:disable-next-line design/max-name-words -- a wire name\nfunc RunTheWholeThingNow() {}\n"
    );
}

#[test]
fn a_finding_in_code_embedded_in_a_document_gets_the_directive_of_the_document() {
    let Some(go) = lighthouse_test_support::lang_go() else {
        return;
    };
    let dir = project(
        &[
            ("lang-go", go),
            ("lang-markdown", lighthouse_test_support::lang_markdown()),
        ],
        (INJECTION, ""),
        &[(
            "README.md",
            "# Doc\n\n```go\npackage sample\n\nfunc RunTheWholeThingNow() {}\n```\n",
        )],
    );

    let said = suppress(&dir, NAME_WORDS, "README.md", "shown");

    assert_eq!(said["suppression"]["kind"], "inSource", "{said}");
    assert!(
        read(&dir, "README.md").starts_with("<!-- lighthouse:disable design/max-name-words"),
        "no comment in the code of the fence"
    );
}

#[test]
fn a_python_finding_gets_a_comment_line_with_the_indentation_of_its_declaration() {
    let Some(python) = lighthouse_test_support::lang_python() else {
        return;
    };
    let dir = project(
        &[("lang-python", python)],
        ("", ""),
        &[(
            "a.py",
            "class Box:\n    def run_the_whole_thing_now(self):\n        return 1\n",
        )],
    );

    let said = suppress(&dir, NAME_WORDS, "a.py", "a wire name");

    assert_eq!(said["suppression"]["kind"], "inSource", "{said}");
    assert_eq!(
        read(&dir, "a.py"),
        "class Box:\n    # lighthouse:disable-next-line design/max-name-words -- a wire name\n    def run_the_whole_thing_now(self):\n        return 1\n"
    );
}

#[test]
fn a_json_file_declares_no_comment_syntax_so_its_suppression_is_external() {
    let source = "{\n  \"a\": 1,\n  \"b\": 2,\n  \"c\": 3\n}\n";
    let dir = project(
        &[],
        (
            "",
            "\"core/max-lines\" = { level = \"warn\", params = { max = 4 } }\n",
        ),
        &[("data.json", source)],
    );

    let said = suppress(&dir, "core/max-lines", "data.json", "a data file");

    assert_eq!(said["suppression"]["kind"], "external", "{said}");
    let refused = said["suppression"]["refused"].as_str().unwrap();
    assert!(refused.contains("declares no comment syntax"), "{refused}");
    assert_eq!(read(&dir, "data.json"), source, "nothing was written");
    assert_eq!(reported(&dir, "core/max-lines"), (0, 0), "the log hides it");
}

#[test]
fn a_generated_file_would_lose_a_directive_so_its_suppression_is_external() {
    let source = format!("fn wide() {{ let _ = {}1; }}\n", "1 + ".repeat(40));
    let dir = project(
        &[("lang-rust", lighthouse_test_support::lang_rust())],
        (
            "generated = { files = [\"src/lib.rs\"] }\n",
            "\"core/max-len\" = { level = \"warn\", params = { enabled = true } }\n",
        ),
        &[("src/lib.rs", &source)],
    );

    let said = suppress(&dir, "core/max-len", "src/lib.rs", "generated");

    assert_eq!(said["suppression"]["kind"], "external", "{said}");
    let refused = said["suppression"]["refused"].as_str().unwrap();
    assert!(refused.contains("generated"), "{refused}");
    assert_eq!(read(&dir, "src/lib.rs"), source, "nothing was written");
}

#[test]
fn a_document_with_a_fence_keeps_the_directive_of_a_finding_outside_it() {
    let source = "# Title\n\nline\nline\n\n```text\nx\n```\n";
    let dir = project(
        &[("lang-markdown", lighthouse_test_support::lang_markdown())],
        (
            "",
            "\"core/max-lines\" = { level = \"warn\", params = { max = 4 } }\n",
        ),
        &[("a.md", source)],
    );

    let said = suppress(&dir, "core/max-lines", "a.md", "a long reference");

    assert_eq!(said["suppression"]["kind"], "inSource", "{said}");
    assert!(
        read(&dir, "a.md").starts_with("<!-- lighthouse:disable core/max-lines"),
        "{}",
        read(&dir, "a.md")
    );
}

const NO_TODO: &str = "design/no-todo";

#[test]
fn one_of_two_equal_comments_is_accepted_and_the_other_stays_reported() {
    let dir = rust(
        "",
        &[(
            "src/lib.rs",
            "pub fn a() -> u8 {\n    1 // TODO: later\n}\n\npub fn b() -> u8 {\n    1 // TODO: later\n}\n",
        )],
    );

    let said = suppress(&dir, NO_TODO, "src/lib.rs", "tracked");

    assert_eq!(said["suppression"]["kind"], "inSource", "{said}");
    assert_eq!(said["suppression"]["alsoAllowed"], Value::Null, "{said}");
    assert!(
        read(&dir, "src/lib.rs").contains("lighthouse:disable-next-line design/no-todo -- tracked"),
    );
    assert_eq!(reported(&dir, NO_TODO), (1, 1));
}

#[test]
fn a_comment_a_next_line_directive_would_join_gets_the_file_form() {
    let dir = rust(
        "",
        &[(
            "src/lib.rs",
            "// TODO: first\npub fn a() {}\n\n// TODO: second\npub fn b() {}\n",
        )],
    );

    let said = suppress(&dir, NO_TODO, "src/lib.rs", "tracked");

    assert_eq!(said["suppression"]["kind"], "inSource", "{said}");
    assert_eq!(said["suppression"]["alsoAllowed"], 1, "{said}");
    let written = read(&dir, "src/lib.rs");
    assert!(
        written.contains("// lighthouse:disable design/no-todo -- tracked\n"),
        "{written}"
    );
    assert_eq!(reported(&dir, NO_TODO), (0, 2));
}
