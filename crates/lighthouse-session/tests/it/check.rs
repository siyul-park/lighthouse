//! A run of the project's checks and what a frontend reads out of it.

use lighthouse_engine::Overlays;
use lighthouse_report::{Detail, Format};
use lighthouse_session::environment::User;
use lighthouse_session::{CheckReport, CheckRequest, Checked, RunStatus, Session};
use serde_json::{Value, json};

use crate::fixture::{LONG, git, project, project_with, repo, session, write};

/// The run over the whole project, whatever the working directory.
fn run(session: &Session, mut request: CheckRequest) -> Checked {
    if request.paths.is_empty() {
        request.paths = vec![session.root.clone()];
    }
    lighthouse_session::check(session, &request).unwrap()
}

fn everything(session: &Session) -> Checked {
    run(session, CheckRequest::default())
}

#[test]
fn checked_summary() {
    let dir = project("error");
    let summary = everything(&session(dir.path())).summary();
    assert_eq!(summary.status, RunStatus::Findings);
    assert_eq!((summary.errors, summary.warnings, summary.infos), (1, 0, 0));
    assert_eq!(summary.reviews, 0, "an error asks for no review");

    write(dir.path(), "a.txt", "a\n");
    let clean = everything(&session(dir.path())).summary();
    assert_eq!(clean.status, RunStatus::Clean);
    assert_eq!(clean.errors, 0);

    let warned = project("warn");
    let summary = everything(&session(warned.path())).summary();
    assert_eq!((summary.errors, summary.warnings), (0, 1));
    assert_eq!(summary.reviews, 1, "a warning waits for review");
}

#[test]
fn check_reports_only_the_changed_files_of_a_working_tree() {
    let dir = repo("error");
    // `a.txt` is committed with its finding; `b.txt` is new.
    write(dir.path(), "b.txt", LONG);
    let checked = run(
        &session(dir.path()),
        CheckRequest {
            changed: true,
            ..CheckRequest::default()
        },
    );
    let files: Vec<_> = checked
        .findings()
        .iter()
        .map(|d| d.file.display().to_string())
        .collect();
    assert_eq!(files, ["b.txt"]);
    assert!(
        checked
            .messages
            .iter()
            .any(|m| m.contains("reporting 1 changed file(s)")),
        "{:?}",
        checked.messages
    );

    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "second"]);
    git(dir.path(), &["checkout", "-q", "-b", "feature"]);
    write(dir.path(), "c.txt", LONG);
    let since = run(
        &session(dir.path()),
        CheckRequest {
            diff: Some("main".to_owned()),
            ..CheckRequest::default()
        },
    );
    let files: Vec<_> = since
        .findings()
        .iter()
        .map(|d| d.file.display().to_string())
        .collect();
    assert_eq!(files, ["c.txt"]);
}

#[test]
fn checked_findings() {
    let dir = project("error");
    write(dir.path(), "b.txt", LONG);
    let findings = everything(&session(dir.path())).findings();
    let mut files: Vec<_> = findings
        .iter()
        .map(|d| d.file.display().to_string())
        .collect();
    files.sort();
    assert_eq!(files, ["a.txt", "b.txt"]);
}

#[test]
fn checked_render() {
    let dir = project("error");
    let checked = everything(&session(dir.path()));

    let text = checked.render(Format::Text, None);
    assert!(text.contains("a.txt"), "{text}");
    assert!(text.contains("a.txt is too long"), "{text}");

    let agent = checked.render(Format::Agent, Some(1));
    assert!(agent.contains("a.txt"), "{agent}");

    let sarif: Value = serde_json::from_str(&checked.render(Format::Sarif, None)).unwrap();
    assert_eq!(sarif["version"], "2.1.0");
    assert_eq!(
        sarif["runs"][0]["results"][0]["ruleId"], "local/short",
        "{sarif}"
    );

    // The limit cuts the findings the agent format shows.
    write(dir.path(), "b.txt", LONG);
    let two = everything(&session(dir.path()));
    let shown = |limit| {
        two.render(Format::Agent, Some(limit))
            .matches("is too long")
            .count()
    };
    assert!(shown(1) < shown(5));
}

#[test]
fn checked_sarif_with_fixes() {
    let dir = project("error");
    let checked = everything(&session(dir.path()));
    let properties = json!({ "agent": { "runs": 2 } });
    let log = checked.sarif_with_fixes(
        None,
        &std::collections::BTreeMap::new(),
        properties.as_object().unwrap(),
    );
    let log: Value = serde_json::from_str(&log).unwrap();
    assert_eq!(log["runs"][0]["results"].as_array().unwrap().len(), 1);
    assert_eq!(log["runs"][0]["properties"]["agent"]["runs"], 2, "{log}");
}

#[test]
fn checked_report() {
    let dir = project("error");
    let checked = everything(&session(dir.path()));

    let CheckReport::Full {
        status, summary, ..
    } = checked.report(Detail::Full, None)
    else {
        panic!("full detail gives the full report");
    };
    assert_eq!(status, RunStatus::Findings);
    assert_eq!(summary.errors, 1);

    let compact = serde_json::to_value(checked.report(Detail::Compact, None)).unwrap();
    assert!(compact.to_string().contains("local/short"), "{compact}");
    assert!(matches!(
        checked.report(Detail::Compact, None),
        CheckReport::Compact { .. }
    ));
}

#[test]
fn checked_sources() {
    let dir = project("error");
    write(dir.path(), "a.txt", "é\nb\nc\n");
    write(dir.path(), "b.txt", LONG);
    let sources = everything(&session(dir.path())).sources();
    // Only a file with findings and characters outside ASCII is read back.
    assert_eq!(sources.keys().collect::<Vec<_>>(), ["a.txt"]);
    assert_eq!(sources["a.txt"], "é\nb\nc\n");
}

#[test]
fn checked_briefing() {
    let dir = project("warn");
    let checked = everything(&session(dir.path()));
    let briefing = checked.briefing(Some(3));
    assert_eq!(briefing.limit, Some(3));
    assert!(
        briefing
            .catalog
            .is_some_and(|c| c.rule("local/short").is_some())
    );
    let findings = checked.findings();
    assert!(briefing.needs_review(&findings[0]));
}

#[test]
fn check() {
    let dir = project("error");
    let checked = everything(&session(dir.path()));
    let findings = checked.findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].rule_id, "local/short");
    assert_eq!(findings[0].file.to_str(), Some("a.txt"));

    // Only the rules asked for run; one that is not active is no rule.
    let local = run(
        &session(dir.path()),
        CheckRequest {
            rules: vec!["local/*".to_owned()],
            ..CheckRequest::default()
        },
    );
    assert_eq!(local.findings().len(), 1);
    let unknown = lighthouse_session::check(
        &session(dir.path()),
        &CheckRequest {
            rules: vec!["core/*".to_owned()],
            paths: vec![dir.path().to_owned()],
            ..CheckRequest::default()
        },
    );
    assert!(
        unknown
            .err()
            .unwrap()
            .to_string()
            .contains("no rule matches")
    );

    // A run that stores remembers its findings for review.
    let remembered = run(
        &session(dir.path()),
        CheckRequest {
            store: true,
            ..CheckRequest::default()
        },
    );
    assert_eq!(remembered.findings().len(), 1);
    assert!(
        lighthouse_session::review::list(
            dir.path(),
            &lighthouse_session::review::Query {
                rules: Vec::new(),
                status: lighthouse_session::review::StatusFilter::Open,
                all_tiers: true,
            }
        )
        .unwrap()
        .is_some_and(|listed| listed.findings.len() == 1)
    );
}

#[test]
fn remembered() {
    let dir = project("warn");
    let first = run(
        &session(dir.path()),
        CheckRequest {
            store: true,
            ..CheckRequest::default()
        },
    );
    assert_eq!(first.remembered.suppressed, 0);
    let fingerprint = first.findings()[0].fingerprint.as_str().to_owned();

    // A pass judgment keeps the warning out of the next report.
    lighthouse_session::review::resolve(
        dir.path(),
        &User::default(),
        &lighthouse_session::review::NewJudgment {
            fingerprint,
            judgment: lighthouse_session::Judgment::Pass,
            reason: Some("short notes are optional here".to_owned()),
            suppress: None,
            proposed: false,
            attribution: lighthouse_session::Attribution::new(
                lighthouse_session::AgentKind::Person,
                Some("kim".to_owned()),
            ),
            commit: None,
            expect_seen: None,
            lighthouse_version: "test".to_owned(),
        },
    )
    .unwrap();
    let second = run(
        &session(dir.path()),
        CheckRequest {
            store: true,
            ..CheckRequest::default()
        },
    );
    assert!(second.findings().is_empty());
    assert_eq!(second.remembered.suppressed, 1);
    assert!(
        second
            .remembered
            .messages
            .iter()
            .any(|m| m.contains("kept out of the report by judgments")),
        "{:?}",
        second.remembered.messages
    );
}

#[test]
fn overlays_replace_files_for_a_cold_check_too() {
    let dir = project("error");
    let session = session(dir.path());
    let plain = || {
        everything(&session)
            .run
            .diagnostics
            .iter()
            .map(|d| d.fingerprint.as_str().to_owned())
            .collect::<Vec<_>>()
    };
    let before = plain();
    assert_eq!(before.len(), 1);
    let overlaid = run(
        &session,
        CheckRequest {
            overlays: [(std::path::PathBuf::from("a.txt"), "a\n".to_owned())].into(),
            ..CheckRequest::default()
        },
    );
    assert!(overlaid.run.diagnostics.is_empty());
    assert_eq!(plain(), before);
    assert!(
        lighthouse_session::review::list(
            dir.path(),
            &lighthouse_session::review::Query {
                rules: Vec::new(),
                status: lighthouse_session::review::StatusFilter::All,
                all_tiers: true,
            }
        )
        .unwrap()
        .is_none(),
        "nothing was remembered"
    );
}

#[test]
fn unremembered() {
    let dir = project("error");
    let session = session(dir.path());

    let request = CheckRequest::unremembered(&session.root, Overlays::new());

    assert_eq!(request.paths, std::slice::from_ref(&session.root));
    assert!(!request.store && request.cache && request.models.off);
}

/// The attribute `local/size`, `own` in every language but rust, where it is
/// `rust`; and `local/sized`, which flags `a.txt` when its size is over 0.
fn sized(dir: &std::path::Path, own: &str, rust: &str) {
    write(
        dir,
        ".lighthouse/rules/size.yaml",
        &format!(
            "apiVersion: lighthouse/v1alpha1\nkind: Attribute\nmetadata:\n  name: local/size\nspec:\n  subject: file\n  field: size\n  description: A size.\n  value:\n    type: cel\n    expression: '{own}'\n  languages:\n    rust:\n      value:\n        type: cel\n        expression: '{rust}'\n"
        ),
    );
    write(
        dir,
        ".lighthouse/rules/sized.yaml",
        "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/sized\nspec:\n  title: Sized\n  context: A file has a size.\n  scope: { subject: file }\n  requirement: A file MUST NOT have a size.\n  severity: error\n  check:\n    type: cel\n    select: file\n    where: 'request.file.size > 0 && object.path == \"a.txt\"'\n    message: sized\n  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{ path: a.txt, body: x }]\n      expect: [{ line: 1 }]\n    - name: good\n      language: text\n      kind: valid\n      files: [{ path: b.txt, body: x }]\n",
    );
}

#[test]
fn the_check_revision_of_a_finding_changes_with_the_block_of_its_language_only() {
    let dir = project_with("error", "\"local/sized\" = \"error\"\n");
    let revision = |own: &str, rust: &str| {
        sized(dir.path(), own, rust);
        run(
            &session(dir.path()),
            CheckRequest {
                store: true,
                ..CheckRequest::default()
            },
        );
        let query = lighthouse_session::review::Query {
            rules: vec!["local/sized".to_owned()],
            status: lighthouse_session::review::StatusFilter::Open,
            all_tiers: true,
        };
        let listed = lighthouse_session::review::list(dir.path(), &query)
            .unwrap()
            .unwrap();
        listed.findings[0].check_revision.clone().unwrap()
    };

    let first = revision("1", "1");
    let rust_edited = revision("1", "2");
    let own_edited = revision("2", "2");

    assert_eq!(first, rust_edited, "a text finding reads no rust block");
    assert_ne!(rust_edited, own_edited);
}
