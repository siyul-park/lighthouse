//! What reading the judgment log skipped is told by whatever read it.

use std::path::Path;

use serde_json::json;

use crate::{
    mcp::{Client, rust_project},
    support::{lighthouse, output, write},
};

/// A project with findings remembered and a log whose only line is cut short.
fn cut_short() -> tempfile::TempDir {
    let dir = rust_project();
    output(dir.path(), &["check", "--no-cache"]);
    write(&dir, ".lighthouse/judgments.jsonl", "{\"apiVersion\":");
    dir
}

/// How often `args` says on stderr that a line was skipped, and all it said.
fn told(dir: &Path, args: &[&str]) -> (usize, String) {
    let out = lighthouse(dir).args(args).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    (said.matches("is cut short").count(), said)
}

#[test]
fn every_command_that_reads_the_log_tells_once_what_it_skipped() {
    let dir = cut_short();
    let listed = output(dir.path(), &["review", "list"]);
    let fingerprint = String::from_utf8_lossy(&listed.stdout)
        .split_whitespace()
        .next()
        .unwrap()
        .to_owned();
    let commands: [&[&str]; 7] = [
        &["review", "list"],
        &["review", "show", &fingerprint],
        &["review", "history", &fingerprint],
        &["review", "prune"],
        &["model", "list"],
        &["check", "--no-cache"],
        &["check", "--no-cache", "--no-store"],
    ];
    for args in commands {
        let (times, said) = told(dir.path(), args);
        assert_eq!(times, 1, "{args:?}: {said}");
    }
}

#[test]
fn a_tool_that_read_the_log_tells_what_it_skipped_each_time() {
    let dir = cut_short();
    let mut client = Client::start(dir.path());
    // The second call reads nothing anew from a store kept open.
    for _ in 0..2 {
        let reply = client.request(
            "tools/call",
            json!({ "name": "model_list", "arguments": {} }),
        );
        let said = reply["result"]["content"].to_string();
        assert!(said.contains("is cut short"), "{reply}");
    }
}
