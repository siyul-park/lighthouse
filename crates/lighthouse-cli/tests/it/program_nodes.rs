//! A program that does not say what it reads keeps an answer with no findings
//! for as long as the project is as it was, so that after a run that could not
//! finish only the program that failed starts again. An answer with findings
//! is not kept: what caused them may be outside the project. Stand-ins log
//! each run, outside the project.

use crate::support::{lighthouse, write};
use lighthouse_test_support::entry;
use std::{fs, path::Path};

use tempfile::TempDir;

use super::serve;

/// A local rule that runs `script` under `scope`.
fn rule(name: &str, scope: &str, script: &str) -> String {
    format!(
        "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/{name}\nspec:\n  title: Probe\n  context: A probe.\n  scope: {{ subject: {scope} }}\n  requirement: The tool MUST pass.\n  severity: error\n  check:\n    type: command\n    files: [a.txt]\n    command: [sh, {script}]\n  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{{ path: bad.txt, body: hello }}]\n      expect: [{{ line: 1 }}]\n    - name: good\n      language: text\n      kind: valid\n      files: [{{ path: good.txt, body: bye }}]\n"
    )
}

/// The project, and beside it the stand-ins' logs and the file whose presence
/// lets the flaky one pass.
struct Probes {
    dir: TempDir,
    outside: TempDir,
}

fn probes() -> Probes {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let at = |name: &str| outside.path().join(name).to_str().unwrap().to_owned();
    write(
        dir.path(),
        "lighthouse.toml",
        lighthouse_test_support::project(
            "plugins = []\n[sandbox]\nenabled = false\n[rules]\n\"local/steady\" = \"error\"\n\"local/flaky\" = \"error\"\n",
        ),
    );
    write(
        dir.path(),
        ".lighthouse/rules/steady.yaml",
        rule("steady", "project", "tools/steady.sh"),
    );
    write(
        dir.path(),
        ".lighthouse/rules/flaky.yaml",
        rule("flaky", "file", "tools/flaky.sh"),
    );
    write(
        dir.path(),
        "tools/steady.sh",
        format!("echo run >> \"{}\"\n", at("steady.log")),
    );
    write(
        dir.path(),
        "tools/flaky.sh",
        format!(
            "echo run >> \"{}\"\ntest -e \"{}\" || exit 2\n",
            at("flaky.log"),
            at("ready")
        ),
    );
    write(dir.path(), "a.txt", "a\n");
    Probes { dir, outside }
}

/// The exit code and the report of a check.
fn check(dir: &Path, args: &[&str]) -> (Option<i32>, String) {
    let out = lighthouse(dir)
        .args(["check", "--no-store", "--format", "json"])
        .args(args)
        .output()
        .unwrap();
    (out.status.code(), String::from_utf8(out.stdout).unwrap())
}

/// The runs of the steady and of the flaky program so far.
fn runs(probes: &Probes) -> (usize, usize) {
    let count = |name: &str| {
        fs::read_to_string(probes.outside.path().join(name))
            .unwrap_or_default()
            .lines()
            .count()
    };
    (count("steady.log"), count("flaky.log"))
}

#[test]
fn only_the_program_that_failed_starts_again_while_the_project_is_as_it_was() {
    let probes = probes();
    let dir = probes.dir.path();

    let failed = check(dir, &[]);
    assert_eq!((failed.0, runs(&probes)), (Some(3), (1, 1)), "{}", failed.1);

    let again = check(dir, &[]);
    assert_eq!((&again, runs(&probes)), (&failed, (1, 2)));

    write(probes.outside.path(), "ready", "");
    let passed = check(dir, &[]);
    assert_eq!((passed.0, runs(&probes)), (Some(0), (1, 3)), "{}", passed.1);
    assert_eq!((&check(dir, &[]), runs(&probes)), (&passed, (1, 3)));
    assert_eq!(check(dir, &["--no-cache"]), passed);
}

#[test]
fn an_edit_of_any_file_starts_the_programs_again() {
    let probes = probes();
    let dir = probes.dir.path();
    write(probes.outside.path(), "ready", "");
    let first = check(dir, &[]);

    write(dir, "unread.txt", "a file no rule names\n");

    assert_eq!(check(dir, &[]), first);
    assert_eq!(runs(&probes), (2, 2));
}

/// A local rule that runs `script` over the project and finds what exits 1.
fn status(name: &str, script: &str, more: &str) -> String {
    format!(
        "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/{name}\nspec:\n  title: Probe\n  context: A probe.\n  scope: {{ subject: project }}\n  requirement: The tool MUST pass.\n  severity: error\n{more}  check:\n    type: command\n    files: [a.txt]\n    command: [sh, {script}]\n    output: status\n    success: [0]\n{matrix}  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{{ path: bad.txt, body: hello }}]\n      expect: [{{ line: 1 }}]\n    - name: good\n      language: text\n      kind: valid\n      files: [{{ path: good.txt, body: bye }}]\n",
        matrix = if more.is_empty() {
            ""
        } else {
            "    matrix: items\n"
        },
    )
}

/// A project at `dir` with the rules named, the sandbox off.
fn configured(dir: &Path, plugins: &str, rules: &str) {
    write(
        dir,
        "lighthouse.toml",
        lighthouse_test_support::project(&format!(
            "plugins = [{plugins}]\n[sandbox]\nenabled = false\n[rules]\n{rules}"
        )),
    );
}

#[test]
fn a_finding_is_made_again_when_what_caused_it_is_outside_the_project() {
    let probes = probes();
    let dir = probes.dir.path();
    let fixed = probes.outside.path().join("fixed");
    let log = probes.outside.path().join("outside.log");
    configured(
        dir,
        "",
        "\"local/outside\" = \"error\"\n\"local/steady\" = \"error\"\n",
    );
    fs::remove_file(dir.join(".lighthouse/rules/flaky.yaml")).unwrap();
    write(
        dir,
        ".lighthouse/rules/outside.yaml",
        status("outside", "tools/outside.sh", ""),
    );
    write(
        dir,
        "tools/outside.sh",
        format!(
            "echo run >> \"{}\"\ntest -e \"{}\"\n",
            log.display(),
            fixed.display()
        ),
    );
    let found = check(dir, &[]);
    assert_eq!(found.0, Some(1), "{}", found.1);
    // A report cut to paths that hold none of it is not kept either.
    let scoped = check(dir, &["tools"]);
    assert_eq!(check(dir, &["tools"]), scoped);

    write(probes.outside.path(), "fixed", "");
    let clean = check(dir, &[]);

    assert_eq!(clean.0, Some(0), "{}", clean.1);
    assert_eq!(check(dir, &[]), clean);
    let ran = fs::read_to_string(log).unwrap().lines().count();
    assert_eq!((ran, runs(&probes).0), (4, 1), "only what found runs again");
}

#[test]
fn a_matrix_item_that_takes_a_variable_of_the_host_runs_every_time() {
    let probes = probes();
    let dir = probes.dir.path();
    let log = probes.outside.path().join("item.log");
    configured(
        dir,
        "",
        "\"local/item\" = { level = \"error\", params = { items = [{ PROBE = \"${HOME}\" }] } }\n\"local/flaky\" = \"error\"\n",
    );
    write(
        dir,
        ".lighthouse/rules/item.yaml",
        status(
            "item",
            "tools/item.sh",
            "  params:\n    properties:\n      items: { type: array, default: [], description: Items., items: { type: object } }\n",
        ),
    );
    write(
        dir,
        "tools/item.sh",
        format!("echo run >> \"{}\"\n", log.display()),
    );

    // `local/flaky` fails, so that no run is answered by the last report.
    let first = check(dir, &[]);
    let second = check(dir, &[]);

    assert_eq!(first, second);
    let ran = fs::read_to_string(log).unwrap_or_default().lines().count();
    assert_eq!(ran, 2, "{}", first.1);
}

#[test]
fn a_matrix_item_of_a_kept_program_that_takes_a_variable_runs_every_time() {
    let probes = probes();
    let dir = probes.dir.path();
    let log = probes.outside.path().join("item.log");
    configured(
        dir,
        "",
        "\"local/item\" = { level = \"error\", params = { items = [{ PROBE = \"${HOME}\" }] } }\n",
    );
    write(
        dir,
        ".lighthouse/rules/item.yaml",
        status(
            "item",
            r#"tools/item.sh, "{{ request.files }}""#,
            "  params:\n    properties:\n      items: { type: array, default: [], description: Items., items: { type: object } }\n",
        )
        .replace("subject: project", "subject: file")
        .replace("    matrix: items\n", "    matrix: items\n    independent: true\n"),
    );
    write(
        dir,
        "tools/item.sh",
        format!("echo run >> \"{}\"\n", log.display()),
    );

    // One server holds the graph, and with it the value the run of the other
    // rules had: the runs of this rule alone must not be answered from it.
    let runtime = serve::runtime();
    let _serving = serve::Serving::start(dir, runtime.path(), "1m");
    let served = |args: &[&str]| {
        serve::lighthouse(dir, runtime.path())
            .args(["check", "--no-store"])
            .args(args)
            .output()
            .unwrap()
    };
    served(&[]);
    served(&["--rule", "local/item"]);
    // A file the rule does not read: the last report no longer answers, the
    // node of the rule would.
    write(dir, "unread.txt", "u\n");
    served(&["--rule", "local/item"]);

    let ran = fs::read_to_string(log).unwrap_or_default().lines().count();
    assert_eq!(ran, 3);
}

#[test]
fn an_edit_of_a_replaced_module_starts_the_programs_again() {
    let plugin = lighthouse_test_support::lang_go();
    let outer = tempfile::tempdir().unwrap();
    let app = outer.path().join("app");
    let lib = outer.path().join("lib");
    let log = outer.path().join("probe.log");
    write(&lib, "go.mod", "module example.com/lib\n\ngo 1.22\n");
    let source = "package lib\n\n// N is n.\nconst N = 1\n";
    write(&lib, "lib.go", source);
    write(
        &app,
        "go.mod",
        "module demo\n\ngo 1.22\n\nrequire example.com/lib v0.0.0\n\nreplace example.com/lib => ../lib\n",
    );
    write(
        &app,
        "a.go",
        "package demo\n\nimport \"example.com/lib\"\n\n// A is a.\nconst A = lib.N\n",
    );
    write(&app, "a.txt", "a\n");
    configured(&app, &entry(&plugin), "\"local/probe\" = \"error\"\n");
    write(
        &app,
        ".lighthouse/rules/probe.yaml",
        status("probe", "tools/probe.sh", ""),
    );
    write(
        &app,
        "tools/probe.sh",
        format!(
            "echo run >> \"{}\"\n! grep -q BAD ../lib/lib.go\n",
            log.display()
        ),
    );
    let clean = check(&app, &[]);
    assert_eq!(clean.0, Some(0), "{}", clean.1);

    write(&lib, "lib.go", format!("{source}// BAD\n"));
    let found = check(&app, &[]);

    assert_eq!(found.0, Some(1), "{}", found.1);
}

#[test]
fn an_edit_of_an_ignored_source_starts_the_programs_again() {
    let plugin = lighthouse_test_support::lang_go();
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    write(dir, "go.mod", "module demo\n\ngo 1.22\n");
    write(dir, ".gitignore", "ignored.go\n");
    write(dir, "a.go", "package demo\n\n// A is a.\nconst A = n\n");
    write(dir, "ignored.go", "package demo\n\nconst n = 1\n");
    write(dir, "a.txt", "a\n");
    crate::support::git(dir, &["init", "-q"]);
    configured(dir, &entry(&plugin), "\"local/probe\" = \"error\"\n");
    write(
        dir,
        ".lighthouse/rules/probe.yaml",
        status("probe", "tools/probe.sh", ""),
    );
    write(dir, "tools/probe.sh", "! grep -q BAD ignored.go\n");
    let clean = check(dir, &[]);
    assert_eq!(clean.0, Some(0), "{}", clean.1);

    write(dir, "ignored.go", "package demo\n\nconst n = 1 // BAD\n");
    let found = check(dir, &[]);

    assert_eq!(found.0, Some(1), "{}", found.1);
}

/// The exit code of a check run with the host variable `LH_PROBE` as `value`.
fn check_with(dir: &Path, value: &str) -> Option<i32> {
    lighthouse(dir)
        .env("LH_PROBE", value)
        .args(["check", "--no-store"])
        .output()
        .unwrap()
        .status
        .code()
}

/// A project whose one rule is `yaml` as `local/host`, its program failing
/// unless `PROBE` is `ok`, and `set` as its configuration.
fn hosted(probes: &Probes, yaml: &str, set: &str) {
    let dir = probes.dir.path();
    configured(dir, "", set);
    fs::remove_file(dir.join(".lighthouse/rules/steady.yaml")).unwrap();
    fs::remove_file(dir.join(".lighthouse/rules/flaky.yaml")).unwrap();
    write(dir, ".lighthouse/rules/host.yaml", yaml);
    write(
        dir,
        "tools/host.sh",
        format!(
            "echo run >> \"{}\"\ntest \"$PROBE\" = ok || {{ echo 'a.txt:1: not ok'; exit 1; }}\n",
            probes.outside.path().join("host.log").display()
        ),
    );
}

const ITEMS: &str = "  params:\n    properties:\n      items: { type: array, default: [], description: Items., items: { type: object } }\n";

#[test]
fn a_report_is_not_recalled_when_a_program_env_takes_a_variable_of_the_host() {
    let probes = probes();
    let env = "    output: status\n    env: { PROBE: \"${LH_PROBE}\" }\n";
    let yaml = status("host", "tools/host.sh", "").replace("    output: status\n", env);
    hosted(&probes, &yaml, "\"local/host\" = \"error\"\n");
    let dir = probes.dir.path();

    assert_eq!(check_with(dir, "ok"), Some(0));
    assert_eq!(check_with(dir, "bad"), Some(1));
}

#[test]
fn a_report_is_not_recalled_when_a_matrix_item_takes_a_variable_of_the_host() {
    let probes = probes();
    let yaml = status("host", "tools/host.sh", ITEMS);
    let set = "\"local/host\" = { level = \"error\", params = { items = [{ PROBE = \"${LH_PROBE}\" }] } }\n";
    hosted(&probes, &yaml, set);
    let dir = probes.dir.path();

    assert_eq!(check_with(dir, "ok"), Some(0));
    assert_eq!(check_with(dir, "bad"), Some(1));
}

#[test]
fn a_finding_of_a_kept_program_is_not_recalled_when_its_matrix_takes_a_variable() {
    let probes = probes();
    let yaml = status("host", r#"tools/host.sh, "{{ request.files }}""#, ITEMS)
        .replace("subject: project", "subject: file")
        .replace(
            "    matrix: items\n",
            "    matrix: items\n    independent: true\n",
        );
    let set = "\"local/host\" = { level = \"error\", params = { items = [{ PROBE = \"${LH_PROBE}\" }] } }\n";
    hosted(&probes, &yaml, set);
    let dir = probes.dir.path();

    assert_eq!(check_with(dir, "bad"), Some(1));
    assert_eq!(check_with(dir, "ok"), Some(0));
}

#[test]
fn a_report_of_a_program_with_a_fixed_env_is_recalled() {
    let probes = probes();
    let env = "    output: status\n    env: { PROBE: ok }\n";
    let yaml = status("host", "tools/host.sh", "").replace("    output: status\n", env);
    hosted(&probes, &yaml, "\"local/host\" = \"error\"\n");
    let dir = probes.dir.path();

    assert_eq!(check_with(dir, "ok"), Some(0));
    assert_eq!(check_with(dir, "bad"), Some(0));

    let ran = fs::read_to_string(probes.outside.path().join("host.log")).unwrap();
    assert_eq!(ran.lines().count(), 1);
}

#[test]
fn a_server_that_fixed_keeps_what_its_programs_said_for_the_next_process() {
    let probes = probes();
    let dir = probes.dir.path();
    configured(dir, "", "\"local/steady\" = \"error\"\n");
    let runtime = serve::runtime();
    let serving = serve::Serving::start(dir, runtime.path(), "1m");
    let served = |args: &[&str]| {
        let mut command = serve::lighthouse(dir, runtime.path());
        command.args(["check", "--no-store"]).args(args);
        command.output().unwrap()
    };
    served(&[]);
    served(&["--fix"]);
    write(dir, "unread.txt", "a file no rule names\n");
    served(&[]);
    drop(serving);
    let before = runs(&probes).0;

    check(dir, &["--no-serve"]);

    assert_eq!((before, runs(&probes).0), (2, 2));
}

#[test]
fn a_fix_the_run_may_not_write_is_made_once_and_not_in_every_round() {
    let probes = probes();
    let dir = probes.dir.path();
    let log = probes.outside.path().join("fix.log");
    configured(
        dir,
        "",
        "\"local/first\" = \"error\"\n\"local/second\" = \"error\"\n",
    );
    let rule = |name: &str, file: &str, safety: &str, script: &str| {
        let fix = format!(
            "  fix:\n    type: command\n    safety: {safety}\n    command: [sh, {script}]\n    output: files\n"
        );
        let check = format!(
            "  check:\n    type: cel\n    select: file\n    where: \"object.path == \\\"{file}\\\" && object.lines > 1\"\n    message: Too long\n"
        );
        format!(
            "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/{name}\nspec:\n  title: Probe\n  context: A probe.\n  scope: {{ subject: file }}\n  requirement: The file MUST be short.\n  severity: error\n{check}{fix}  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{{ path: {file}, body: \"a\\nb\\n\" }}]\n      expect: [{{ line: 1 }}]\n      fixed: [{{ path: {file}, body: \"x\\n\" }}]\n    - name: good\n      language: text\n      kind: valid\n      files: [{{ path: {file}, body: \"a\\n\" }}]\n"
        )
    };
    write(
        dir,
        ".lighthouse/rules/first.yaml",
        rule("first", "a.txt", "safe", "tools/first.sh"),
    );
    write(
        dir,
        ".lighthouse/rules/second.yaml",
        rule("second", "b.txt", "unsafe", "tools/second.sh"),
    );
    write(dir, "tools/first.sh", "echo x > a.txt\n");
    write(
        dir,
        "tools/second.sh",
        format!("echo run >> \"{}\"\necho x > b.txt\n", log.display()),
    );
    write(dir, "a.txt", "a\nb\n");
    write(dir, "b.txt", "a\nb\n");

    let done = check(dir, &["--fix"]);

    assert_eq!(fs::read_to_string(dir.join("a.txt")).unwrap(), "x\n");
    assert_eq!(fs::read_to_string(dir.join("b.txt")).unwrap(), "a\nb\n");
    let ran = fs::read_to_string(log).unwrap_or_default().lines().count();
    assert_eq!(ran, 1, "{}", done.1);
}
