//! An agent's `--suppress` is a proposal that hides nothing; another
//! reviewer accepts it with `review accept`, and the guards that keep an
//! agent from judging as a person or accepting its own proposal.

use crate::support::{lighthouse, read, records, stdout, write};
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::{
    mcp::Client,
    review::{
        HELPER, LONG_NAME, change_the_evidence, fingerprint_of, listing, rust_project, shown,
    },
};

fn project() -> TempDir {
    rust_project(&[("src/lib.rs", HELPER)])
}

/// An agent proposes to suppress `design/no-panic`, as `by` (`agent:<id>`).
fn propose(dir: &TempDir, by: &str) -> (String, Value) {
    lighthouse(dir.path()).arg("check").assert().success();
    let fingerprint = fingerprint_of(dir, "design/no-panic");
    let proposed = suppress(dir, &fingerprint, by);
    (fingerprint, proposed)
}

/// `by` suppresses the finding: a proposal when it is an agent.
fn suppress(dir: &TempDir, fingerprint: &str, by: &str) -> Value {
    let out = stdout(lighthouse(dir.path()).args([
        "review",
        "resolve",
        fingerprint,
        "--judgment",
        "fail",
        "--suppress",
        "a wire name",
        "--attributed-to",
        by,
        "--format",
        "json",
    ]));
    records(&out).remove(0)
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
        read(&dir, "src/lib.rs"),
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
    assert_eq!(json["ruling"]["status"], "underReview", "{json}");
    assert_eq!(json["ruling"]["justification"], "a wire name", "{json}");
    assert!(json.get("suppressions").is_none(), "{json}");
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
fn a_proposal_is_accepted_after_a_persons_judgment_has_expired() {
    let dir = rust_project(&[("src/lib.rs", LONG_NAME)]);
    lighthouse(dir.path()).arg("check").assert().success();
    let fingerprint = fingerprint_of(&dir, "design/max-name-words");
    lighthouse(dir.path())
        .args(["review", "resolve", &fingerprint, "--judgment", "pass"])
        .args(["--attributed-to", "person:kim"])
        .assert()
        .success();
    change_the_evidence(&dir);
    lighthouse(dir.path()).arg("check").assert().success();
    suppress(&dir, &fingerprint, "agent:claude-code");
    assert_eq!(listing(&dir, "proposed").len(), 1);

    let accepted = accept(&dir, &fingerprint, Some("agent:opus-review"));

    let said = String::from_utf8_lossy(&accepted.stderr);
    assert!(accepted.status.success(), "{said}");
    lighthouse(dir.path())
        .arg("check")
        .assert()
        .success()
        .stdout("");
    assert!(read(&dir, "src/lib.rs").contains("lighthouse:disable-next-line"));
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
    let source = read(&dir, "src/lib.rs");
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
    let show = |detail: &str, format: &str| {
        stdout(lighthouse(dir.path()).args([
            "review",
            "show",
            &fingerprint,
            "--detail",
            detail,
            "--format",
            format,
        ]))
    };
    let shown = || {
        (
            [show("compact", "text"), show("full", "text")],
            records(&show("full", "json")).remove(0),
        )
    };

    let before = shown();
    lighthouse(dir.path()).arg("check").assert().success();
    let after = shown();

    for (texts, json) in [before, after] {
        for text in texts {
            assert!(
                text.contains("allowed:     inSource directive at src/lib.rs:"),
                "{text}"
            );
            assert!(!text.contains("(suppression"), "{text}");
        }
        assert_eq!(json["suppression"]["file"], "src/lib.rs", "{json}");
        // What the log says, which has no suppression of an accepted one.
        assert!(json["ruling"]["justification"].is_null(), "{json}");
        assert_eq!(json["ruling"]["standing"], "allowed");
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
    write(&dir, "src/lib.rs", HELPER);

    let report = stdout(lighthouse(dir.path()).args(["check", "--format", "json"]));

    assert!(report.contains("design/no-panic"), "{report}");
    let all = listing(&dir, "all");
    let finding = all
        .iter()
        .find(|f| f["fingerprint"] == fingerprint.as_str());
    assert!(
        finding.is_some_and(|f| f.get("suppression").is_none() && f["status"] == "open"),
        "{all:?}"
    );
}

/// Two findings nothing but their order tells apart.
const TWICE: &str = "pub fn run(x: u8) -> u8 {\n    let y = x + 1; // TODO: handle overflow\n    let z = y + 1; // TODO: handle overflow\n    z\n}\n";

/// A project with `TWICE`, both of its findings judged: the one `suppressed`
/// names by an agent's proposal, the other by a person.
fn judged_twice(suppressed: usize) -> (TempDir, [String; 2], Value) {
    let dir = rust_project(&[("src/lib.rs", TWICE)]);
    lighthouse(dir.path()).arg("check").assert().success();
    let both = fingerprints(&dir);
    assert_eq!(both.len(), 2);
    let pair = [both[suppressed].clone(), both[1 - suppressed].clone()];
    let judge = |fingerprint: &str, extra: &[&str]| {
        lighthouse(dir.path())
            .args(["review", "resolve", fingerprint, "--judgment", "fail"])
            .args(extra)
            .assert()
            .success();
    };
    judge(&pair[1], &["--attributed-to", "person:kim"]);
    let proposal = ["--suppress", "a wire name", "--attributed-to", "agent:one"];
    judge(&pair[0], &proposal);
    let judgment = shown(&dir, &pair[1])["judgment"].clone();
    assert!(!judgment.is_null());
    (dir, pair, judgment)
}

/// Both findings, by line.
fn fingerprints(dir: &TempDir) -> Vec<String> {
    let mut found = listing(dir, "all");
    found.retain(|f| f["rule"] == "design/no-todo" && f["status"] != "resolved");
    found.sort_by_key(|f| f["locator"]["span"]["start"]["line"].as_u64());
    found
        .iter()
        .map(|f| f["fingerprint"].as_str().unwrap().to_owned())
        .collect()
}

/// The directive goes on the line of the finding accepted, so the other keeps
/// its judgment and is still reported.
#[test]
fn accepting_one_of_two_equal_findings_allows_that_one_alone() {
    for suppressed in [0, 1] {
        let (dir, [one, other], judgment) = judged_twice(suppressed);

        let accepted = accept(&dir, &one, Some("agent:opus-review"));

        assert!(accepted.status.success());
        let stands = |when: &str| {
            let finding = shown(&dir, &one);
            assert_eq!(finding["standing"], "allowed", "{when}: {finding}");
            let finding = shown(&dir, &other);
            assert_eq!(finding["standing"], "judged", "{when}: {finding}");
            assert_eq!(shown(&dir, &other)["judgment"], judgment, "{when}");
        };
        stands("at once");
        lighthouse(dir.path()).arg("check").assert().success();
        stands("after check");
    }
}

#[test]
fn a_directive_for_one_of_two_equal_findings_leaves_the_other_its_identity() {
    for suppressed in [0, 1] {
        let (dir, [one, other], judgment) = judged_twice(suppressed);
        let line = suppressed + 1;
        let mut lines: Vec<&str> = TWICE.lines().collect();
        lines.insert(
            line,
            "    // lighthouse:disable-next-line design/no-todo -- tracked elsewhere",
        );
        write(&dir, "src/lib.rs", lines.join("\n") + "\n");

        lighthouse(dir.path()).arg("check").assert().success();

        let allowed = shown(&dir, &one);
        assert_eq!(allowed["suppression"]["kind"], "inSource", "{allowed}");
        let kept = shown(&dir, &other);
        assert_eq!(kept["status"], "open", "{suppressed}: {kept}");
        assert_eq!(kept["judgment"], judgment, "{suppressed}: {kept}");
        assert!(kept["suppression"].is_null(), "{suppressed}: {kept}");
    }
}

#[test]
fn a_cache_that_cannot_be_written_loses_no_judgment() {
    let dir = project();
    let (fingerprint, _) = propose(&dir, "agent:claude-code");
    rusqlite::Connection::open(dir.path().join(".lighthouse/lighthouse.db"))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER no_suppression BEFORE INSERT ON suppressions \
             BEGIN SELECT RAISE(ABORT, 'the cache is full'); END;",
        )
        .unwrap();

    let out = accept(&dir, &fingerprint, Some("agent:opus-review"));

    assert!(!out.status.success(), "the failure is told");
    let source = read(&dir, "src/lib.rs");
    assert!(source.contains("lighthouse:"), "{source}");
    let log = read(&dir, ".lighthouse/judgments.jsonl");
    assert!(
        log.contains("agent:opus-review") || log.contains("opus-review"),
        "{log}"
    );
}
