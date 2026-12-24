//! The finding of a `status` program is its failure: its identity leaves out
//! what the program printed, and the evidence holds it, with the paths made
//! relative, so a judgment expires when the program says something else.

use crate::review::fingerprint_of;
use crate::support::{lighthouse, write};
use serde_json::Value;
use tempfile::TempDir;

/// A project whose rule `local/say` runs `tools/say.sh a.txt`.
fn saying(script: &str, more: &str) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    write(
        &dir,
        "lighthouse.toml",
        lighthouse_test_support::project(
            "plugins = []\n[sandbox]\nenabled = false\n[rules]\n\"local/say\" = \"warn\"\n",
        ),
    );
    write(
        &dir,
        ".lighthouse/rules/say.yaml",
        format!(
            "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/say\nspec:\n  title: Say\n  context: A probe.\n  scope: {{ subject: file }}\n  requirement: The tool MUST pass.\n  severity: warn\n  check:\n    type: command\n    files: [a.txt]\n    command: [sh, tools/say.sh, \"{{{{ request.file.path }}}}\"]\n    output: status\n    success: [0]\n{more}  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{{ path: bad.txt, body: hello }}]\n      expect: [{{ line: 1 }}]\n    - name: good\n      language: text\n      kind: valid\n      files: [{{ path: good.txt, body: bye }}]\n"
        ),
    );
    write(&dir, "tools/say.sh", script);
    write(&dir, "a.txt", "one\n");
    dir
}

/// The exit code and the findings of a check of `dir`.
fn check(dir: &TempDir) -> (Option<i32>, Vec<Value>) {
    let out = lighthouse(dir.path())
        .args(["check", "--format", "json", "--detail", "full"])
        .output()
        .unwrap();
    let report = crate::support::records(&String::from_utf8(out.stdout).unwrap()).remove(0);
    (
        out.status.code(),
        report["findings"].as_array().cloned().unwrap_or_default(),
    )
}

fn only(dir: &TempDir) -> Value {
    let (_, mut found) = check(dir);
    assert_eq!(found.len(), 1, "{found:?}");
    found.remove(0)
}

#[test]
fn what_a_program_prints_does_not_identify_its_finding() {
    let dir = saying("echo \"took $$ ms\" >&2\nexit 1\n", "");

    let (first, second) = (only(&dir), only(&dir));

    assert_ne!(first["message"], second["message"]);
    assert_eq!(first["fingerprint"], second["fingerprint"]);
}

#[test]
fn a_judgment_expires_when_a_program_says_something_else() {
    for stream in [">&2", ""] {
        let dir = saying(&format!("cat \"$1\" {stream}\nexit 1\n"), "");
        let long = |middle: &str| {
            let x = "x".repeat(600);
            format!("{x}{middle}{x}\n")
        };
        write(&dir, "a.txt", long("one"));
        check(&dir);
        let finding = fingerprint_of(&dir, "local/say");
        lighthouse(dir.path())
            .args(["review", "resolve", &finding, "--judgment", "pass"])
            .assert()
            .success();
        assert_eq!(check(&dir).1, Vec::<Value>::new(), "{stream}");

        // The change is outside what the report shows.
        write(&dir, "a.txt", long("two"));

        let after = only(&dir).to_string();
        assert!(
            after.contains("judgment expired: evidence changed"),
            "{stream}: {after}"
        );
    }
}

#[test]
fn without_a_stream_the_evidence_holds_what_both_streams_say() {
    let dir = saying("echo warning >&2; cat \"$1\"; exit 1\n", "");
    let first = only(&dir);

    write(&dir, "a.txt", "two\n");

    assert_ne!(first["evidence"], only(&dir)["evidence"]);
}

#[test]
fn a_root_is_a_whole_path_component() {
    let script = "echo \"$PWD.log and $PWD/a.txt in $PWD.\" >&2\nexit 1\n";
    let dir = saying(script, "");

    let said = only(&dir)["evidence"]["output"].to_string();

    assert!(said.contains(".log and a.txt in .."), "{said}");
    assert!(!said.contains(" ..log") && said.contains("/"), "{said}");
}

#[test]
fn a_finding_is_the_same_wherever_the_project_is() {
    let script =
        "echo \"file://$PWD/a.txt, $PWD/a.txt in $PWD not /usr$PWD/a $PWD-b\" >&2\nexit 1\n";

    let (here, there) = (saying(script, ""), saying(script, ""));
    let (here, there) = (only(&here), only(&there));

    assert_eq!(here["fingerprint"], there["fingerprint"]);
    let said = here["evidence"]["output"].as_str().unwrap();
    assert!(said.contains("a.txt, a.txt in . not /usr/"), "{said}");
}

#[test]
fn under_a_stream_only_what_is_printed_there_is_a_finding() {
    let said = saying(
        "echo diff; echo 'exit status 1' >&2; exit 1\n",
        "    stream: stdout\n",
    );
    let failed = saying("echo 'no network' >&2; exit 1\n", "    stream: stdout\n");

    assert_eq!(only(&said)["evidence"]["output"], "diff");
    let (code, found) = check(&failed);
    assert_eq!((code, found), (Some(3), Vec::new()));
}

/// Two items of a matrix can have one label (`A=x B=y`), and are still two.
#[test]
fn a_finding_of_a_matrix_item_is_told_by_its_values() {
    let dir = saying(
        "if [ -z \"$B\" ] && grep -q fixed a.txt; then exit 0; fi\necho \"B=$B\" >&2\nexit 1\n",
        "    matrix: items\n  params:\n    properties:\n      items:\n        type: array\n        description: The items.\n        default: [{ A: \"x B=y\" }, { A: x, B: y }]\n        items: { type: object, properties: { A: { type: string }, B: { type: string } } }\n",
    );
    let (_, both) = check(&dir);
    assert_eq!(both.len(), 2, "{both:?}");
    let second = |found: &[Value]| {
        found
            .iter()
            .find(|f| f["evidence"]["output"].to_string().contains("B=y"))
            .map(|f| f["fingerprint"].clone())
    };

    write(&dir, "a.txt", "fixed\n");
    let (_, left) = check(&dir);

    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(second(&left), second(&both));
}
