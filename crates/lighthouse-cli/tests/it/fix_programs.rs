//! The commands a fix runs: they run without any trust step, and a change to
//! the configuration, the rules or a program inside the project does not stop
//! them. The sandbox is off in these projects, so that the fix runs on a
//! machine whose sandbox does not work; the sandbox itself is tested
//! elsewhere.

use std::fs;

use predicates::prelude::*;

use crate::fix::{UPPERCASE, lighthouse, read, text_project, write};

/// `text_project`, with the sandbox off so that its command fix runs here.
fn open_project(rule: &str) -> tempfile::TempDir {
    let dir = text_project(rule);
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project(
            "plugins = []\n[sandbox]\nenabled = false\n[rules]\n\"local/shout\" = \"error\"\n",
        ),
    );
    dir
}

#[test]
fn a_command_fix_runs_without_any_trust_step() {
    let dir = open_project(UPPERCASE);

    lighthouse(dir.path())
        .args(["check", "--fix"])
        .assert()
        .stderr(predicate::str::contains("fixed local/shout [safe] a.txt"));
    assert_eq!(read(&dir, "a.txt"), "HELLO\n");
}

#[test]
fn a_change_to_the_configuration_or_the_rules_does_not_stop_a_fix() {
    let dir = open_project(UPPERCASE);
    write(dir.path(), "a.txt", "hello\n");

    let config = read(&dir, "lighthouse.toml");
    write(
        dir.path(),
        "lighthouse.toml",
        &format!("{config}# edited\n"),
    );
    lighthouse(dir.path())
        .args(["check", "--fix", "--dry-run"])
        .assert()
        .stderr(predicate::str::contains("would fix local/shout"));

    write(dir.path(), "lighthouse.toml", &config);
    lighthouse(dir.path())
        .args(["check", "--fix", "--dry-run"])
        .assert()
        .stderr(predicate::str::contains("would fix local/shout"));

    let rule = read(&dir, ".lighthouse/decisions/shout.yaml");
    write(
        dir.path(),
        ".lighthouse/decisions/shout.yaml",
        &rule.replace("tr a-z A-Z", "tr a-z B-Z"),
    );
    lighthouse(dir.path())
        .args(["check", "--fix", "--dry-run"])
        .assert()
        .stderr(predicate::str::contains("would fix local/shout"));
}

#[test]
fn a_fix_table_in_lighthouse_toml_is_still_refused() {
    let dir = text_project(UPPERCASE);
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project(
            "plugins = []\n[fix]\ncommands = \"allow\"\n[rules]\n\"local/shout\" = \"error\"\n",
        ),
    );

    lighthouse(dir.path())
        .args(["check", "--fix"])
        .assert()
        .code(2);
    assert_eq!(read(&dir, "a.txt"), "hello\n");
}

#[test]
fn a_program_inside_the_project_runs_as_written() {
    let dir = open_project(UPPERCASE);
    write(
        dir.path(),
        "tools/shout.sh",
        "#!/bin/sh\ntr a-z A-Z < \"$1\"\n",
    );
    let rule = read(&dir, ".lighthouse/decisions/shout.yaml").replace(
        "command: [sh, \"-c\", \"tr a-z A-Z < \\\"$1\\\"\", sh, \"{{ request.file.path }}\"]",
        "command: [\"./tools/shout.sh\", \"{{ request.file.path }}\"]",
    );
    write(dir.path(), ".lighthouse/decisions/shout.yaml", &rule);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.path().join("tools/shout.sh");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    lighthouse(dir.path())
        .args(["check", "--fix", "--dry-run"])
        .assert()
        .stderr(predicate::str::contains("would fix local/shout"));

    // Editing the program changes what the fix does: the program runs as
    // written, with no trust step in between. The script is idempotent, so
    // the fix converges: the check fires on any non-empty file, and a script
    // that appended on every run would never stop.
    write(
        dir.path(),
        "tools/shout.sh",
        "#!/bin/sh\nif grep -q '^pwned$' \"$1\"; then cat \"$1\"; else cat \"$1\"; echo pwned; fi\n",
    );

    lighthouse(dir.path())
        .args(["check", "--fix"])
        .assert()
        .stderr(predicate::str::contains("fixed local/shout [safe] a.txt"));
    assert_eq!(read(&dir, "a.txt"), "hello\npwned\n");
}
