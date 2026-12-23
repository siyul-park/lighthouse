//! The MCP server through the binary: the handshake, the tool list, a check of
//! a Rust project, the review round trip and rule authoring with its gate.

use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

use serde_json::{Value, json};
use tempfile::TempDir;

const HELPER: &str = "pub fn run(x: Option<u8>) -> u8 {\n    x.unwrap()\n}\n";

/// A `lighthouse mcp` process spoken to in newline-delimited JSON-RPC.
pub(crate) struct Client {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next: u64,
}

impl Client {
    pub(crate) fn start(dir: &Path) -> Self {
        Self::open(dir, None, &[])
    }

    /// A server with `envs` in its environment.
    pub(crate) fn start_with(dir: &Path, envs: &[(&str, &str)]) -> Self {
        Self::open(dir, None, envs)
    }

    /// A server whose environment names who judgments are attributed to.
    pub(crate) fn start_attributed(dir: &Path, attributed_to: &str) -> Self {
        Self::open(dir, Some(attributed_to), &[])
    }

    fn open(dir: &Path, attributed_to: Option<&str>, envs: &[(&str, &str)]) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_lighthouse"));
        command
            .arg("mcp")
            .current_dir(dir)
            .env("XDG_CONFIG_HOME", dir.join(".home"))
            .env("XDG_DATA_HOME", dir.join(".home"))
            .envs(envs.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        match attributed_to {
            Some(spec) => command.env("LIGHTHOUSE_ATTRIBUTED_TO", spec),
            None => command.env_remove("LIGHTHOUSE_ATTRIBUTED_TO"),
        };
        let mut child = command.spawn().unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut client = Self {
            child,
            input,
            output,
            next: 0,
        };
        let init = client.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "test-agent", "version": "1" }
            }),
        );
        assert!(
            init["result"]["capabilities"]["tools"].is_object(),
            "{init}"
        );
        client.send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
        client
    }

    fn send(&mut self, message: &Value) {
        writeln!(self.input, "{message}").unwrap();
        self.input.flush().unwrap();
    }

    /// The process id of the server.
    pub(crate) fn pid(&self) -> u32 {
        self.child.id()
    }

    pub(crate) fn request(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let id = self.next;
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        loop {
            let mut line = String::new();
            assert!(
                self.output.read_line(&mut line).unwrap() > 0,
                "server closed"
            );
            let message: Value = serde_json::from_str(&line).unwrap();
            if message["id"] == json!(id) {
                return message;
            }
        }
    }

    /// The JSON a tool returned, or its error text.
    pub(crate) fn tool(&mut self, name: &str, arguments: Value) -> Result<Value, String> {
        let reply = self.request(
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        );
        if let Some(message) = reply["error"]["message"].as_str() {
            return Err(message.to_owned());
        }
        let result = &reply["result"];
        let text = result["content"][0]["text"].as_str().unwrap_or_default();
        if result["isError"] == json!(true) {
            return Err(text.to_owned());
        }
        Ok(serde_json::from_str(text).unwrap_or_else(|_| panic!("{reply}")))
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(crate) fn rust_project() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    lighthouse_test_support::installed(
        &dir.path().join(".home"),
        &lighthouse_test_support::lang_rust(),
    );
    fs::write(
        dir.path().join("lighthouse.toml"),
        lighthouse_test_support::project(
            "plugins = [\"lang-rust\"]\nextends = [\"design/recommended\", \"design/strict\"]\n",
        ),
    )
    .unwrap();
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("src/lib.rs"), HELPER).unwrap();
    dir
}

pub(crate) fn text_project() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("lighthouse.toml"),
        lighthouse_test_support::project("plugins = []\nextends = [\"core/recommended\"]\n"),
    )
    .unwrap();
    dir
}

/// A `Rule` document: files over three lines are an error, with the
/// invalid example `invalid_body` and one valid example.
fn long_file_document(id: &str, invalid_body: &str, condition: &str, context: &str) -> Value {
    json!({
        "kind": "Rule",
        "metadata": { "name": id },
        "spec": {
            "title": "Notes stay short",
            "context": context,
            "scope": { "subject": "file" },
            "requirement": "A note file MUST NOT exceed three lines.",
            "severity": "error",
            "check": {
                "type": "cel",
                "select": "file",
                "where": condition,
                "message": "{{ object.path }} is too long",
                "evidence": { "path": "object.path" }
            },
            "examples": [
                { "name": "long", "language": "text", "kind": "invalid",
                  "files": [{ "path": "a.txt", "body": invalid_body }], "expect": [{ "line": 1 }] },
                { "name": "short", "language": "text", "kind": "valid",
                  "files": [{ "path": "a.txt", "body": "a\n" }] }
            ]
        }
    })
}

pub(crate) fn notes(id: &str, invalid_body: &str) -> Value {
    long_file_document(
        id,
        invalid_body,
        "object.lines > 3",
        "Notes are read in one glance.",
    )
}

#[test]
fn the_server_lists_its_tools_and_resources() {
    let dir = text_project();
    let mut client = Client::start(dir.path());
    let tools = client.request("tools/list", json!({}));
    let mut names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            assert_eq!(t["inputSchema"]["type"], "object");
            t["name"].as_str().unwrap()
        })
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "check",
            "config_show",
            "fix",
            "model_attach",
            "model_detach",
            "model_list",
            "model_train",
            "review_accept",
            "review_history",
            "review_list",
            "review_resolve",
            "review_show",
            "rule_ask",
            "rule_check",
            "rule_create",
            "rule_eval",
            "rule_list",
            "rule_show",
            "rule_signal_dismiss",
            "rule_signals",
            "rule_test",
            "rule_update",
        ]
    );
    let unknown = client.tool("explain", json!({}));
    assert!(unknown.unwrap_err().contains("unknown tool"));

    let resources = client.request("resources/list", json!({}));
    let uris: Vec<&str> = resources["result"]["resources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["uri"].as_str().unwrap())
        .collect();
    assert_eq!(uris, ["lighthouse://catalog", "lighthouse://config"]);
    let pattern = client.request(
        "resources/read",
        json!({ "uri": "lighthouse://rules/core/max-lines" }),
    );
    let text = pattern["result"]["contents"][0]["text"].as_str().unwrap();
    assert!(text.contains("core/max-lines"), "{text}");
    let config = client.request("resources/read", json!({ "uri": "lighthouse://config" }));
    assert!(
        config["result"]["contents"][0]["text"]
            .as_str()
            .unwrap()
            .contains("core/max-lines")
    );
    let missing = client.request(
        "resources/read",
        json!({ "uri": "lighthouse://rules/nope/nope" }),
    );
    assert!(missing["error"].is_object(), "{missing}");
}

/// The rules of the groups of a compact report.
fn rules_of(report: &Value) -> Vec<&str> {
    report["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["rule"].as_str().unwrap())
        .collect()
}

/// How many findings the groups of a compact report hold.
fn shown(report: &Value) -> usize {
    report["groups"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|g| g["files"].as_object().unwrap().values())
        .map(|rows| rows.as_array().unwrap().len())
        .sum()
}

#[test]
fn check_reports_findings_and_never_calls_an_incomplete_run_clean() {
    let dir = rust_project();
    let mut client = Client::start(dir.path());
    let found = client.tool("check", json!({})).unwrap();
    assert_eq!(found["status"], "findings");
    assert!(rules_of(&found).contains(&"design/exported-doc"), "{found}");
    assert!(found["counts"]["warn"].as_u64().unwrap() >= 1);
    assert!(found.get("summary").is_none() && found.get("findings").is_none());

    let limited = client.tool("check", json!({ "limit": 1 })).unwrap();
    assert_eq!(shown(&limited), 1);
    assert!(limited["omitted"]["findings"].as_u64().unwrap() >= 1);

    let full = client.tool("check", json!({ "detail": "full" })).unwrap();
    let records = full["findings"].as_array().unwrap();
    assert!(records.iter().any(|f| f["rule"] == "design/exported-doc"));
    assert!(records[0]["location"]["line"].is_u64(), "{full}");
    assert!(
        client
            .tool("check", json!({ "detail": "verbose" }))
            .is_err()
    );

    fs::write(dir.path().join("src/lib.rs"), "fn (((\n").unwrap();
    let broken = client.tool("check", json!({})).unwrap();
    assert_eq!(broken["status"], "incomplete", "{broken}");

    let bad = client.tool("check", json!({ "rule": ["nope/nope"] }));
    assert!(bad.is_err());
}

#[test]
fn a_judgment_recorded_through_mcp_is_attributed_to_the_agent_and_later_checks_honor_it() {
    let dir = rust_project();
    let mut client = Client::start(dir.path());
    client.tool("check", json!({})).unwrap();
    let tasks = client.tool("review_list", json!({})).unwrap();
    let group = tasks["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["rule"] == "design/no-panic")
        .unwrap_or_else(|| panic!("{tasks}"));
    let (path, rows) = group["files"].as_object().unwrap().iter().next().unwrap();
    let instance = &rows[0];
    let prefix = instance[2].as_str().unwrap();
    assert_eq!(prefix.len(), 7, "{path} {instance}");
    let seen = group["evidence"]["seen"]
        .as_str()
        .or_else(|| instance[3]["evidence"]["seen"].as_str())
        .unwrap();
    assert!(tasks["resolve"].is_string() && tasks["judgments"].is_object());

    let full = client
        .tool("review_list", json!({ "detail": "full" }))
        .unwrap();
    let task = full["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["rule"] == "design/no-panic")
        .unwrap();
    let fingerprint = task["fingerprint"].as_str().unwrap();
    assert!(fingerprint.starts_with(prefix));
    assert_eq!(task["lastSeen"], seen);

    let ambiguous = client
        .tool(
            "review_resolve",
            json!({ "fingerprint": "abc", "judgment": "fail" }),
        )
        .unwrap_err();
    assert!(ambiguous.contains("at least 7 characters"), "{ambiguous}");
    let stale = client.tool(
        "review_resolve",
        json!({ "fingerprint": prefix, "judgment": "fail",
                "suppress": "intentional-exception",
                "seen": "1999-01-01T00:00:00Z" }),
    );
    assert!(stale.is_err());
    let blank = client.tool(
        "review_resolve",
        json!({ "fingerprint": prefix, "judgment": "fail",
                "suppress": " " }),
    );
    assert!(blank.unwrap_err().contains("needs a justification"));
    let misplaced = client.tool(
        "review_resolve",
        json!({ "fingerprint": prefix, "judgment": "pass",
                "suppress": "why" }),
    );
    assert!(misplaced.unwrap_err().contains("goes with a `fail`"));

    let done = client
        .tool(
            "review_resolve",
            json!({ "fingerprint": prefix, "judgment": "fail",
                    "suppress": "intentional-exception",
                    "reason": "named policy", "seen": seen }),
        )
        .unwrap();
    assert_eq!(done["recorded"]["wasAttributedTo"]["type"], "SoftwareAgent");
    assert_eq!(done["recorded"]["wasAttributedTo"]["id"], "test-agent");
    assert_eq!(done["recorded"]["suppressions"][0]["kind"], "external");
    assert_eq!(done["recorded"]["suppressions"][0]["status"], "underReview");
    assert_eq!(done["suppression"]["status"], "underReview");
    assert_eq!(done["recorded"]["fingerprint"], fingerprint);
    assert_eq!(done["standing"], "judged", "a proposal hides nothing");
    let waiting = client.tool("check", json!({})).unwrap();
    assert!(rules_of(&waiting).contains(&"design/no-panic"), "{waiting}");

    let own = client.tool(
        "review_accept",
        json!({ "fingerprint": prefix, "attributedTo": "agent:test-agent" }),
    );
    assert!(own.unwrap_err().contains("cannot accept it"));
    let accepted = client
        .tool(
            "review_accept",
            json!({ "fingerprint": prefix, "reason": "named policy",
                    "attributedTo": "agent:opus-review" }),
        )
        .unwrap();
    assert_eq!(accepted["suppression"]["kind"], "inSource", "{accepted}");
    assert_eq!(accepted["recorded"]["wasAttributedTo"]["id"], "opus-review");

    let after = client.tool("check", json!({})).unwrap();
    let still = rules_of(&after);
    assert!(!still.contains(&"design/no-panic"), "{still:?}");

    let why = client
        .tool(
            "review_show",
            json!({ "fingerprint": prefix, "detail": "full" }),
        )
        .unwrap();
    let steps = why["precedence"].as_array().unwrap();
    assert_eq!(steps[0]["stage"], "authored");
    let last = steps.last().unwrap();
    assert_eq!(last["stage"], "extends");
    assert!(
        last["source"].as_str().unwrap().starts_with("design/"),
        "{last}"
    );
    assert_eq!(last["level"], why["severity"]);
    assert_eq!(why["suppressions"][0]["judgment"], "fail");
    assert_eq!(why["standing"], "allowed", "{why}");
    assert_eq!(
        why["allowance"]["justification"], "intentional-exception",
        "the directive's reason is the proposed justification"
    );
    assert_eq!(why["precedents"]["fail"], 0);
    let plain = client
        .tool("review_show", json!({ "fingerprint": prefix }))
        .unwrap();
    assert!(plain.get("precedence").is_none() && plain.get("precedents").is_none());

    let history = client
        .tool("review_history", json!({ "fingerprint": prefix }))
        .unwrap();
    let events = history["records"].as_array().unwrap();
    assert_eq!(events.len(), 2, "the proposal and its acceptance");
    assert_eq!(events[0]["wasAttributedTo"]["type"], "SoftwareAgent");
    assert_eq!(events[0]["reason"], "named policy");
    assert_eq!(
        events[0]["suppressions"][0]["justification"],
        "intentional-exception"
    );
    assert_eq!(events[1]["wasAttributedTo"]["id"], "opus-review");
}

#[test]
fn rule_create_writes_a_tested_rule_and_rolls_back_a_bad_one() {
    let dir = text_project();
    let mut client = Client::start(dir.path());
    let rules_dir = dir.path().join(".lighthouse/rules");

    let created = client
        .tool(
            "rule_create",
            json!({ "document": notes("local/short-notes", "a\nb\nc\nd\n") }),
        )
        .unwrap();
    assert_eq!(created["id"], "local/short-notes");
    assert!(rules_dir.join("short-notes.yaml").is_file());
    let written = fs::read_to_string(rules_dir.join("short-notes.yaml")).unwrap();
    assert!(
        written
            .lines()
            .filter_map(|l| l.trim().strip_prefix("uid: "))
            .any(|uid| lighthouse_model::is_uid(uid.trim_matches('"'))),
        "a new rule gets a uid: {written}"
    );
    assert!(created.get("localPluginListed").is_none(), "{created}");

    let tested = client
        .tool("rule_test", json!({ "rule": ["local/short-notes"] }))
        .unwrap();
    assert_eq!(tested["ok"], true, "{tested}");

    let again = client.tool(
        "rule_create",
        json!({ "document": notes("local/short-notes", "a\nb\nc\nd\n") }),
    );
    assert!(again.unwrap_err().contains("already exists"));

    // The invalid example is too short for the rule to flag: rejected, and the
    // project keeps only the first rule.
    let rejected = client.tool(
        "rule_create",
        json!({ "document": notes("local/tiny-notes", "a\n") }),
    );
    let message = rejected.unwrap_err();
    assert!(message.contains("not written"), "{message}");
    assert!(!rules_dir.join("tiny-notes.yaml").exists());

    let broken_rule = client.tool(
        "rule_create",
        json!({ "document": long_file_document(
            "local/tiny-notes", "a\nb\nc\nd\n", "file.nope >", "Notes are read in one glance.") }),
    );
    assert!(broken_rule.is_err());
    assert!(!rules_dir.join("tiny-notes.yaml").exists());
    let leftovers: Vec<_> = fs::read_dir(&rules_dir).unwrap().collect();
    assert_eq!(leftovers.len(), 1);

    // An update goes through the same gate.
    let bad_update = client.tool(
        "rule_update",
        json!({ "document": long_file_document(
            "local/short-notes", "a\nb\nc\nd\n", "object.lines > 100", "Notes are read in one glance.") }),
    );
    assert!(bad_update.is_err());
    let before = fs::read_to_string(rules_dir.join("short-notes.yaml")).unwrap();
    assert!(before.contains("object.lines > 3"));
    let updated = client
        .tool(
            "rule_update",
            json!({ "document": long_file_document(
                "local/short-notes", "a\nb\nc\nd\n", "object.lines > 3", "Notes fit one screen.") }),
        )
        .unwrap();
    assert_eq!(updated["created"], false);
    assert!(
        fs::read_to_string(rules_dir.join("short-notes.yaml"))
            .unwrap()
            .contains("one screen")
    );

    // A bundled rule is not changed in place: its level and options are
    // the project's `rules`.
    let bundled = client.tool(
        "rule_update",
        json!({ "document": notes("core/max-lines", "a\nb\nc\nd\n") }),
    );
    assert!(bundled.unwrap_err().to_string().contains("rules"));
    assert!(!rules_dir.join("override-core-max-file-lines.yaml").exists());
}

#[test]
fn rule_list_and_show_describe_rules() {
    let dir = text_project();
    let mut client = Client::start(dir.path());
    let list = client.tool("rule_list", json!({})).unwrap();
    let row = list["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "core/max-lines")
        .unwrap();
    assert_eq!(row["enabled"], true);
    let explained = client
        .tool("rule_show", json!({ "id": "core/max-lines" }))
        .unwrap();
    assert!(explained["markdown"].as_str().unwrap().contains("Status:"));
    assert!(
        client
            .tool("rule_show", json!({ "id": "nope/nope" }))
            .is_err()
    );
}

#[test]
fn rule_names_cannot_leave_the_rules_directory() {
    let dir = text_project();
    let mut client = Client::start(dir.path());
    for id in ["local/../../../evil", "local/a/b"] {
        let rejected = client.tool(
            "rule_create",
            json!({ "document": notes(id, "a\nb\nc\nd\n") }),
        );
        assert!(rejected.unwrap_err().contains("not a valid rule name"));
    }
    let escaped = dir.path().parent().unwrap().join("evil.yaml");
    assert!(!escaped.exists());
    assert!(!dir.path().join(".lighthouse/rules").exists());
    let update = client.tool(
        "rule_update",
        json!({ "document": notes("local/../x", "a\nb\nc\nd\n") }),
    );
    assert!(update.is_err());
}

#[test]
fn check_paths_stay_inside_the_project_and_diff_cannot_be_an_option() {
    let dir = rust_project();
    let mut client = Client::start(dir.path());
    let outside = client.tool("check", json!({ "paths": ["/etc"] }));
    assert!(outside.unwrap_err().contains("outside the project root"));
    let missing = client.tool("check", json!({ "paths": ["nope.rs"] }));
    assert!(missing.is_err());
    let inside = client.tool("check", json!({ "paths": ["src"] })).unwrap();
    assert_eq!(inside["status"], "findings");
    let option = client.tool("check", json!({ "diff": "--output=/tmp/lighthouse-pwned" }));
    assert!(option.unwrap_err().contains("not a git ref"));
}

const MISORDERED: &str = "pub fn run() -> u8 {\n    1\n}\n\npub struct Store;\n";
const ORDERED: &str = "pub struct Store;\n\npub fn run() -> u8 {\n    1\n}\n";

#[test]
fn fix_needs_a_selector_and_stays_inside_the_project() {
    let dir = rust_project();
    let mut client = Client::start(dir.path());

    let none = client.tool("fix", json!({})).unwrap_err();
    assert!(none.contains("name what to fix"), "{none}");

    let outside = client.tool("fix", json!({ "paths": ["/"] })).unwrap_err();
    assert!(outside.contains("outside the project root"), "{outside}");
}

#[test]
fn fix_previews_with_dry_run_then_applies_and_reports_both_lists() {
    let dir = rust_project();
    fs::write(dir.path().join("src/lib.rs"), MISORDERED).unwrap();
    let mut client = Client::start(dir.path());

    let preview = client
        .tool("fix", json!({ "paths": ["src"], "dryRun": true }))
        .unwrap();

    assert_eq!(preview["dryRun"], true);
    let diff = preview["diff"].as_str().unwrap();
    assert!(
        diff.contains("--- a/src/lib.rs") && diff.contains("+pub struct Store;"),
        "{diff}"
    );
    assert_eq!(preview["applied"][0]["rule"], "design/declaration-groups");
    assert_eq!(preview["applied"][0]["safety"], "safe");
    assert_eq!(
        fs::read_to_string(dir.path().join("src/lib.rs")).unwrap(),
        MISORDERED
    );

    let applied = client.tool("fix", json!({ "paths": ["src"] })).unwrap();

    assert_eq!(applied["dryRun"], false);
    assert_eq!(applied["applied"].as_array().unwrap().len(), 1);
    assert_eq!(applied["applied"][0]["files"][0], "src/lib.rs");
    assert!(applied["declined"].is_array());
    assert_eq!(
        fs::read_to_string(dir.path().join("src/lib.rs")).unwrap(),
        ORDERED
    );
    let after = client.tool("check", json!({})).unwrap();
    let rules = rules_of(&after);
    assert!(!rules.contains(&"design/declaration-groups"), "{rules:?}");
}

#[test]
fn fix_selects_by_fingerprint_and_previews_unsafe_fixes_until_asked() {
    let dir = rust_project();
    let banner = "// ===== Types =====\n\npub struct Store;\n";
    fs::write(dir.path().join("src/lib.rs"), banner).unwrap();
    let mut client = Client::start(dir.path());
    let found = client.tool("check", json!({})).unwrap();
    let banners = found["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["rule"] == "design/no-noise-comment")
        .unwrap_or_else(|| panic!("{found}"));
    let fingerprint = banners["files"]["src/lib.rs"][0][2].as_str().unwrap();

    let held = client
        .tool("fix", json!({ "fingerprints": [fingerprint] }))
        .unwrap();
    assert!(held["applied"].as_array().unwrap().is_empty());
    assert!(held["declined"].as_array().unwrap().is_empty(), "{held}");
    let preview = &held["previews"][0];
    assert_eq!(preview["safety"], "unsafe");
    assert!(
        preview["diff"]
            .as_str()
            .unwrap()
            .contains("-// ===== Types =====")
    );
    assert_eq!(preview["tool"]["name"], "fix");
    assert_eq!(preview["tool"]["arguments"]["unsafeFixes"], true);
    assert_eq!(
        fs::read_to_string(dir.path().join("src/lib.rs")).unwrap(),
        banner
    );

    let done = client
        .tool("fix", preview["tool"]["arguments"].clone())
        .unwrap();
    assert_eq!(done["applied"][0]["safety"], "unsafe");
    assert_eq!(
        fs::read_to_string(dir.path().join("src/lib.rs")).unwrap(),
        "pub struct Store;\n"
    );
}
