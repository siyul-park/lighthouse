//! An agent's `--suppress` is a proposal that hides nothing; another
//! reviewer accepts it with `review accept`, and the guards that keep an
//! agent from judging as a person or accepting its own proposal.

use std::fs;

use serde_json::{Value, json};
use tempfile::TempDir;

use crate::{
    mcp::Client,
    review::{HELPER, fingerprint_of, lighthouse, listing, records, rust_project, stdout},
};

fn project() -> TempDir {
    rust_project(&[("src/lib.rs", HELPER)])
}

/// An agent proposes to suppress `design/no-panic`, as `by` (`agent:<id>`).
fn propose(dir: &TempDir, by: &str) -> (String, Value) {
    lighthouse(dir.path()).arg("check").assert().success();
    let fingerprint = fingerprint_of(dir, "design/no-panic");
    let out = stdout(lighthouse(dir.path()).args([
        "review",
        "resolve",
        &fingerprint,
        "--judgment",
        "fail",
        "--suppress",
        "a wire name",
        "--attributed-to",
        by,
        "--format",
        "json",
    ]));
    (fingerprint, records(&out).remove(0))
}

fn accept(dir: &TempDir, fingerprint: &str, by: Option<&str>) -> std::process::Output {
    let mut command = lighthouse(dir.path());
    command.args(["review", "accept", fingerprint, "--format", "json"]);
    if let Some(by) = by {
        command.args(["--attributed-to", by]);
    }
    command.output().unwrap()
}

#[test]
fn an_agents_suppression_is_a_proposal_that_hides_nothing() {
    let dir = project();

    let (_, proposed) = propose(&dir, "agent:claude-code");

    assert_eq!(
        proposed["suppression"]["status"], "underReview",
        "{proposed}"
    );
    assert_eq!(proposed["suppression"]["kind"], "external");
    assert_eq!(
        fs::read_to_string(dir.path().join("src/lib.rs")).unwrap(),
        HELPER,
        "nothing touches the source"
    );
    let report =
        stdout(lighthouse(dir.path()).args(["check", "--format", "json", "--detail", "full"]));
    assert!(
        report.contains("design/no-panic"),
        "still reported: {report}"
    );
    assert!(
        report.contains("suppression proposed by agent:claude-code"),
        "{report}"
    );
    assert_eq!(listing(&dir, "proposed").len(), 1);
    assert!(listing(&dir, "suppressed").is_empty());
}

#[test]
fn a_proposed_suppression_is_shown_as_proposed() {
    let dir = project();
    let (fingerprint, _) = propose(&dir, "agent:claude-code");
    let args = ["review", "show", &fingerprint, "--detail", "full"];

    let text = stdout(lighthouse(dir.path()).args(args));
    let json = records(&stdout(
        lighthouse(dir.path()).args(args).args(["--format", "json"]),
    ))
    .remove(0);

    assert!(
        text.contains("(suppression proposed: a wire name)"),
        "{text}"
    );
    assert_eq!(json["suppressions"][0]["suppressionStatus"], "underReview");
}

#[test]
fn the_proposer_and_an_agent_without_an_id_cannot_accept() {
    let dir = project();
    let (fingerprint, _) = propose(&dir, "agent:claude-code");

    let own = accept(&dir, &fingerprint, Some("agent:claude-code"));
    assert!(!own.status.success());
    let said = String::from_utf8_lossy(&own.stderr);
    assert!(said.contains("cannot accept it"), "{said}");

    let nameless = accept(&dir, &fingerprint, Some("agent"));
    assert!(!nameless.status.success());
    let said = String::from_utf8_lossy(&nameless.stderr);
    assert!(said.contains("must name itself"), "{said}");
    assert_eq!(listing(&dir, "proposed").len(), 1, "still waiting");
}

#[test]
fn a_finding_nobody_proposed_a_suppression_for_cannot_be_accepted() {
    let dir = project();
    lighthouse(dir.path()).arg("check").assert().success();
    let fingerprint = fingerprint_of(&dir, "design/no-panic");

    let out = accept(&dir, &fingerprint, Some("person:kim"));

    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("no suppression is proposed"), "{said}");
}

#[test]
fn another_reviewers_acceptance_writes_the_directive() {
    let dir = project();
    let (fingerprint, _) = propose(&dir, "agent:claude-code");

    let out = accept(&dir, &fingerprint, Some("agent:opus-review"));

    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let accepted = records(&String::from_utf8(out.stdout).unwrap()).remove(0);
    assert_eq!(accepted["suppression"]["kind"], "inSource", "{accepted}");
    let source = fs::read_to_string(dir.path().join("src/lib.rs")).unwrap();
    assert!(
        source.contains("lighthouse:disable-next-line design/no-panic -- a wire name"),
        "{source}"
    );
    assert!(listing(&dir, "proposed").is_empty());
    let after =
        stdout(lighthouse(dir.path()).args(["check", "--format", "json", "--detail", "full"]));
    assert!(!after.contains("\"design/no-panic\""), "{after}");
}

#[test]
fn a_person_may_accept_and_the_mcp_never_records_a_person() {
    let dir = project();
    let (fingerprint, _) = propose(&dir, "agent:claude-code");
    let mut client = Client::start(dir.path());

    for (tool, arguments) in [
        (
            "review_resolve",
            json!({"fingerprint": fingerprint, "judgment": "fail", "attributedTo": "person:kim"}),
        ),
        (
            "review_accept",
            json!({"fingerprint": fingerprint, "attributedTo": "person:kim"}),
        ),
    ] {
        let refused = client.tool(tool, arguments).unwrap_err().to_string();
        assert!(
            refused.contains("a person's judgment cannot be recorded through MCP"),
            "{tool}: {refused}"
        );
    }
    assert_eq!(listing(&dir, "proposed").len(), 1, "nothing was recorded");

    let accepted = accept(&dir, &fingerprint, Some("person:kim"));
    assert!(accepted.status.success());
}

#[test]
fn an_accepted_suppression_is_shown_by_its_directive_before_and_after_a_check() {
    let dir = project();
    let (fingerprint, _) = propose(&dir, "agent:claude-code");
    assert!(
        accept(&dir, &fingerprint, Some("agent:opus-review"))
            .status
            .success()
    );
    let show = |format: &str| {
        stdout(lighthouse(dir.path()).args([
            "review",
            "show",
            &fingerprint,
            "--detail",
            "full",
            "--format",
            format,
        ]))
    };
    let shown = || (show("text"), records(&show("json")).remove(0));

    let before = shown();
    lighthouse(dir.path()).arg("check").assert().success();
    let after = shown();

    for (text, json) in [before, after] {
        assert!(
            text.contains("(suppression: inSource directive at src/lib.rs:"),
            "{text}"
        );
        assert!(
            text.contains("standing:    allowed: hidden: a directive in the code allows it"),
            "{text}"
        );
        assert_eq!(json["allowance"]["file"], "src/lib.rs", "{json}");
        assert_eq!(json["suppressions"][0]["suppression"], "a wire name");
        assert_eq!(json["suppressions"][0]["standing"], "allowed");
    }
}

#[test]
fn a_directive_deleted_before_the_next_check_allows_nothing() {
    let dir = project();
    lighthouse(dir.path()).arg("check").assert().success();
    let (fingerprint, _) = propose(&dir, "agent:claude-code");
    lighthouse(dir.path()).arg("check").assert().success();
    assert!(
        accept(&dir, &fingerprint, Some("agent:opus-review"))
            .status
            .success()
    );
    fs::write(dir.path().join("src/lib.rs"), HELPER).unwrap();

    let report = stdout(lighthouse(dir.path()).args(["check", "--format", "json"]));

    assert!(report.contains("design/no-panic"), "{report}");
    let all = listing(&dir, "all");
    let finding = all
        .iter()
        .find(|f| f["fingerprint"] == fingerprint.as_str());
    assert!(
        finding.is_some_and(|f| f.get("allowance").is_none() && f["state"] == "open"),
        "{all:?}"
    );
}
