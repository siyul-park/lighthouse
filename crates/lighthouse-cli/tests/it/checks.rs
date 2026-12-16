//! `command` checks and rules that are not in force, through the binary,
//! over a text project with project-local rules.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use assert_cmd::Command;
use predicates::prelude::*;
use tempfile::TempDir;

/// The user-level directories of a process run in `dir`: kept inside the
/// project's own scratch space, so that a test never reads or writes the real
/// home (the user's `config.toml`, plugins and caches).
pub(crate) fn home(dir: &Path) -> [(&'static str, PathBuf); 3] {
    ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"].map(|name| (name, dir.join(".home")))
}

/// The user-level directories (the user's file, plugins) the sessions
/// this process opens itself read: one directory for the whole process, made
/// and put in place on first use, so that no such test reads or writes the
/// real ones. Programs the tests start get their own through [`home`].
pub(crate) fn user_home() -> &'static Path {
    static HOME: OnceLock<PathBuf> = OnceLock::new();
    HOME.get_or_init(|| {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join(".home");
        std::mem::forget(home);
        let moved = ["XDG_CONFIG_HOME", "XDG_DATA_HOME"]
            .map(|name| (name.to_owned(), Some(path.clone().into_os_string())));
        assert!(lighthouse_model::replace_vars(moved));
        path
    })
}

/// The binary in `dir`, with the user-level directories inside it:
/// nothing leaks between tests.
pub(crate) fn lighthouse(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("lighthouse").unwrap();
    cmd.current_dir(dir).envs(home(dir));
    cmd
}

pub(crate) fn write(dir: &Path, name: &str, text: &str) {
    let path = dir.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A local rule `local/probe` with `extra` after its spec lines.
pub(crate) fn rule(extra: &str) -> String {
    format!(
        "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/probe\nspec:\n  title: Probe\n  context: A probe.\n  scope: {{ subject: file }}\n  requirement: A file MUST NOT say hello.\n  severity: error\n{extra}  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{{ path: bad.txt, body: hello }}]\n      expect: [{{ line: 1 }}]\n    - name: good\n      language: text\n      kind: valid\n      files: [{{ path: good.txt, body: bye }}]\n"
    )
}

pub(crate) fn project(rule: &str) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project("plugins = []\n[rules]\n\"local/probe\" = \"error\"\n"),
    );
    write(dir.path(), ".lighthouse/rules/probe.yaml", rule);
    write(dir.path(), "a.txt", "hello\n");
    write(dir.path(), "bad.txt", "hello\n");
    dir
}

const LINT: &str = "if grep -q hello \"$1\"; then echo \"$1:1: says hello\"; exit 1; fi\n";

const BY_SCRIPT: &str =
    "  check:\n    type: command\n    command: [sh, tools/lint.sh, \"{{ request.file.path }}\"]\n";

fn scripted() -> TempDir {
    let dir = project(&rule(BY_SCRIPT));
    write(dir.path(), "tools/lint.sh", LINT);
    // The sandbox is off, so that the command check runs on a machine
    // whose sandbox does not work.
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project(
            "plugins = []\n[sandbox]\nenabled = false\n[rules]\n\"local/probe\" = \"error\"\n",
        ),
    );
    dir
}

#[test]
fn a_command_check_runs_and_reports_its_findings() {
    let dir = scripted();

    lighthouse(dir.path())
        .arg("check")
        .assert()
        .code(1)
        .stdout(predicate::str::contains(
            "a.txt:1:1: error local/probe: says hello",
        ));
}

#[test]
fn a_command_check_runs_the_script_an_argument_names() {
    let dir = scripted();
    lighthouse(dir.path()).arg("check").assert().code(1);

    write(
        dir.path(),
        "tools/lint.sh",
        "echo \"$1:1: changed\"; exit 1\n",
    );

    // Changing the script changes what the check reports: the script runs
    // as written, with no trust step in between.
    lighthouse(dir.path())
        .arg("check")
        .assert()
        .code(1)
        .stdout(predicate::str::contains("changed"));
}

/// The outcome of `lighthouse check` over a project whose command check is
/// `check` (lines under the `check:` key), as the exit code and the report.
fn checked(check: &str) -> (i32, String) {
    checked_at("file", check)
}

fn checked_at(subject: &str, check: &str) -> (i32, String) {
    let rule = rule(&format!("  check:\n    type: command\n{check}"));
    let dir = project(&rule.replace("subject: file", &format!("subject: {subject}")));
    let out = lighthouse(dir.path()).arg("check").output().unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

#[test]
fn a_program_ends_as_its_exit_code_and_its_output_say_for_every_exit_class() {
    let table: [(&str, &str, i32, &str); 7] = [
        // Findings by lines: exit 0 ran and found nothing; a code of `success` that
        // reports nothing is an error, not clean.
        (
            "command: [sh, -c, \"exit 0\", sh, \"{{ request.file.path }}\"]\n",
            "no codes",
            0,
            "",
        ),
        (
            "command: [sh, -c, \"exit 1\", sh, \"{{ request.file.path }}\"]\n",
            "1 prints nothing",
            3,
            "exited 1 and reported nothing",
        ),
        (
            "command: [sh, -c, \"echo \\\"$1:1: found\\\"; exit 1\", sh, \"{{ request.file.path }}\"]\n",
            "1 prints",
            1,
            "found",
        ),
        // Another code is an error: the analysis is incomplete.
        (
            "command: [sh, -c, \"exit 2\", sh, \"{{ request.file.path }}\"]\n",
            "2 is an error",
            3,
            "exited 2",
        ),
        // The codes can be remapped.
        (
            "command: [sh, -c, \"echo \\\"$1:1: found\\\"; exit 2\", sh, \"{{ request.file.path }}\"]\n    success: [0, 2]\n",
            "2 remapped",
            1,
            "found",
        ),
        (
            "command: [sh, -c, \"exit 1\", sh, \"{{ request.file.path }}\"]\n    success: [0]\n",
            "1 not ran",
            3,
            "exited 1",
        ),
        // A program that outlives its timeout is an error too.
        (
            "command: [sleep, \"5\"]\n    timeout: 1s\n",
            "timeout",
            3,
            "timed out",
        ),
    ];

    for (check, what, code, shown) in table {
        let (got, report) = checked(&format!("    {check}"));

        assert_eq!(got, code, "{what}: {report}");
        assert!(report.contains(shown), "{what}: {report}");
    }
}

#[test]
fn a_status_program_has_exactly_one_finding_when_it_fails_and_none_when_it_passes() {
    let failing = "    command: [sh, -c, \"echo broken >&2; exit 4\"]\n    output: status\n";
    let passing = "    command: [sh, -c, \"exit 0\"]\n    output: status\n";

    let (code, report) = checked_at("project", failing);
    let (clean, nothing) = checked_at("project", passing);

    assert_eq!(code, 1, "{report}");
    assert_eq!(report.matches("local/probe").count(), 1, "{report}");
    assert!(report.contains("broken"), "{report}");
    assert!(report.contains("1 error"), "{report}");
    assert_eq!(clean, 0, "{nothing}");
}

#[test]
fn a_line_that_is_only_a_path_places_the_finding_at_line_one_once_however_it_is_named() {
    // A tool that follows module declarations names a file once for each way
    // it reached it, and may name it by the path the file system resolves.
    let script = "printf '%s/a.txt\\n%s/a.txt\\n' \"$(pwd -P)\" \"$(pwd -P)\"; echo a.txt; exit 1";
    let (code, report) = checked_at(
        "project",
        &format!("    command: [sh, -c, {script:?}]\n    files: [\"a.txt\"]\n"),
    );

    assert_eq!(code, 1, "{report}");
    assert_eq!(report.matches("a.txt:1:1").count(), 1, "{report}");
    assert!(
        report.contains("Probe"),
        "the title is the message: {report}"
    );
}

#[test]
fn a_program_run_in_the_directory_of_its_file_names_it_and_places_its_findings_from_there() {
    let script = "cat >/dev/null; echo \"$1:1: here\"; echo \"../a.txt:1: up\"; exit 1";
    let rule = rule(&format!(
        "  check:\n    type: command\n    command: [sh, -c, {script:?}, sh, \"{{{{ request.file.path }}}}\"]\n    stdin: file\n    cwd: file\n    files: [\"sub/c.txt\"]\n"
    ));
    let dir = project(&rule);
    write(dir.path(), "sub/c.txt", "hello\n");
    let out = lighthouse(dir.path()).arg("check").output().unwrap();
    let report = String::from_utf8_lossy(&out.stdout);

    // `{{ request.file.path }}` is the name from the directory, and what the program prints
    // is placed from the directory too.
    assert!(
        report.contains("sub/c.txt:1:1: error local/probe: here"),
        "{report}"
    );
    assert!(
        report.contains("a.txt:1:1: error local/probe: up"),
        "{report}"
    );
}

#[test]
fn a_file_scope_check_in_the_directory_of_its_file_keeps_findings_in_the_files_beside_it() {
    // One run for a module file, with no `{{ request.file.path }}`: the program lints the files
    // beside it and places them from the module's directory.
    let script = "echo 'a.txt:1: beside'; echo '../a.txt:1: above'; exit 1";
    let rule = rule(&format!(
        "  check:\n    type: command\n    command: [sh, -c, {script:?}]\n    cwd: file\n    files: [\"**/m.mod\"]\n"
    ));
    let dir = project(&rule);
    write(dir.path(), "sub/m.mod", "module sub\n");
    write(dir.path(), "sub/a.txt", "x\n");
    let out = lighthouse(dir.path()).arg("check").output().unwrap();
    let report = String::from_utf8_lossy(&out.stdout);

    assert!(
        report.contains("sub/a.txt:1:1: error local/probe: beside"),
        "{report}"
    );
    assert!(
        report.contains("a.txt:1:1: error local/probe: above"),
        "{report}"
    );
}

#[test]
fn a_program_sees_the_variables_a_plugin_declares_and_its_own_env_overrides_them() {
    let script = "echo \"$1:1: seen=$PLUGIN_SEEN other=$PLUGIN_OTHER\"; exit 1";
    let rule = rule(&format!(
        "  check:\n    type: command\n    command: [sh, -c, {script:?}, sh, \"{{{{ request.file.path }}}}\"]\n    env: {{ PLUGIN_OTHER: own }}\n    files: [\"a.txt\"]\n"
    ));
    let dir = project(&rule);
    write(
        dir.path(),
        ".lighthouse/plugins/fake-model/lighthouse-plugin.toml",
        &format!(
            "apiVersion = \"lighthouse/v1alpha1\"\nkind = \"Plugin\"\n[metadata]\nname = \"fake-model\"\n[spec]\nversion = \"0\"\nenv = {{ PLUGIN_SEEN = \"yes\", PLUGIN_OTHER = \"plugin\" }}\n[spec.runtime]\ncommand = {:?}\n[spec.provides]\nmodels = [\"fake-model\"]\n",
            lighthouse_test_support::fake_model().join("fake-model")
        ),
    );
    let config = fs::read_to_string(dir.path().join("lighthouse.toml")).unwrap();
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::listing(&config, "\"fake-model\""),
    );
    let out = lighthouse(dir.path()).arg("check").output().unwrap();
    let report = String::from_utf8_lossy(&out.stdout);

    let err = String::from_utf8_lossy(&out.stderr);
    assert!(report.contains("seen=yes other=own"), "{report}{err}");
}

#[test]
fn a_secret_a_check_prints_never_reaches_a_finding() {
    let rule = rule(
        "  check:\n    type: command\n    command: [sh, -c, \"echo \\\"$1:1: key $TOKEN\\\"; exit 1\", sh, \"{{ request.file.path }}\"]\n    env: { TOKEN: \"${LIGHTHOUSE_CHECK_TEST_SECRET}\" }\n",
    );
    let dir = project(&rule);

    let out = lighthouse(dir.path())
        .env("LIGHTHOUSE_CHECK_TEST_SECRET", "sk-in-a-finding")
        .args(["check", "--format", "json"])
        .output()
        .unwrap();

    let report = String::from_utf8_lossy(&out.stdout);
    assert!(
        report.contains("key ${LIGHTHOUSE_CHECK_TEST_SECRET}"),
        "{report}"
    );
    assert!(!report.contains("sk-in-a-finding"), "{report}");
}

#[test]
fn command_check_gets_the_same_environment_as_a_fix_command() {
    let dir = project(&rule(
        "  check:\n    type: command\n    command: [sh, -c, \"test -n \\\"$HOME\\\" && test -n \\\"$LIGHTHOUSE_API_VERSION\\\" && test -z \\\"$LIGHTHOUSE_TEST_SECRET\\\" && echo \\\"$1:1: has the contract\\\"; exit 1\", sh, \"{{ request.file.path }}\"]\n",
    ));
    lighthouse(dir.path())
        .env("LIGHTHOUSE_TEST_SECRET", "leaked")
        .arg("check")
        .assert()
        .code(1)
        .stdout(predicate::str::contains("has the contract"));
}

#[test]
fn command_check_output_past_the_cap_is_incomplete_not_clean() {
    let dir = project(&rule(
        "  check:\n    type: command\n    command: [sh, -c, \"yes finding | head -c 2000000; exit 1\", sh, \"{{ request.file.path }}\"]\n",
    ));
    lighthouse(dir.path())
        .arg("check")
        .assert()
        .code(3)
        .stdout(predicate::str::contains("output cap"));
}

#[test]
fn a_deprecated_rule_is_not_enforced_and_does_not_break_the_run() {
    let dir = project(&rule(
        "  status: deprecated\n  check:\n    type: cel\n    select: file\n    where: object.lines > 0\n    message: m\n",
    ));
    lighthouse(dir.path()).arg("check").assert().success();
}

#[test]
fn a_proposed_rule_is_tested_by_rule_test_but_not_enforced() {
    let dir = project(&rule(
        "  status: proposed\n  check:\n    type: cel\n    select: file\n    where: object.path.startsWith(\"bad\")\n    message: m\n",
    ));
    // Nothing in the project is reported, though bad.txt would break the rule.
    lighthouse(dir.path()).arg("check").assert().success();
    lighthouse(dir.path())
        .args(["rule", "test", "local/probe"])
        .assert()
        .success();
}

#[test]
fn an_attribute_of_a_file_its_provider_does_not_state_is_an_error_naming_the_file_and_the_attribute()
 {
    let (code, report) = checked_at(
        "project",
        "    command: [sh, -c, \"exit 0\", sh, \"{{ request.file.edition }}\", \"{{ request.files }}\"]\n    files: [\"a.txt\"]\n",
    );

    assert_eq!(code, 3, "{report}");
    assert!(
        report.contains("`a.txt` has no `edition` attribute"),
        "{report}"
    );
}

/// What a program prints on stderr (`printf`'s format) and the code it exits
/// with, as a check that reads its findings from stderr.
fn on_stderr(printed: &str, code: i32) -> (i32, String) {
    let script = format!("printf '{printed}' >&2; exit {code}");
    checked_at(
        "project",
        &format!("    command: [sh, -c, {script:?}]\n    stream: stderr\n    files: [\"a.txt\"]\n"),
    )
}

#[test]
fn a_program_on_stderr_has_the_lines_that_place_themselves_as_findings_and_the_rest_is_chatter() {
    let (code, report) = on_stderr(
        "# pkg\\na.txt:3:\\tx: call was not inlined\\nSee /tmp/x.log for full output.\\n",
        1,
    );

    assert_eq!(code, 1, "{report}");
    assert_eq!(report.matches("local/probe").count(), 1, "{report}");
    assert!(
        report.contains("a.txt:3:1: error local/probe: x: call was not inlined"),
        "{report}"
    );
}

#[test]
fn a_program_on_stderr_that_places_nothing_and_fails_is_incomplete_not_a_finding() {
    let (code, report) = on_stderr("Error: cannot load packages\\n", 1);

    assert_eq!(code, 3, "{report}");
    assert!(report.contains("printed no finding on stderr"), "{report}");
    assert!(report.contains("cannot load packages"), "{report}");
}

#[test]
fn a_program_on_stderr_that_prints_only_chatter_and_succeeds_is_clean() {
    let (code, report) = on_stderr("# pkg\\n", 0);

    assert_eq!(code, 0, "{report}");
}

/// A rule whose command prints `a.txt:1: $GOOS` and exits 1, run once for
/// each item of its option `platforms` (`matrix`), with `extra` besides.
fn matrixed(extra: &str) -> String {
    let rule = rule(&format!(
        "  params:\n    properties:\n      platforms:\n        type: array\n        items: {{ type: object, properties: {{ GOOS: {{ type: string }}, GOARCH: {{ type: string }} }} }}\n        default: []\n        description: The platforms to run for.\n    additionalProperties: false\n  check:\n    type: command\n    command: [sh, -c, 'echo \"a.txt:1: $GOOS\"; exit 1']\n    files: [\"a.txt\"]\n    matrix: platforms\n{extra}"
    ));
    rule.replace(
        "      expect: [{ line: 1 }]",
        "      params: { platforms: [{ GOOS: linux }] }\n      expect: [{ line: 1 }]",
    )
}

/// The outcome of `lighthouse check` over a project that sets `platforms` of
/// `matrixed` to `platforms` (TOML), as the exit code and the report.
fn matrix_checked(platforms: &str, extra: &str) -> (i32, String) {
    let dir = project(&matrixed(extra));
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project(&format!(
            "plugins = []\n[rules]\n\"local/probe\" = {{ level = \"error\", params = {{ platforms = {platforms} }} }}\n"
        )),
    );
    let out = lighthouse(dir.path()).arg("check").output().unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

#[test]
fn a_matrix_runs_the_program_once_per_item_and_prefixes_each_finding_with_the_item() {
    let (code, report) = matrix_checked(
        "[{ GOOS = \"linux\", GOARCH = \"arm64\" }, { GOOS = \"darwin\", GOARCH = \"amd64\" }]",
        "",
    );

    assert_eq!(code, 1, "{report}");
    assert!(
        report.contains("GOARCH=arm64 GOOS=linux: linux"),
        "{report}"
    );
    assert!(
        report.contains("GOARCH=amd64 GOOS=darwin: darwin"),
        "{report}"
    );
    assert_eq!(report.matches("local/probe").count(), 2, "{report}");
}

#[test]
fn an_empty_matrix_runs_nothing_and_is_clean_not_incomplete() {
    let (code, report) = matrix_checked("[]", "");

    assert_eq!(code, 0, "{report}");
}

#[test]
fn a_matrix_item_that_sets_a_variable_env_has_is_refused() {
    let (code, report) = matrix_checked("[{ GOOS = \"linux\" }]", "    env: { GOOS: darwin }\n");

    assert_eq!(code, 3, "{report}");
    assert!(report.contains("`matrix` item sets `GOOS`"), "{report}");
}

#[test]
fn a_matrix_naming_a_missing_option_is_refused_when_the_rule_loads() {
    let rule = rule(
        "  check:\n    type: command\n    command: [sh, -c, \"exit 0\"]\n    matrix: platforms\n",
    );
    let dir = project(&rule);

    lighthouse(dir.path())
        .arg("check")
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "`matrix` names `platforms`, which is not an option",
        ));
}

const CEL_SAYS_HELLO: &str = "  check:\n    type: cel\n    select: file\n    where: object.path.startsWith(\"bad\")\n    message: from cel\n";

const COMMAND_SAYS_HELLO: &str = "type: command\n        command: [sh, -c, 'if grep -q hello \"$1\"; then echo \"$1:1: from command\"; exit 1; fi', sh, \"{{ request.file.path }}\"]\n";

/// A rule of file subjects whose own `check` is `own` and whose `text`
/// language gives `block`, with the sandbox off.
fn overridden(own: &str, block: &str) -> TempDir {
    let rule = rule(&format!(
        "{own}  languages:\n    text:\n      check:\n        {block}"
    ));
    let dir = project(&rule);
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project(
            "plugins = []\n[sandbox]\nenabled = false\n[rules]\n\"local/probe\" = \"error\"\n",
        ),
    );
    dir
}

/// `lighthouse rule test` over the text examples of `local/probe`: it ran
/// some, and none failed.
fn passes_its_examples(dir: &Path) {
    lighthouse(dir)
        .args(["rule", "test", "local/probe", "--language", "text"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains(" 0 failure(s)")
                .and(predicate::str::contains(" 0 run(s)").not()),
        );
}

fn reported(dir: &Path) -> String {
    let out = lighthouse(dir).arg("check").output().unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn a_command_block_of_a_language_judges_its_files_in_place_of_a_cel_check() {
    let dir = overridden(CEL_SAYS_HELLO, COMMAND_SAYS_HELLO);

    let report = reported(dir.path());

    assert!(
        report.contains("a.txt:1:1: error local/probe: from command"),
        "{report}"
    );
    assert!(!report.contains("from cel"), "{report}");
    passes_its_examples(dir.path());
}

#[test]
fn a_cel_block_of_a_language_judges_its_files_in_place_of_a_command_check() {
    let own = "  check:\n    type: command\n    command: [sh, -c, 'echo \"$1:1: from command\"; exit 1', sh, \"{{ request.file.path }}\"]\n";
    let block = "type: cel\n        select: file\n        where: object.path.startsWith(\"bad\")\n        message: from cel\n";
    let dir = overridden(own, block);

    let report = reported(dir.path());

    assert!(
        report.contains("bad.txt:1:1: error local/probe: from cel"),
        "{report}"
    );
    assert!(
        !report.contains("a.txt"),
        "the command does not judge a text file: {report}"
    );
    assert!(!report.contains("from command"), "{report}");
    passes_its_examples(dir.path());
}

/// A rule of file subjects judged by `own`, whose `go` language requires a
/// capability the text provider lacks and whose `text` language gives `block`
/// (none when empty).
fn gated(own: &str, block: &str) -> TempDir {
    let go = "      check:\n        type: command\n        command: [sh, -c, 'exit 0']\n        requires: [complete-references]\n";
    let text = if block.is_empty() {
        "    text: {}\n".to_owned()
    } else {
        format!("    text:\n      check:\n        {block}")
    };
    let rule = rule(&format!("{own}  languages:\n    go:\n{go}{text}"));
    let dir = project(&rule);
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project(
            "plugins = []\n[sandbox]\nenabled = false\n[rules]\n\"local/probe\" = \"error\"\n",
        ),
    );
    dir
}

#[test]
fn a_capability_a_language_block_requires_is_not_required_of_the_files_of_another_language() {
    let dir = gated(CEL_SAYS_HELLO, "");

    let report = reported(dir.path());

    assert!(
        report.contains("bad.txt:1:1: error local/probe: from cel"),
        "{report}"
    );
    assert!(!report.contains("missing capability"), "{report}");
}

#[test]
fn a_block_that_reads_the_directives_does_not_defer_the_blocks_of_other_languages() {
    let own = "  check:\n    type: cel\n    select: directive\n    where: 'false'\n    message: from directive\n";
    let dir = gated(own, COMMAND_SAYS_HELLO);

    let report = reported(dir.path());

    assert!(
        report.contains("a.txt:1:1: error local/probe: from command"),
        "a file without a directive is judged by the block of its language: {report}"
    );
}

#[test]
fn a_variable_a_language_check_declares_serves_the_fix_the_rule_gives() {
    let block = "type: cel\n        select: file\n        variables: [{ name: limit, expression: '1' }]\n        where: variables.limit > 0 && object.path.startsWith(\"bad\") && object.lines > 0\n        message: from cel\n";
    let fix = "  fix:\n    safety: safe\n    type: cel\n    edits: 'variables.limit > 0 ? [remove({\"start\": {\"line\": 1, \"col\": 1}, \"end\": {\"line\": 1, \"col\": 6}})] : []'\n";
    let rule = rule(&format!(
        "{fix}  languages:\n    text:\n      check:\n        {block}"
    ))
    .replace(
        "      expect: [{ line: 1 }]",
        "      expect: [{ line: 1 }]\n      fixed: [{ path: bad.txt, body: '' }]",
    );
    let dir = project(&rule);

    passes_its_examples(dir.path());
}

#[test]
fn a_command_over_the_project_runs_over_the_params_of_its_own_language() {
    let params = "  params:\n    properties:\n      platforms:\n        type: array\n        items: { type: object, properties: { GOOS: { type: string } } }\n        default: []\n        description: The platforms to run for.\n    additionalProperties: false\n";
    let text = "  languages:\n    text:\n      params: { platforms: [{ GOOS: linux }] }\n      check:\n        type: command\n        command: [sh, -c, 'echo \"a.txt:1: $GOOS\"; exit 1']\n        files: [\"a.txt\"]\n        matrix: platforms\n";
    let rule = rule(&format!("{params}{text}"))
        .replace("subject: file", "subject: project")
        .replace(
            "      expect: [{ line: 1 }]",
            "      params: { platforms: [{ GOOS: linux }] }\n      expect: [{ line: 1 }]",
        );
    let dir = project(&rule);

    let report = reported(dir.path());

    assert!(report.contains("GOOS=linux: linux"), "{report}");
}
