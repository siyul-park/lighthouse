//! The agent integration through the binary: Claude Code hooks fed sample
//! payloads, and `init --agent claude-code` merging into existing files.

use std::{fs, path::Path, process::Command as Git};

use assert_cmd::Command;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::checks::home;

pub(crate) const BIG: &str = "a\nb\nc\nd\ne\nf\n";
const HELPER: &str = "pub fn run(x: Option<u8>) -> u8 {\n    x.unwrap()\n}\n";

pub(crate) fn lighthouse(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("lighthouse").unwrap();
    cmd.current_dir(dir)
        .envs(home(dir))
        .env("LIGHTHOUSE_NO_SERVE", "1");
    cmd
}

/// A text project that fails files over three lines.
pub(crate) fn text_project() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("lighthouse.toml"),
        lighthouse_test_support::project("plugins = []\n[rules]\n\"core/max-lines\" = { level = \"error\", params = { max = 3 } }\n"),
    )
    .unwrap();
    fs::write(dir.path().join("big.txt"), BIG).unwrap();
    fs::write(dir.path().join("small.txt"), "a\n").unwrap();
    fs::write(dir.path().join("other.txt"), BIG).unwrap();
    dir
}

fn rust_project(extra: &str, source: &str) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let plugin = lighthouse_test_support::lang_rust();
    fs::write(
        dir.path().join("lighthouse.toml"),
        lighthouse_test_support::project(&format!(
            "plugins = [{{ id = \"lang-rust\", path = {:?} }}]\nextends = [\"design/recommended\", \"design/strict\"]\n{extra}",
            plugin.to_str().unwrap()
        )),
    )
    .unwrap();
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("src/lib.rs"), source).unwrap();
    dir
}

pub(crate) fn edit(dir: &Path, file: &str) -> Value {
    json!({
        "session_id": "s1",
        "cwd": dir.to_str().unwrap(),
        "hook_event_name": "PostToolUse",
        "tool_name": "Edit",
        "tool_input": { "file_path": dir.join(file).to_str().unwrap() },
        "tool_response": "ok",
    })
}

/// The PreToolUse payload of an edit of `file` in the session `s1`.
pub(crate) fn pre_payload(dir: &Path, file: &str) -> Value {
    let mut payload = edit(dir, file);
    payload["hook_event_name"] = json!("PreToolUse");
    payload
}

/// Records the baseline of `file`; the hook prints nothing.
pub(crate) fn pre(dir: &Path, file: &str) {
    assert_eq!(
        hook(dir, &["pre-tool-use"], &pre_payload(dir, file)),
        (0, None)
    );
}

pub(crate) fn stop(dir: &Path, active: bool) -> Value {
    json!({
        "session_id": "s1",
        "cwd": dir.to_str().unwrap(),
        "hook_event_name": "Stop",
        "stop_hook_active": active,
    })
}

/// Runs the hook; returns its exit code and the JSON it printed, if any.
pub(crate) fn hook(dir: &Path, args: &[&str], payload: &Value) -> (i32, Option<Value>) {
    let out = lighthouse(dir)
        .args(["hook", "claude-code"])
        .args(args)
        .write_stdin(payload.to_string())
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let json = (!text.trim().is_empty()).then(|| serde_json::from_str(&text).unwrap());
    (out.status.code().unwrap(), json)
}

pub(crate) fn git(dir: &Path, args: &[&str]) {
    let status = Git::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .output()
        .unwrap()
        .status;
    assert!(status.success(), "git {args:?}");
}

#[test]
fn an_edit_with_errors_is_fed_back_as_a_block() {
    let dir = text_project();
    let (code, reply) = hook(dir.path(), &["post-tool-use"], &edit(dir.path(), "big.txt"));
    assert_eq!(code, 0);
    let reply = reply.unwrap();
    assert_eq!(reply["decision"], "block");
    let reason = reply["reason"].as_str().unwrap();
    assert!(reason.contains("core/max-lines"), "{reason}");
    assert!(reason.contains("big.txt"), "{reason}");
    assert!(
        !reason.contains("other.txt"),
        "only the edited file is reported"
    );
}

#[test]
fn a_clean_edit_and_files_not_worth_checking_are_silent() {
    let dir = text_project();
    let silent =
        |payload: Value| assert_eq!(hook(dir.path(), &["post-tool-use"], &payload), (0, None));
    silent(edit(dir.path(), "small.txt"));
    silent(edit(dir.path(), "missing.txt"));
    let mut read = edit(dir.path(), "big.txt");
    read["tool_name"] = json!("Read");
    silent(read);
    fs::write(dir.path().join("image.bin"), [0u8, 1, 2, 3]).unwrap();
    silent(edit(dir.path(), "image.bin"));
    fs::create_dir(dir.path().join(".git")).unwrap();
    fs::write(dir.path().join(".git/big.txt"), BIG).unwrap();
    silent(edit(dir.path(), ".git/big.txt"));
    let mut outside = edit(dir.path(), "big.txt");
    outside["tool_input"]["file_path"] = json!("/etc/hosts");
    silent(outside);
}

#[test]
fn a_directory_without_lighthouse_is_left_alone_and_a_bad_payload_does_not_block() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        hook(dir.path(), &["post-tool-use"], &edit(dir.path(), "x.txt")),
        (0, None)
    );
    let out = lighthouse(dir.path())
        .args(["hook", "claude-code", "stop"])
        .write_stdin("not json")
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(1),
        "1 is non-blocking, 2 would block"
    );
}

#[test]
fn review_findings_are_context_not_a_block() {
    let dir = rust_project(
        "[rules]\n\"design/exported-doc\" = \"off\"\n\"design/no-panic\" = \"info\"\n",
        HELPER,
    );
    let (code, reply) = hook(
        dir.path(),
        &["post-tool-use"],
        &edit(dir.path(), "src/lib.rs"),
    );
    assert_eq!(code, 0);
    let reply = reply.unwrap();
    assert!(reply.get("decision").is_none(), "{reply}");
    let context = reply["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert_eq!(reply["hookSpecificOutput"]["hookEventName"], "PostToolUse");
    assert!(context.contains("1 finding(s)"), "{context}");
    assert!(context.contains("review_resolve"), "{context}");
}

#[test]
fn incomplete_analysis_is_stated_and_blocks_only_without_allow_incomplete() {
    let dir = rust_project("", "fn (((\n");
    let payload = edit(dir.path(), "src/lib.rs");
    let (_, strict) = hook(dir.path(), &["post-tool-use"], &payload);
    assert_eq!(strict.unwrap()["decision"], "block");
    let (code, lenient) = hook(
        dir.path(),
        &["post-tool-use", "--allow-incomplete"],
        &payload,
    );
    assert_eq!(code, 0);
    let lenient = lenient.unwrap();
    assert!(lenient.get("decision").is_none(), "{lenient}");
    assert!(
        lenient["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .contains("INCOMPLETE")
    );
}

#[test]
fn stop_blocks_on_errors_the_session_introduced_once() {
    let dir = text_project();
    pre(dir.path(), "small.txt");
    fs::write(dir.path().join("small.txt"), BIG).unwrap();

    let (code, reply) = hook(dir.path(), &["stop"], &stop(dir.path(), false));
    assert_eq!(code, 0);
    let reply = reply.unwrap();
    assert_eq!(reply["decision"], "block");
    assert!(reply["reason"].as_str().unwrap().contains("small.txt"));

    let (_, forced) = hook(dir.path(), &["stop"], &stop(dir.path(), true));
    let forced = forced.unwrap();
    assert!(forced.get("decision").is_none(), "no loop: {forced}");
    assert!(forced["systemMessage"].as_str().unwrap().contains("remain"));

    fs::remove_file(dir.path().join("small.txt")).unwrap();
    assert_eq!(
        hook(dir.path(), &["stop"], &stop(dir.path(), false)),
        (0, None)
    );
}

#[test]
fn hooks_report_fixable_findings_but_never_fix_them() {
    let source = "pub fn run() -> u8 {\n    1\n}\n\npub struct Store;\n";
    let dir = rust_project("", source);

    let (code, reply) = hook(
        dir.path(),
        &["post-tool-use"],
        &edit(dir.path(), "src/lib.rs"),
    );
    assert_eq!(code, 0);
    let reply = reply.expect("the error is fed back");
    assert!(reply.to_string().contains("declaration-groups"), "{reply}");
    assert_eq!(
        fs::read_to_string(dir.path().join("src/lib.rs")).unwrap(),
        source,
        "a hook never changes a file"
    );
}

#[test]
fn init_for_claude_code_merges_without_overwriting_and_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join(".mcp.json"),
        r#"{"mcpServers":{"other":{"command":"x"}},"keep":1}"#,
    )
    .unwrap();
    fs::create_dir(dir.path().join(".claude")).unwrap();
    fs::write(
        dir.path().join(".claude/settings.json"),
        r#"{"permissions":{"allow":["Bash(ls)"]},"hooks":{"PostToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"mine"}]}]}}"#,
    )
    .unwrap();

    let out = lighthouse(dir.path())
        .args(["init", "--agent", "claude-code"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let printed = String::from_utf8(out.stdout).unwrap();
    assert!(
        printed.contains("added the `lighthouse` MCP server"),
        "{printed}"
    );

    let read = |p: &str| -> Value {
        serde_json::from_str(&fs::read_to_string(dir.path().join(p)).unwrap()).unwrap()
    };
    let mcp = read(".mcp.json");
    assert_eq!(mcp["keep"], 1);
    assert_eq!(mcp["mcpServers"]["other"]["command"], "x");
    assert_eq!(mcp["mcpServers"]["lighthouse"]["args"], json!(["mcp"]));
    let settings = read(".claude/settings.json");
    assert_eq!(settings["permissions"]["allow"][0], "Bash(ls)");
    assert!(
        settings["permissions"]["deny"].is_null(),
        "no deny rule is written: there is no trust step for an agent to bypass"
    );
    let post = settings["hooks"]["PostToolUse"].as_array().unwrap();
    assert_eq!(post.len(), 2);
    assert_eq!(post[0]["hooks"][0]["command"], "mine");
    assert_eq!(post[1]["matcher"], "Edit|Write|MultiEdit");
    assert!(
        post[1]["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .starts_with("lighthouse hook claude-code post-tool-use")
    );
    assert_eq!(settings["hooks"]["Stop"].as_array().unwrap().len(), 1);
    let before = settings["hooks"]["PreToolUse"].as_array().unwrap();
    assert_eq!(before.len(), 1);
    assert_eq!(before[0]["matcher"], "Edit|Write|MultiEdit");
    assert_eq!(
        before[0]["hooks"][0]["command"],
        "lighthouse hook claude-code pre-tool-use"
    );
    assert_eq!(before[0]["hooks"][0]["timeout"], 120);
    assert_eq!(post[1]["hooks"][0]["timeout"], 120);
    assert_eq!(settings["hooks"]["Stop"][0]["hooks"][0]["timeout"], 300);
    assert_eq!(
        settings["env"]["LIGHTHOUSE_ATTRIBUTED_TO"], "agent:claude-code",
        "the agent's own commands are the agent's, not the person's"
    );
    let skill = fs::read_to_string(dir.path().join(".claude/skills/lighthouse/SKILL.md")).unwrap();
    assert!(skill.starts_with("---\nname: lighthouse"));
    assert!(dir.path().join("lighthouse.toml").is_file());

    let snapshot = |p: &str| fs::read_to_string(dir.path().join(p)).unwrap();
    let before = (
        snapshot(".mcp.json"),
        snapshot(".claude/settings.json"),
        skill,
    );
    let again = lighthouse(dir.path())
        .args(["init", "--agent", "claude-code"])
        .output()
        .unwrap();
    assert!(again.status.success());
    assert!(
        String::from_utf8(again.stdout)
            .unwrap()
            .contains("unchanged")
    );
    let after = (
        snapshot(".mcp.json"),
        snapshot(".claude/settings.json"),
        snapshot(".claude/skills/lighthouse/SKILL.md"),
    );
    assert_eq!(before, after);

    // A skill file the user wrote is theirs.
    fs::write(
        dir.path().join(".claude/skills/lighthouse/SKILL.md"),
        "mine\n",
    )
    .unwrap();
    lighthouse(dir.path())
        .args(["init", "--agent", "claude-code"])
        .assert()
        .success();
    assert_eq!(snapshot(".claude/skills/lighthouse/SKILL.md"), "mine\n");
}

#[test]
fn init_without_the_flag_is_unchanged_and_a_broken_settings_file_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    lighthouse(dir.path()).arg("init").assert().success();
    assert!(!dir.path().join(".mcp.json").exists());
    assert!(!dir.path().join(".claude").exists());
    lighthouse(dir.path()).arg("init").assert().code(2);

    fs::create_dir(dir.path().join(".claude")).unwrap();
    fs::write(dir.path().join(".claude/settings.json"), "{ nope").unwrap();
    lighthouse(dir.path())
        .args(["init", "--agent", "claude-code"])
        .assert()
        .code(2);
    assert_eq!(
        fs::read_to_string(dir.path().join(".claude/settings.json")).unwrap(),
        "{ nope"
    );
}

#[test]
fn docs_generate_writes_the_skill_and_check_covers_it() {
    let dir = tempfile::tempdir().unwrap();
    lighthouse(dir.path())
        .args(["docs", "check", "--reference"])
        .assert()
        .code(1);
    lighthouse(dir.path())
        .args(["docs", "generate", "--reference"])
        .assert()
        .success();
    let skill = dir.path().join("skills/lighthouse/SKILL.md");
    let text = fs::read_to_string(&skill).unwrap();
    assert!(text.contains("## Active rules"));
    lighthouse(dir.path())
        .args(["docs", "check", "--reference"])
        .assert()
        .success();
    fs::write(&skill, format!("{text}edit\n")).unwrap();
    lighthouse(dir.path())
        .args(["docs", "check", "--reference"])
        .assert()
        .code(1);
}

#[test]
fn a_broken_config_is_told_to_the_agent_not_swallowed() {
    let dir = text_project();
    fs::write(dir.path().join("lighthouse.toml"), "plugins = [").unwrap();
    let (code, reply) = hook(dir.path(), &["post-tool-use"], &edit(dir.path(), "big.txt"));
    assert_eq!(code, 0);
    let reply = reply.unwrap();
    assert!(reply.get("decision").is_none(), "{reply}");
    let context = reply["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(context.contains("nothing was checked"), "{context}");

    let (_, blocked) = hook(dir.path(), &["stop"], &stop(dir.path(), false));
    let blocked = blocked.unwrap();
    assert_eq!(blocked["decision"], "block");
    assert!(
        blocked["reason"]
            .as_str()
            .unwrap()
            .contains("nothing was checked")
    );
    let (_, forced) = hook(dir.path(), &["stop"], &stop(dir.path(), true));
    assert!(forced.unwrap().get("decision").is_none());
}

#[test]
fn stop_tells_the_agent_about_gaps_once_even_with_allow_incomplete() {
    let dir = rust_project("", "fn (((\n");
    pre(dir.path(), "src/lib.rs");
    let (_, first) = hook(
        dir.path(),
        &["stop", "--allow-incomplete"],
        &stop(dir.path(), false),
    );
    let first = first.unwrap();
    assert_eq!(first["decision"], "block");
    assert!(first["reason"].as_str().unwrap().contains("INCOMPLETE"));
    let (_, second) = hook(
        dir.path(),
        &["stop", "--allow-incomplete"],
        &stop(dir.path(), true),
    );
    let second = second.unwrap();
    assert!(second.get("decision").is_none());
    assert!(
        second["systemMessage"]
            .as_str()
            .unwrap()
            .contains("incomplete")
    );
}
