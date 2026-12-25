use std::path::PathBuf;

use lighthouse_model::{Abstained, Diagnostic, Fingerprint, Incomplete, Position, Severity, Span};
use lighthouse_report::{Briefing, Format, counts, deciding_severity, render};

use crate::plain;
use serde_json::json;

fn span(line: u32, col: u32, end_line: u32) -> Span {
    Span {
        start: Position { line, col },
        end: Position {
            line: end_line,
            col: 1,
        },
    }
}

fn fixture() -> Vec<Diagnostic> {
    let mut first = Diagnostic::new(
        "core/max-lines",
        Severity::Warn,
        "file has 12 lines, limit is 10",
        "src/a.txt",
        span(11, 1, 12),
        Fingerprint::new("core/max-lines", "src/a.txt", ""),
    );
    first.evidence = json!({ "lines": 12, "max": 10 });
    first.fix = Some("split the file".to_owned());
    let second = Diagnostic::new(
        "demo/boom",
        Severity::Error,
        "boom",
        "src/b c/é#1.txt",
        span(2, 5, 2),
        Fingerprint::new("demo/boom", "b", "boom"),
    );
    vec![first, second]
}

#[test]
fn counts_leave_what_nothing_decided_out_of_the_severities() {
    let mut found = fixture();
    found[0].review = Some(Abstained::Undecided);

    let counted = counts(&found, &Briefing::default());

    assert_eq!((counted.error, counted.warn, counted.review), (1, 0, 1));
}

#[test]
fn deciding_severity_is_the_authored_one_except_for_a_subject_nothing_decided() {
    let probe = "  title: Probe
  context: none
  scope: { subject: file }
  requirement: A file MUST NOT hold a probe.
  severity: error
  check: { type: model }
  examples:
    - name: bad
      language: text
      kind: invalid
      files: [{ path: a.txt, body: x }]
      expect: [{ line: 1 }]
    - name: good
      language: text
      kind: valid
      files: [{ path: a.txt, body: y }]
";
    let local = lighthouse_spec::Catalog::from_local(
        lighthouse_test_support::catalog::files(&[(
            "probe.yaml",
            lighthouse_test_support::catalog::rule("local/probe", probe),
        )]),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    let rule = local.rule("local/probe");
    let mut found = at(Severity::Info);
    assert_eq!(deciding_severity(&found, rule), Severity::Error);
    found.review = Some(Abstained::Undecided);

    assert_eq!(deciding_severity(&found, rule), Severity::Info);
}

#[test]
fn text_is_gofmt_like() {
    insta::assert_snapshot!(plain(Format::Text, &fixture(), &[]));
}

#[test]
fn sarif_carries_partial_fingerprints() {
    insta::assert_snapshot!(plain(Format::Sarif, &fixture(), &[]));
}

#[test]
fn empty_input_renders_valid_documents() {
    assert_eq!(plain(Format::Text, &[], &[]), "");
    let sarif: serde_json::Value = serde_json::from_str(&plain(Format::Sarif, &[], &[])).unwrap();
    assert_eq!(sarif["version"], "2.1.0");
    assert_eq!(sarif["runs"][0]["results"], json!([]));
}

fn parts() -> Vec<Incomplete> {
    vec![
        Incomplete::new(
            None,
            "language `go` failed, 3 file(s) not analyzed: timed out",
        ),
        Incomplete::new(PathBuf::from("src/b c/é#1.go"), "type error"),
    ]
}

#[test]
fn text_states_what_was_not_analyzed() {
    insta::assert_snapshot!(plain(Format::Text, &[], &parts()));
}

#[test]
fn sarif_marks_the_invocation_unsuccessful_with_notifications() {
    let sarif: serde_json::Value =
        serde_json::from_str(&plain(Format::Sarif, &fixture(), &parts())).unwrap();
    let invocation = &sarif["runs"][0]["invocations"][0];
    assert_eq!(invocation["executionSuccessful"], false);
    let notes = invocation["toolExecutionNotifications"].as_array().unwrap();
    assert_eq!(notes.len(), 2);
    assert_eq!(notes[0]["level"], "error");
    assert!(notes[0].get("locations").is_none());
    assert_eq!(
        notes[1]["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
        "src/b%20c/%C3%A9%231.go"
    );
    let complete: serde_json::Value =
        serde_json::from_str(&plain(Format::Sarif, &fixture(), &[])).unwrap();
    assert_eq!(
        complete["runs"][0]["invocations"][0]["executionSuccessful"],
        true
    );
}

fn at(severity: Severity) -> Diagnostic {
    Diagnostic::new(
        "core/max-lines",
        severity,
        "m",
        "a.txt",
        span(1, 1, 1),
        Fingerprint::new("core/max-lines", "a.txt", &format!("{severity}")),
    )
}

#[test]
fn sarif_maps_severities_one_to_one() {
    let findings = [at(Severity::Error), at(Severity::Warn), at(Severity::Info)];

    let sarif: serde_json::Value =
        serde_json::from_str(&plain(Format::Sarif, &findings, &[])).unwrap();

    let levels: Vec<&str> = sarif["runs"][0]["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["level"].as_str().unwrap())
        .collect();
    assert_eq!(levels, ["error", "warning", "note"]);
}

#[test]
fn sarif_describes_a_rule_by_the_rule_it_cites_and_links_its_docs() {
    let findings = fixture();
    let briefing = Briefing {
        catalog: Some(lighthouse_test_support::bundled()),
        ..Briefing::default()
    };

    let sarif: serde_json::Value =
        serde_json::from_str(&render(Format::Sarif, &findings, &[], &briefing)).unwrap();

    let rules = sarif["runs"][0]["tool"]["driver"]["rules"]
        .as_array()
        .unwrap();
    assert_eq!(rules[0]["id"], "core/max-lines");
    assert_eq!(
        rules[0]["shortDescription"]["text"],
        "Files stay within the line limit"
    );
    assert_eq!(rules[0]["defaultConfiguration"]["level"], "note");
    assert_eq!(rules[0]["properties"]["status"], "accepted");
    assert_eq!(
        rules[0]["helpUri"],
        "https://github.com/siyul-park/lighthouse/blob/main/docs/rules/core/max-lines.md"
    );
    assert_eq!(rules[1]["id"], "demo/boom");
    assert!(
        rules[1].get("helpUri").is_none(),
        "a rule without a rule has no page"
    );
    let results = sarif["runs"][0]["results"].as_array().unwrap();
    assert_eq!(results[0]["ruleIndex"], 0);
    assert_eq!(results[1]["ruleIndex"], 1);
    assert!(
        results[0]["partialFingerprints"]["lighthouse/v1"]
            .as_str()
            .is_some_and(|f| f.len() == 64)
    );
}

#[test]
fn sarif_gives_a_local_rule_no_help_uri_because_it_has_no_page() {
    let probe = "  title: Probe
  context: i
  scope: { subject: symbol }
  requirement: A MUST b.
  severity: error
  check:
    type: cel
    select: symbol
    where: 'true'
    message: x
  examples:
    - name: bad
      language: text
      kind: invalid
      files: [{ path: a.txt, body: x }]
      expect: [{ line: 1 }]
    - name: good
      language: text
      kind: valid
      files: [{ path: a.txt, body: x }]
";
    let local = lighthouse_spec::Catalog::from_local(
        lighthouse_test_support::catalog::files(&[(
            "probe.yaml",
            lighthouse_test_support::catalog::rule("local/probe", probe),
        )]),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    let finding = Diagnostic::new(
        "local/probe",
        Severity::Error,
        "m",
        "a.txt",
        span(1, 1, 1),
        Fingerprint::new("local/probe", "a.txt", ""),
    );
    let briefing = Briefing {
        catalog: Some(&local),
        ..Briefing::default()
    };

    let sarif: serde_json::Value =
        serde_json::from_str(&render(Format::Sarif, &[finding], &[], &briefing)).unwrap();

    let rule = &sarif["runs"][0]["tool"]["driver"]["rules"][0];
    assert_eq!(rule["id"], "local/probe");
    assert_eq!(rule["shortDescription"]["text"], "Probe");
    assert!(rule.get("helpUri").is_none(), "{rule}");
}

#[test]
fn sarif_lists_suppressed_findings_leaving_out_the_default_status_and_an_empty_justification() {
    use lighthouse_model::{Suppressed, SuppressionStatus};
    let found = fixture();
    let mut proposed = lighthouse_model::Suppression::external("later");
    proposed.status = SuppressionStatus::UnderReview;
    let suppressed = vec![
        Suppressed {
            diagnostic: found[0].clone(),
            suppression: lighthouse_model::Suppression::in_source("documented at its origin"),
        },
        Suppressed {
            diagnostic: found[1].clone(),
            suppression: lighthouse_model::Suppression::external("  "),
        },
        Suppressed {
            diagnostic: found[1].clone(),
            suppression: proposed,
        },
    ];
    let briefing = Briefing {
        suppressions: Some(&suppressed),
        ..Briefing::default()
    };

    let sarif: serde_json::Value =
        serde_json::from_str(&render(Format::Sarif, &[], &[], &briefing)).unwrap();

    let results = sarif["runs"][0]["results"].as_array().unwrap();
    assert_eq!(results.len(), 3);
    assert_eq!(
        results[0]["suppressions"],
        json!([{ "kind": "inSource", "justification": "documented at its origin" }])
    );
    assert_eq!(results[1]["suppressions"], json!([{ "kind": "external" }]));
    assert_eq!(
        results[2]["suppressions"],
        json!([{ "kind": "external", "status": "underReview", "justification": "later" }])
    );
}
