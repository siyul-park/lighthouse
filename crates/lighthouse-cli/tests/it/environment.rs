//! What the process environment decides: colour, the XDG directories, and the
//! generated reference docs.

use std::{fs, path::Path};

use crate::checks::{lighthouse, write};

/// The ANSI escape that starts a style.
const ESCAPE: &str = "\u{1b}[";

fn help(dir: &Path, envs: &[(&str, &str)], flags: &[&str]) -> String {
    let mut command = lighthouse(dir);
    command.env_remove("NO_COLOR").env_remove("CLICOLOR_FORCE");
    for (name, value) in envs {
        command.env(name, value);
    }
    let out = command.args(flags).arg("--help").output().unwrap();
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn no_color_wins_over_a_forced_color_and_the_flag_wins_over_both() {
    let dir = tempfile::tempdir().unwrap();
    assert!(
        help(dir.path(), &[("CLICOLOR_FORCE", "1")], &[]).contains(ESCAPE),
        "CLICOLOR_FORCE colours the help"
    );
    assert!(
        !help(
            dir.path(),
            &[("CLICOLOR_FORCE", "1"), ("NO_COLOR", "1")],
            &[]
        )
        .contains(ESCAPE),
        "NO_COLOR removes it"
    );
    assert!(!help(dir.path(), &[], &[]).contains(ESCAPE));
    assert!(help(dir.path(), &[("NO_COLOR", "1")], &["--color", "always"]).contains(ESCAPE));
    assert!(
        !help(
            dir.path(),
            &[("CLICOLOR_FORCE", "1")],
            &["--color", "never"]
        )
        .contains(ESCAPE)
    );
    assert!(help(dir.path(), &[("LIGHTHOUSE_COLOR", "always")], &[]).contains(ESCAPE));
}

#[test]
fn docs_check_covers_the_command_and_tool_references() {
    let dir = tempfile::tempdir().unwrap();
    lighthouse(dir.path())
        .args(["docs", "generate", "--reference"])
        .assert()
        .success();
    for page in ["docs/cli.md", "docs/mcp.md"] {
        assert!(dir.path().join(page).is_file(), "{page}");
    }
    lighthouse(dir.path())
        .args(["docs", "check", "--reference"])
        .assert()
        .success();
    let cli = fs::read_to_string(dir.path().join("docs/cli.md")).unwrap();
    assert!(cli.contains("lighthouse rule show"), "{cli}");
    let mcp = fs::read_to_string(dir.path().join("docs/mcp.md")).unwrap();
    assert!(mcp.contains("review_resolve"), "{mcp}");

    for page in ["docs/cli.md", "docs/mcp.md"] {
        let path = dir.path().join(page);
        let text = fs::read_to_string(&path).unwrap();
        write(dir.path(), page, "stale\n");
        lighthouse(dir.path())
            .args(["docs", "check", "--reference"])
            .assert()
            .code(1);
        fs::write(&path, text).unwrap();
        lighthouse(dir.path())
            .args(["docs", "check", "--reference"])
            .assert()
            .success();
    }
}
