//! A fix writes text of several lines into a region of a host file with the
//! prefix the host writes before each line of the region, or says why it
//! cannot.

use crate::support::{lighthouse, project, read, write};
use lighthouse_test_support::entry;
use std::{path::PathBuf, process::Output};
use tempfile::TempDir;

const RULE: &str = "design/no-single-line-bodies";

/// A project of the host file `name`, holding `text`, whose `select` is Go.
fn host(plugin: PathBuf, name: &str, select: &str, text: &str) -> TempDir {
    configured("", plugin, name, select, text)
}

/// The same, with `more` in the spec of the project.
fn configured(more: &str, plugin: PathBuf, name: &str, select: &str, text: &str) -> TempDir {
    let config = format!(
        "plugins = [{}, {}]\nextends = [\"design/recommended\"]\ninjections = [{{ id = \"code\", files = [\"{name}\"], {select} }}]\n{more}",
        entry(&lighthouse_test_support::lang_go()),
        entry(&plugin),
    );
    let dir = project(&config, &[(name, text)]);
    write(&dir, "go.mod", "module example.com/demo\n\ngo 1.26\n");
    dir
}

fn yaml(text: &str) -> TempDir {
    let select = "select = \"$.documents[0]['code']\", language = \"go\"";
    host(
        lighthouse_test_support::lang_yaml(),
        "code.yaml",
        select,
        text,
    )
}

fn fix(dir: &TempDir) -> Output {
    lighthouse(dir.path())
        .args(["check", "--no-store", "--fix", "--rule", RULE])
        .output()
        .unwrap()
}

/// The host file `name` of `dir` stays `text`, and the run says why.
fn refused(dir: &TempDir, name: &str, text: &str, reason: &str) {
    let out = fix(dir);
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(said.contains(RULE), "no finding: {said}");
    assert!(said.contains(reason), "{said}");
    assert_eq!(read(dir, name), text);
}

#[test]
fn a_fix_in_a_yaml_block_scalar_indents_every_line_it_writes() {
    let dir = yaml("code: |\n  package p\n\n  func Plain() int { return 1 }\n");

    fix(&dir);

    assert_eq!(
        read(&dir, "code.yaml"),
        "code: |\n  package p\n\n  func Plain() int {\n  \treturn 1\n  }\n"
    );
}

#[test]
fn a_fix_in_a_fence_of_a_list_and_of_a_quote_keeps_their_prefixes() {
    let select = "select = \"$..?(@.kind == 'code_block')\", languageFrom = \"$.lang\"";
    let text = "- item\n\n  ```go\n  package p\n\n  func Listed() int { return 1 }\n  ```\n\n> ```go\n> package q\n>\n> func Quoted() int { return 1 }\n> ```\n";
    let dir = host(
        lighthouse_test_support::lang_markdown(),
        "doc.md",
        select,
        text,
    );

    fix(&dir);

    assert_eq!(
        read(&dir, "doc.md"),
        "- item\n\n  ```go\n  package p\n\n  func Listed() int {\n  \treturn 1\n  }\n  ```\n\n> ```go\n> package q\n>\n> func Quoted() int {\n> \treturn 1\n> }\n> ```\n"
    );
}

#[test]
fn a_fix_of_several_lines_in_a_quoted_yaml_scalar_is_refused() {
    let text = "code: \"package p; func Plain() int { return 1 }\"\n";

    refused(&yaml(text), "code.yaml", text, "starts inside a line");
}

/// A host that folds lines would join the statements a fix writes apart.
#[test]
fn a_fix_of_several_lines_in_a_folding_quoted_yaml_scalar_is_refused() {
    let text = "code: \"package p\n\n  func Plain(a int) int { a++; return a }\"\n";

    refused(&yaml(text), "code.yaml", text, "folds the lines");
}

#[test]
fn a_fix_of_several_lines_in_a_toml_string_is_refused() {
    let text = "code = \"package p; func Plain() int { return 1 }\"\n";
    let select = "select = \"$.code\", language = \"go\"";
    let dir = host(
        lighthouse_test_support::lang_toml(),
        "code.toml",
        select,
        text,
    );

    refused(&dir, "code.toml", text, "starts inside a line");
}

/// A local rule that puts the two lines `text` at `anchor` of a function named
/// `Plain`.
fn noted(dir: &TempDir, anchor: &str) {
    let rule = format!(
        r#"apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: local/noted
spec:
  title: Plain is noted
  context: A note says what the team decided.
  scope:
    subject: symbol
  languages:
    go: {{}}
  requirement: A function named Plain MUST be noted.
  severity: error
  check:
    type: cel
    select: function
    where: "object.name == 'Plain' && !request.file.text.contains('Noted.')"
    message: Plain has no note
    identity:
      subject: object.id
  fix:
    safety: safe
    type: cel
    edits: "[add({anchor}, '// Plain is one.\\n\\n// Noted.')]"
  examples:
    - name: plain
      language: go
      kind: invalid
      fixed:
        - path: example.go
          body: "package p\n\n// Noted.\nfunc Plain() {{}}\n"
      files:
        - path: example.go
          body: "package p\n\nfunc Plain() {{}}\n"
      expect:
        - line: 3
    - name: noted
      language: go
      kind: valid
      files:
        - path: example.go
          body: "package p\n"
"#
    );
    write(dir, ".lighthouse/rules/noted.yaml", rule);
}

fn quoted() -> TempDir {
    let select = "select = \"$..?(@.kind == 'code_block')\", languageFrom = \"$.lang\"";
    let text = "> ```go\n> package p\n>\n> func Plain() {}\n> ```\n";
    let enabled = "rules = { \"local/noted\" = \"error\" }\n";
    let markdown = lighthouse_test_support::lang_markdown();
    configured(enabled, markdown, "doc.md", select, text)
}

#[test]
fn lines_added_beside_a_declaration_of_a_region_get_its_prefix() {
    for (anchor, fixed) in [
        (
            "before(object)",
            "> ```go\n> package p\n>\n> // Plain is one.\n>\n> // Noted.\n> func Plain() {}\n> ```\n",
        ),
        (
            "after(object)",
            "> ```go\n> package p\n>\n> func Plain() {}\n> // Plain is one.\n>\n> // Noted.\n> ```\n",
        ),
    ] {
        let dir = quoted();
        noted(&dir, anchor);

        lighthouse(dir.path())
            .args(["check", "--no-store", "--fix", "--rule", "local/noted"])
            .output()
            .unwrap();

        assert_eq!(read(&dir, "doc.md"), fixed, "{anchor}");
    }
}

#[test]
fn lines_added_outside_every_declaration_of_a_region_are_refused() {
    let dir = quoted();
    noted(&dir, "start(request.file)");

    let out = lighthouse(dir.path())
        .args(["check", "--no-store", "--fix", "--rule", "local/noted"])
        .output()
        .unwrap();

    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        said.contains("no declaration of a region holds the place"),
        "{said}"
    );
    assert!(read(&dir, "doc.md").starts_with("> ```go\n"));
}

/// A rule whose programs are by language, one of which the host file is in and
/// the other its region.
const MARKED: &str = r#"apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: local/marked
spec:
  title: Nothing is marked
  context: A mark is work left.
  scope:
    subject: file
  requirement: A file MUST NOT hold MARK.
  severity: error
  languages:
    yaml:
      check:
        type: command
        command: [sh, -c, "awk '/MARK/ { print FILENAME \":\" NR \": marked\" }' \"$1\"", sh, "{{ request.file.path }}"]
      fix:
        type: command
        safety: safe
        command: [sed, "s/MARK/DONE/"]
        stdin: file
        output: stdout
    go:
      check:
        type: command
        command: [sh, -c, "echo \"$1:1: read as Go\"", sh, "{{ request.file.path }}"]
      fix:
        type: command
        safety: safe
        command: [sed, "s/MARK/GO/"]
        stdin: file
        output: stdout
  examples:
    - name: marked
      language: yaml
      kind: invalid
      fixed:
        - path: a.yaml
          body: "a: DONE\n"
      files:
        - path: a.yaml
          body: "a: MARK\n"
      expect:
        - line: 1
    - name: done
      language: yaml
      kind: valid
      files:
        - path: a.yaml
          body: "a: DONE\n"
"#;

#[test]
fn a_program_of_a_host_file_is_the_one_of_the_language_the_file_is_in() {
    let select = "select = \"$.documents[0]['code']\", language = \"go\"";
    let dir = configured(
        "rules = { \"local/marked\" = \"error\" }\n",
        lighthouse_test_support::lang_yaml(),
        "code.yaml",
        select,
        "code: |\n  package p\n\n  // MARK\n",
    );
    write(&dir, ".lighthouse/rules/marked.yaml", MARKED);

    let out = lighthouse(dir.path())
        .args(["check", "--no-store", "--fix", "--rule", "local/marked"])
        .output()
        .unwrap();

    assert_eq!(
        read(&dir, "code.yaml"),
        "code: |\n  package p\n\n  // DONE\n",
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A folded comment would swallow the declaration below it.
#[test]
fn lines_added_into_a_folded_yaml_block_are_refused() {
    let text = "code: >\n  package p\n\n  func Plain() {}\n";
    let enabled = "rules = { \"local/noted\" = \"error\" }\n";
    let select = "select = \"$.documents[0]['code']\", language = \"go\"";
    let yaml = lighthouse_test_support::lang_yaml();
    let dir = configured(enabled, yaml, "code.yaml", select, text);
    noted(&dir, "before(object)");

    let out = lighthouse(dir.path())
        .args(["check", "--no-store", "--fix", "--rule", "local/noted"])
        .output()
        .unwrap();

    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("folds the lines"), "{said}");
    assert_eq!(read(&dir, "code.yaml"), text);
}
