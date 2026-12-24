//! The findings of a `command` rule as nodes of the graph: which of them an
//! edit runs again.

use std::{collections::BTreeMap, fs, path::Path, time::Duration};

use lighthouse_engine::Run;
use lighthouse_spec::Catalog;

/// A rule whose program runs over `a.txt` only and does not say what it reads.
const PROBE: &str = "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/probe\nspec:\n  title: Probe\n  context: A probe.\n  scope: { subject: file }\n  requirement: The tool MUST pass.\n  severity: error\n  check:\n    type: command\n    files: [a.txt]\n    command: [\"true\"]\n  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{ path: a.txt, body: hello }]\n      expect: [{ line: 1 }]\n    - name: good\n      language: text\n      kind: valid\n      files: [{ path: a.txt, body: bye }]\n";

/// Writes `file` as of long enough ago for the graph to tell it from a file
/// changed since.
fn write(project: &Path, file: &str, text: &str, age: Duration) {
    let path = project.join(file);
    fs::write(&path, text).unwrap();
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - age)
        .unwrap();
}

fn check(project: &Path, cache: &Path) -> Run {
    let files = BTreeMap::from([("probe.yaml".to_owned(), PROBE.to_owned())]);
    let local = Catalog::from_local(files, &lighthouse_test_support::cel()).unwrap();
    let catalog = Catalog::overlay(lighthouse_test_support::bundled(), &local).unwrap();
    let mut registry = lighthouse_test_support::registry();
    lighthouse_checks::with_local(
        &lighthouse_test_support::composition(),
        &mut registry,
        &catalog,
    )
    .unwrap();
    let config = lighthouse_spec::Config::parse_inline(
        "plugins = [\"core\", \"local\"]\n[sandbox]\nenabled = false\n[rules]\n\"local/probe\" = \"error\"\n",
    )
    .unwrap();
    lighthouse_engine::Engine::new(registry, config, &catalog, project)
        .unwrap()
        .with_cache(cache.to_owned(), 1 << 30)
        .check(&[], &[])
        .unwrap()
}

#[test]
fn an_edit_runs_no_command_finding_of_a_file_its_rule_has_no_program_for() {
    let (project, cache) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let hour = Duration::from_secs(3600);
    for file in ["a.txt", "b.txt", "c.txt", "d.txt"] {
        write(project.path(), file, "hello\n", hour);
    }
    check(project.path(), cache.path());

    write(project.path(), "d.txt", "hello\n# a comment\n", hour / 2);
    let run = check(project.path(), cache.path());

    // Only `a.txt` has a program, which may read `d.txt`.
    assert_eq!(
        (run.timings.findings_run, run.timings.findings_green),
        (1, 3)
    );
}
