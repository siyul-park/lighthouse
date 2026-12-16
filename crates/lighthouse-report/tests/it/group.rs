//! The grouped shape of the agent formats, and what a group says of its fix.

use std::collections::BTreeMap;

use lighthouse_model::{
    Diagnostic, Fingerprint, Position, Preview, PreviewEdit, PreviewFile, Safety, Severity, Span,
    Unavailable,
};
use lighthouse_report::{
    Aim, Apply, Briefing, CheckBy, CheckInfo, Descriptor, Entry, FixBy, FixInfo, Format,
    GroupOptions, Grouped, render,
};
use serde_json::{Value, json};

use crate::json_of;

fn span(line: u32) -> Span {
    Span {
        start: Position { line, col: 1 },
        end: Position {
            line: line + 8,
            col: 2,
        },
    }
}

fn unknown_rule() -> Diagnostic {
    Diagnostic::new(
        "acme/custom",
        Severity::Error,
        "custom finding",
        "a.txt",
        span(1),
        Fingerprint::new("acme/custom", "a.txt", ""),
    )
}

fn entry(rule: &str, severity: Severity, path: &str, line: u32, fingerprint: &str) -> Entry {
    Entry {
        rule: rule.to_owned(),
        severity,
        authored: severity,
        review: severity != Severity::Error,
        path: path.to_owned(),
        line,
        col: 1,
        message: format!("finding at {line}"),
        symbol: None,
        evidence: Value::Null,
        attributes: serde_json::Map::new(),
        note: None,
        fingerprint: fingerprint.to_owned(),
        subject: None,
    }
}

/// A fingerprint that starts with `n`, so short prefixes tell them apart.
fn spread(n: u32) -> String {
    format!("{n:x}{}", "0".repeat(63))
}

fn grouped_entries() -> Vec<Entry> {
    let fingerprint = |n: u32| spread(n);
    vec![
        entry("acme/a", Severity::Warn, "x.go", 3, &fingerprint(1)),
        entry("acme/a", Severity::Warn, "x.go", 1, &fingerprint(2)),
        entry("acme/b", Severity::Error, "y.go", 9, &fingerprint(3)),
    ]
}

#[test]
fn grouped_of_orders_errors_first_and_cuts_at_the_limit() {
    let all = Grouped::of(grouped_entries(), &GroupOptions::default());
    let rules: Vec<_> = json_of(&all.data())["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["rule"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(rules, ["acme/b", "acme/a"]);

    let cut = Grouped::of(
        grouped_entries(),
        &GroupOptions {
            limit: Some(2),
            ..GroupOptions::default()
        },
    );
    assert_eq!(
        json_of(&cut.data())["omitted"],
        json!({ "groups": 0, "findings": 1 })
    );
    let rows = &json_of(&cut.data())["groups"][1]["files"]["x.go"];
    assert_eq!(rows[0][0], "1:1", "findings are in file order");
}

#[test]
fn grouped_fields_say_how_to_resolve_once_when_a_finding_asks_for_review() {
    let grouped = Grouped::of(grouped_entries(), &GroupOptions::default());
    let fields = json_of(&grouped.data());
    assert!(fields["resolve"].is_string() && fields["judgments"].is_object());
    let errors_only = Grouped::of(
        vec![entry("acme/b", Severity::Error, "y.go", 9, &spread(3))],
        &GroupOptions::default(),
    );
    assert!(json_of(&errors_only.data()).get("resolve").is_none());
}

#[test]
fn grouped_asks_review_when_a_shown_finding_does() {
    assert!(Grouped::of(grouped_entries(), &GroupOptions::default()).asks_review());
    let only_error = vec![entry("acme/b", Severity::Error, "y.go", 9, &spread(3))];
    assert!(!Grouped::of(only_error, &GroupOptions::default()).asks_review());
}

#[test]
fn grouped_text_prints_a_header_and_a_line_per_finding() {
    let text = Grouped::of(grouped_entries(), &GroupOptions::default()).text();
    assert!(
        text.starts_with("acme/b error\n  y.go:9:1 finding at 9 3000000\n"),
        "{text}"
    );
    assert!(text.contains("acme/a warn [review]\n  x.go:1:1"), "{text}");
}

#[test]
fn a_mixed_group_asks_for_review_and_marks_the_instances_that_do() {
    let mut asking = entry("acme/a", Severity::Warn, "x.go", 1, &spread(1));
    asking.review = true;
    let mut plain = entry("acme/a", Severity::Warn, "x.go", 2, &spread(2));
    plain.review = false;
    let mut reversed = vec![plain.clone(), asking.clone()];
    reversed.reverse();
    for entries in [vec![asking.clone(), plain.clone()], reversed] {
        let grouped = Grouped::of(entries, &GroupOptions::default());
        assert!(grouped.asks_review());
        let fields = json_of(&grouped.data());
        let group = &fields["groups"][0];
        assert_eq!(group["review"], true);
        let rows = group["files"]["x.go"].as_array().unwrap();
        assert_eq!(rows[0][3], json!({ "review": true }));
        assert_eq!(rows[1].as_array().unwrap().len(), 3, "{rows:?}");
        assert!(fields["resolve"].is_string());
        assert!(
            grouped
                .text()
                .contains("x.go:1:1 finding at 1 1000000 [review]\n")
        );
    }
    let only = Grouped::of(vec![asking], &GroupOptions::default());
    let rows = &json_of(&only.data())["groups"][0]["files"]["x.go"];
    assert_eq!(rows[0].as_array().unwrap().len(), 3, "not mixed: no marker");
}

#[test]
fn a_symbol_is_dropped_only_when_the_message_names_it_as_a_word() {
    let mut named = entry("acme/a", Severity::Warn, "x.go", 1, &spread(1));
    named.symbol = Some("pkg::Foo#function".to_owned());
    named.message = "function Foo is bad".to_owned();
    let mut confusable = named.clone();
    confusable.message = "function FooBar is bad".to_owned();
    confusable.fingerprint = spread(2);
    confusable.line = 2;
    let fields = json_of(&Grouped::of(vec![named], &GroupOptions::default()).data());
    assert!(fields["groups"][0].get("evidence").is_none(), "{fields:?}");
    let fields = json_of(&Grouped::of(vec![confusable], &GroupOptions::default()).data());
    assert_eq!(
        fields["groups"][0]["evidence"]["symbol"],
        "pkg::Foo#function"
    );
}

#[test]
fn evidence_note_and_fix_have_their_own_slots() {
    let mut e = entry("acme/a", Severity::Warn, "x.go", 1, &spread(1));
    e.evidence = json!({ "note": "evidence called note", "fix": 1, "other": 1 });
    e.note = Some("the real note".to_owned());
    let mut f = entry("acme/a", Severity::Warn, "x.go", 2, &spread(2));
    f.evidence = json!({ "note": "different", "fix": 2, "other": 1 });
    let fields = json_of(&Grouped::of(vec![e, f], &GroupOptions::default()).data());
    let rows = fields["groups"][0]["files"]["x.go"].as_array().unwrap();
    assert_eq!(rows[0][3]["note"], "the real note");
    assert_eq!(rows[0][3]["evidence"]["note"], "evidence called note");
    assert_eq!(fields["groups"][0]["evidence"], json!({ "other": 1 }));
}

fn at(line: u32, col: u32) -> Position {
    Position { line, col }
}

#[test]
fn sarif_columns_count_utf16_code_units_and_not_bytes() {
    // "é" is two bytes and one unit; "😀" four bytes and two units.
    let line = "é😀x := 1";
    let before = format!("{line}\n");
    let mut d = unknown_rule();
    d.file = "a.go".into();
    d.span = Span {
        start: at(1, 7),
        end: at(1, 8),
    };
    let sources = BTreeMap::from([("a.go".to_owned(), before)]);
    let briefing = Briefing {
        sources: Some(&sources),
        ..Briefing::default()
    };
    let sarif: Value = serde_json::from_str(&render(Format::Sarif, &[d], &[], &briefing)).unwrap();
    let result = &sarif["runs"][0]["results"][0];
    let region = &result["locations"][0]["physicalLocation"]["region"];
    assert_eq!(
        (region["startColumn"].as_u64(), region["endColumn"].as_u64()),
        (Some(4), Some(5))
    );
    assert!(
        result.get("fixes").is_none(),
        "a check computes no fix: {result}"
    );
}

#[test]
fn sarif_carries_the_preview_of_a_fix_run_as_fixes_in_utf16_columns() {
    let line = "é😀x := 1";
    let mut d = unknown_rule();
    d.file = "a.go".into();
    d.span = Span {
        start: at(1, 7),
        end: at(1, 8),
    };
    let fix = Preview {
        fingerprint: d.fingerprint.clone(),
        safety: Safety::Unsafe,
        description: "rename".to_owned(),
        files: vec![PreviewFile {
            path: "a.go".to_owned(),
            hunks: String::new(),
            edits: vec![PreviewEdit {
                start: at(1, 4),
                end: at(1, 5),
                text: "y".to_owned(),
            }],
        }],
    };
    let fixes = BTreeMap::from([(d.fingerprint.as_str().to_owned(), fix)]);
    let sources = BTreeMap::from([("a.go".to_owned(), format!("{line}\n"))]);
    let briefing = Briefing {
        fixes: Some(&fixes),
        sources: Some(&sources),
        ..Briefing::default()
    };

    let sarif: Value = serde_json::from_str(&render(Format::Sarif, &[d], &[], &briefing)).unwrap();

    let result = &sarif["runs"][0]["results"][0];
    let change = &result["fixes"][0]["artifactChanges"][0];
    assert_eq!(change["artifactLocation"]["uri"], "a.go");
    assert_eq!(result["fixes"][0]["description"]["text"], "rename");
    assert_eq!(change["replacements"][0]["insertedContent"]["text"], "y");
    assert_eq!(change["replacements"][0]["deletedRegion"]["startColumn"], 4);
}

#[test]
fn a_finding_carries_no_fix_in_any_format() {
    let findings = [unknown_rule()];
    let briefing = Briefing::default();

    let compact = crate::agent_json(&findings, &[], &briefing);
    let sarif = render(Format::Sarif, &findings, &[], &briefing);
    let text = render(Format::Agent, &findings, &[], &briefing);

    let report: Value = serde_json::from_str(&compact).unwrap();
    assert!(
        report["groups"][0]["files"]["a.txt"][0]
            .get(3)
            .is_none_or(|v| v.get("fix").is_none())
    );
    assert!(!sarif.contains("\"fixes\""), "{sarif}");
    assert!(!text.contains("\n    fix ["), "{text}");
}

fn fix_of(by: FixBy, safety: Safety, why: Option<Unavailable>, written: Option<bool>) -> FixInfo {
    FixInfo {
        by,
        safety,
        runs: why.is_none(),
        why,
        written,
        apply: Apply::of(Aim::Rule("acme/a"), false),
    }
}

fn described(descriptor: Descriptor, tool_form: bool) -> String {
    let descriptors = BTreeMap::from([("acme/a".to_owned(), descriptor)]);
    let entries = vec![entry("acme/a", Severity::Warn, "x.go", 1, &spread(1))];
    Grouped::of(
        entries,
        &GroupOptions {
            descriptors: Some(&descriptors),
            tool_form,
            ..GroupOptions::default()
        },
    )
    .text()
}

fn descriptor(fix: Option<FixInfo>, brief: bool) -> Descriptor {
    Descriptor {
        check: CheckInfo {
            by: CheckBy::Cel,
            runs: true,
        },
        fix,
        brief,
    }
}

#[test]
fn a_group_says_in_one_line_how_its_fix_is_made_and_applied() {
    let safe = descriptor(Some(fix_of(FixBy::Cel, Safety::Safe, None, None)), false);
    let text = described(safe.clone(), false);
    assert!(
        text.contains("  fix: safe (cel) \u{2014} lighthouse check --fix --rule acme/a\n"),
        "{text}"
    );
    let text = described(safe, true);
    assert!(
        text.contains("  fix: safe (cel) \u{2014} fix {\"rule\":[\"acme/a\"]}\n"),
        "{text}"
    );

    let asked = fix_of(FixBy::Model, Safety::Unsafe, None, Some(false));
    let text = described(descriptor(Some(asked), true), false);
    assert!(
        text.contains(
            "  fix: unsafe (model, previewed; apply each preview by its fingerprint) \u{2014} lighthouse check --fix --rule acme/a\n"
        ),
        "{text}"
    );

    let allowed = fix_of(FixBy::Command, Safety::Unsafe, None, Some(true));
    let text = described(descriptor(Some(allowed), true), false);
    assert!(
        text.contains("fix: unsafe (command, written under `[fix] unsafe`)"),
        "{text}"
    );
}

#[test]
fn a_group_without_a_fix_or_with_one_that_does_not_run_points_to_the_brief() {
    let none = described(descriptor(None, true), true);
    assert!(
        none.contains(&format!(
            "  fix: none \u{2014} review_show {} for a brief\n",
            spread(1)
        )),
        "{none}"
    );

    let idle = fix_of(
        FixBy::Model,
        Safety::Unsafe,
        Some(Unavailable::NoAgentBinding),
        Some(false),
    );
    let text = described(descriptor(Some(idle), true), false);
    assert!(
        text.contains(&format!(
            "  fix: unsafe (model, not running: no agent binding) \u{2014} lighthouse review show {} for a brief\n",
            spread(1)
        )),
        "{text}"
    );
}

#[test]
fn a_group_in_json_carries_the_descriptor_once() {
    let idle = fix_of(
        FixBy::Command,
        Safety::Safe,
        Some(Unavailable::NoSandbox),
        None,
    );
    let descriptors = BTreeMap::from([("acme/a".to_owned(), descriptor(Some(idle), true))]);
    let entries = vec![
        entry("acme/a", Severity::Warn, "x.go", 1, &spread(1)),
        entry("acme/a", Severity::Warn, "x.go", 2, &spread(2)),
    ];

    let group = &json_of(
        &Grouped::of(
            entries,
            &GroupOptions {
                descriptors: Some(&descriptors),
                ..GroupOptions::default()
            },
        )
        .data(),
    )["groups"][0];

    assert_eq!(group["check"], json!({"by": "cel", "runs": true}));
    assert_eq!(
        group["fix"],
        json!({
            "by": "command",
            "safety": "safe",
            "runs": false,
            "why": "sandbox unavailable",
            "apply": "lighthouse check --fix --rule acme/a",
            "tool": {"name": "fix", "arguments": {"rule": ["acme/a"]}}
        })
    );
    assert_eq!(group["brief"], true);
}

#[test]
fn a_tool_call_is_a_line_of_its_name_and_arguments() {
    let call = Apply::of(Aim::Findings(&["a1b2c3d", "e4f5a6b"]), true);

    assert_eq!(
        call.tool_line(),
        r#"fix {"fingerprints":["a1b2c3d","e4f5a6b"],"unsafeFixes":true}"#
    );
}

#[test]
fn a_descriptor_line_for_a_rule_without_a_fix_names_the_brief_of_the_finding() {
    let none = descriptor(None, true);

    assert_eq!(
        none.line("a1b2c3d", false),
        "fix: none \u{2014} lighthouse review show a1b2c3d for a brief"
    );
}

#[test]
fn gap() {
    let item = lighthouse_model::Incomplete {
        path: Some("a.rs".into()),
        provider: None,
        reason: "it did not parse".to_owned(),
    };

    let gap = lighthouse_report::Gap::from(&item);

    assert_eq!(gap.kind, "incomplete");
    assert_eq!(gap.path, item.path);
    assert_eq!(gap.reason, item.reason);
}

#[test]
fn a_check_is_decided_by_the_provider_named_by_its_type() {
    assert_eq!(CheckBy::named("cel"), CheckBy::Cel);
    assert_eq!(CheckBy::named("command"), CheckBy::Command);
    assert_eq!(CheckBy::named("model"), CheckBy::Model);
}

#[test]
#[should_panic(expected = "no word for a check of type `rpc`")]
fn a_check_of_a_type_the_descriptor_cannot_say_is_refused() {
    let _ = CheckBy::named("rpc");
}

#[test]
fn every_check_of_the_bundled_rules_has_a_word() {
    let names: std::collections::BTreeSet<_> = lighthouse_test_support::bundled()
        .rules()
        .flat_map(|rule| rule.checks().map(|check| check.kind.name()))
        .collect();

    assert!(names.len() >= 2, "{names:?}");
    for name in names {
        assert_eq!(CheckBy::named(name).as_str(), name);
    }
}
