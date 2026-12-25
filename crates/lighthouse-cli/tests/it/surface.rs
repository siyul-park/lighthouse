//! The surface through the binary: the output schemas are the ones `schema`
//! prints, and each exit code has a case. The help of every command is
//! `docs/cli.md`, which `lighthouse docs check --reference` holds.

use crate::support::{lighthouse, write};
use std::path::Path;

use serde_json::{Value, json};

use crate::{
    checks::project,
    command_sarif::wrapping,
    mcp::{Client, text_project},
};

/// What `lighthouse <args>` printed on stdout.
fn printed(dir: &Path, args: &[&str]) -> String {
    let out = lighthouse(dir)
        .env("NO_COLOR", "1")
        // The help says whether the variable is set.
        .env_remove("LIGHTHOUSE_NO_SERVE")
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn the_output_schema_of_every_tool_is_what_schema_prints() {
    let dir = text_project();
    let mut client = Client::start(dir.path());
    let tools = client.request("tools/list", json!({}));
    for tool in tools["result"]["tools"].as_array().unwrap() {
        let kind = tool["outputSchema"]["title"].as_str().unwrap();
        let printed: Value = serde_json::from_str(&printed(dir.path(), &["schema", kind])).unwrap();
        assert_eq!(tool["outputSchema"], printed, "{kind}");
    }
}

#[test]
fn exit_0_is_a_clean_run() {
    let dir = text_project();
    write(dir.path(), "a.txt", "fine\n");
    lighthouse(dir.path()).arg("check").assert().code(0);
}

#[test]
fn exit_1_is_a_finding_over_the_threshold() {
    let dir = project(&crate::checks::rule(
        "  check:\n    type: cel\n    select: file\n    where: 'object.lines >= 1'\n    message: 'a file'\n",
    ));
    lighthouse(dir.path()).arg("check").assert().code(1);
}

#[test]
fn exit_1_is_also_a_stale_doc_and_a_failed_test() {
    let dir = tempfile::tempdir().unwrap();
    lighthouse(dir.path())
        .args(["docs", "check", "--reference"])
        .assert()
        .code(1);
}

#[test]
fn exit_2_is_a_usage_or_runtime_error() {
    let dir = text_project();
    lighthouse(dir.path())
        .args(["check", "--format", "xml"])
        .assert()
        .code(2);
    lighthouse(dir.path())
        .args(["rule", "show", "nope/nope"])
        .assert()
        .code(2);
}

#[test]
fn exit_3_is_an_incomplete_analysis() {
    let dir = project(&wrapping(""));
    write(dir.path(), "tools/lint.sh", "true\nexit 1\n");
    lighthouse(dir.path()).arg("check").assert().code(3);
}
