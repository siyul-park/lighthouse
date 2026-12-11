//! The hooks of a project with the sandbox off: the project is checked, and
//! a hook blocks on what the check finds, with no trust step in between.

use std::fs;

use serde_json::json;
use tempfile::TempDir;

use crate::agent::{BIG, edit, hook, stop};

/// A project that turns the sandbox off and fails files over three lines.
fn sandbox_off() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("lighthouse.toml"),
        lighthouse_test_support::project(
            "[sandbox]\nenabled = false\n[rules]\n\"core/max-lines\" = { level = \"error\", options = { max = 3 } }\n",
        ),
    )
    .unwrap();
    fs::write(dir.path().join("big.txt"), BIG).unwrap();
    dir
}

#[test]
fn a_project_with_the_sandbox_off_is_checked_by_its_hooks() {
    let dir = sandbox_off();

    let (code, told) = hook(dir.path(), &["post-tool-use"], &edit(dir.path(), "big.txt"));
    let told = told.expect("the hook blocks on the finding");
    assert_eq!(code, 0);
    assert_eq!(told["decision"], "block", "{told}");
    assert!(
        told["reason"].as_str().unwrap().contains("core/max-lines"),
        "{told}"
    );

    // The next hook of the same session blocks again: there is no
    // once-per-session notice anymore.
    let (code, told) = hook(dir.path(), &["post-tool-use"], &edit(dir.path(), "big.txt"));
    assert_eq!(code, 0);
    assert_eq!(told.expect("the hook blocks again")["decision"], "block");

    let mut other = edit(dir.path(), "big.txt");
    other["session_id"] = json!("s2");
    let (code, told) = hook(dir.path(), &["post-tool-use"], &other);
    assert_eq!(code, 0);
    assert_eq!(
        told.expect("another session blocks too")["decision"],
        "block"
    );
}

#[test]
fn stop_says_nothing_when_the_session_edited_nothing() {
    let dir = sandbox_off();

    assert_eq!(
        hook(dir.path(), &["stop"], &stop(dir.path(), false)),
        (0, None)
    );
    assert_eq!(
        hook(dir.path(), &["stop"], &stop(dir.path(), false)),
        (0, None)
    );
}

#[test]
fn the_prompt_and_session_start_hooks_run_and_the_check_blocks() {
    let dir = sandbox_off();
    let prompt = json!({
        "session_id": "s1",
        "cwd": dir.path().to_str().unwrap(),
        "hook_event_name": "UserPromptSubmit",
        "prompt": "use a smaller file",
    });
    let start = json!({
        "session_id": "s1",
        "cwd": dir.path().to_str().unwrap(),
        "hook_event_name": "SessionStart",
        "source": "startup",
    });

    assert_eq!(hook(dir.path(), &["user-prompt-submit"], &prompt).0, 0);
    assert_eq!(hook(dir.path(), &["session-start"], &start).0, 0);
    let (_, told) = hook(dir.path(), &["post-tool-use"], &edit(dir.path(), "big.txt"));
    assert_eq!(told.expect("the check blocks")["decision"], "block");
}
