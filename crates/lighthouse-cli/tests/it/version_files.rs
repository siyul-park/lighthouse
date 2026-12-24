//! `rule test` gives each example the version files of the project root,
//! through the binary: a version manager's shim picks its toolchain from the
//! files above its directory, and an example's own directory has none.

use crate::support::{lighthouse, write};
use tempfile::TempDir;

const VERSION_FILE: &str = ".go-version";

/// A local rule whose command passes only where `.go-version` says go1.22:
/// the valid example does not write the file, so it gets the project's, and
/// the invalid one writes its own, which wins.
const NEEDS_VERSION_FILE: &str = "apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: local/probe
spec:
  title: Probe
  context: A tool picks its toolchain from the version file.
  scope: { subject: project }
  requirement: The toolchain MUST be selected.
  severity: error
  check:
    type: command
    command: [grep, -q, go1.22, .go-version]
    output: status
  examples:
    - name: good
      language: text
      kind: valid
      files: [{ path: good.txt, body: bye }]
    - name: bad
      language: text
      kind: invalid
      files: [{ path: .go-version, body: go1.21 }]
      expect: [{ line: 1 }]
";

/// A project of the rule, with the plugin of Go listed and the
/// version file at its root when `versioned`.
fn project(versioned: bool) -> TempDir {
    let dir = crate::support::project(
        "plugins = []\nversionFiles = [\".go-version\"]\n[rules]\n\"local/probe\" = \"error\"\n",
        &[(".lighthouse/rules/probe.yaml", NEEDS_VERSION_FILE)],
    );
    if versioned {
        write(&dir, VERSION_FILE, "go1.22\n");
    }
    dir
}

#[test]
fn an_example_runs_with_the_version_file_of_the_project_root() {
    let dir = project(true);

    lighthouse(dir.path())
        .args(["rule", "test", "local/probe"])
        .assert()
        .success();
}

#[test]
fn an_example_fails_when_the_project_root_has_no_version_file() {
    let dir = project(false);

    lighthouse(dir.path())
        .args(["rule", "test", "local/probe"])
        .assert()
        .failure();
}

/// A local rule about any file: the copy of the project's version file is not
/// of the example, and a file of that name the example writes is.
const JUDGES_EVERY_FILE: &str = "apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: local/pinned
spec:
  title: Pinned
  context: No file names the toolchain.
  scope: { subject: file }
  requirement: A file MUST NOT name the toolchain.
  severity: error
  check:
    type: cel
    where: request.file.text.contains('go1.22')
    message: names the toolchain
  examples:
    - name: the-copy-is-not-judged
      language: text
      kind: valid
      files: [{ path: good.txt, body: bye }]
    - name: its-own-is-judged
      language: text
      kind: invalid
      files: [{ path: .go-version, body: go1.22 }]
      expect: [{ line: 1 }]
    - name: its-own-below-the-root-is-judged
      language: text
      kind: invalid
      files: [{ path: sub/.go-version, body: go1.22 }]
      expect: [{ path: sub/.go-version, line: 1 }]
";

#[test]
fn a_rule_does_not_judge_the_version_file_an_example_gets() {
    let dir = crate::support::project(
        "plugins = []\nversionFiles = [\".go-version\"]\n[rules]\n\"local/pinned\" = \"error\"\n",
        &[(".lighthouse/rules/pinned.yaml", JUDGES_EVERY_FILE)],
    );
    write(&dir, VERSION_FILE, "go1.22\n");

    lighthouse(dir.path())
        .args(["rule", "test", "local/pinned"])
        .assert()
        .success();
}
