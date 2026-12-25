//! The judgment log: what is written, what is read back, and what is refused.

use std::fs;

use crate::support::*;
use lighthouse_model::{
    AgentKind, Attribution, Judgment, Label, SuppressionKind, SuppressionStatus,
};
use lighthouse_protocol::{canonical, hash};
use lighthouse_store::{
    Error, JudgmentSpec, Observed, Records, Standing, StatusFilter, Store, SuppressionSpec,
};
use tempfile::TempDir;

/// A project root that has recorded `findings` and judged some of them.
fn clone_with(findings: &[Observed], judged: &[(&str, Judgment)]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    store.record(&run(findings.to_vec())).unwrap();
    for (fingerprint, judgment) in judged {
        judge(&mut store, fingerprint, *judgment);
    }
    dir
}

#[test]
fn a_rule_log_carries_judgments_and_suppressions_to_another_clone() {
    let findings = [
        observed("f1", "design/a", "a.go"),
        observed("f2", "design/a", "b.go"),
    ];
    let author = tempfile::tempdir().unwrap();
    let mut store = Store::open(author.path()).unwrap();
    store.record(&run(findings.to_vec())).unwrap();
    judge_suppressed(&mut store, "f1", "named policy");
    drop(store);
    assert_eq!(
        log_of(author.path()).lines().count(),
        2,
        "a judgment and its suppression"
    );

    let teammate = tempfile::tempdir().unwrap();
    fs::create_dir_all(teammate.path().join(".lighthouse")).unwrap();
    fs::write(Store::log_path_in(teammate.path()), log_of(author.path())).unwrap();
    let mut store = Store::open_existing(teammate.path()).unwrap().unwrap();
    store.record(&run(findings.to_vec())).unwrap();
    assert_eq!(standing_of(&store, "f1"), Some(Standing::Suppressed));
    assert_eq!(standing_of(&store, "f2"), None);
    let history = store.history("f1").unwrap();
    assert_eq!(history[0].spec.judgment, Judgment::Fail);
    assert_eq!(
        history[0].spec.was_attributed_to.id.as_deref(),
        Some("claude")
    );
    assert_eq!(
        history[0].suppressions[0].spec.justification,
        "named policy"
    );
}

#[test]
fn a_judgment_is_logged_before_the_cache_and_the_cache_is_rebuilt_from_the_log() {
    let findings = [observed("f1", "design/a", "a.go")];
    let dir = clone_with(&findings, &[("f1", Judgment::Pass)]);
    drop(Store::open(dir.path()).unwrap());
    fs::remove_file(Store::path_in(dir.path())).unwrap();
    for suffix in ["-wal", "-shm"] {
        let _ = fs::remove_file(format!("{}{suffix}", Store::path_in(dir.path()).display()));
    }
    let mut rebuilt = Store::open(dir.path()).unwrap();
    assert_eq!(rebuilt.history("f1").unwrap().len(), 1);
    rebuilt.record(&run(findings.to_vec())).unwrap();
    assert_eq!(standing_of(&rebuilt, "f1"), Some(Standing::Suppressed));
}

#[test]
fn a_deleted_log_is_not_written_again_from_the_cache() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    store
        .record(&run(vec![observed("f1", "design/a", "a.go")]))
        .unwrap();
    judge_suppressed(&mut store, "f1", "named policy");
    drop(store);
    fs::remove_file(Store::log_path_in(dir.path())).unwrap();

    let store = Store::open(dir.path()).unwrap();

    assert!(
        store.history("f1").unwrap().is_empty(),
        "the log is the truth"
    );
    assert_eq!(standing_of(&store, "f1"), None);
    drop(store);
    assert!(
        !Store::log_path_in(dir.path()).exists(),
        "and opening wrote nothing"
    );
}

#[test]
fn concatenated_logs_apply_every_rule_once() {
    let findings = [
        observed("f1", "design/a", "a.go"),
        observed("f2", "design/a", "b.go"),
    ];
    let one = clone_with(&findings, &[("f1", Judgment::Pass)]);
    let two = clone_with(&findings, &[("f2", Judgment::NotApplicable)]);
    let merged = tempfile::tempdir().unwrap();
    fs::create_dir_all(merged.path().join(".lighthouse")).unwrap();
    let union = format!(
        "{}{}{}",
        log_of(one.path()),
        log_of(two.path()),
        log_of(one.path())
    );
    fs::write(Store::log_path_in(merged.path()), union).unwrap();

    let mut store = Store::open(merged.path()).unwrap();
    store.record(&run(findings.to_vec())).unwrap();
    assert_eq!(standing_of(&store, "f1"), Some(Standing::Suppressed));
    assert_eq!(standing_of(&store, "f2"), Some(Standing::Suppressed));
    assert_eq!(
        store.history("f1").unwrap().len(),
        1,
        "the duplicate line is one record"
    );
    assert_eq!(store.history("f2").unwrap().len(), 1);
    drop(store);
    assert_eq!(
        log_of(merged.path()).lines().count(),
        3,
        "the log is left as merged"
    );
}

#[test]
fn log_lines_are_canonical_and_unchanged_by_reading() {
    let dir = clone_with(
        &[observed("f1", "design/a", "a.go")],
        &[("f1", Judgment::Pass)],
    );
    let log = log_of(dir.path());
    let line = log.lines().next().unwrap();
    let value: serde_json::Value = serde_json::from_str(line).unwrap();
    let keys: Vec<&String> = value["spec"].as_object().unwrap().keys().collect();
    let mut sorted = keys.clone();
    sorted.sort();
    assert_eq!(keys, sorted, "keys are sorted");
    assert!(
        line.starts_with(
            "{\"apiVersion\":\"lighthouse/v1alpha1\",\"kind\":\"Judgment\",\"metadata\":{\"name\":"
        ),
        "{line}"
    );
    assert_eq!(value["spec"]["ruleName"], "design/a");
    assert_eq!(value["spec"]["judgment"], "pass");
    assert_eq!(value["spec"]["meaningVersion"], "sem1");
    assert_eq!(value["spec"]["wasAttributedTo"]["type"], "SoftwareAgent");
    assert!(value["spec"]["generatedAtTime"].is_string());
    assert!(
        !line.contains(": ") && !line.contains(", "),
        "compact: {line}"
    );
    drop(Store::open(dir.path()).unwrap());
    assert_eq!(log_of(dir.path()), log);
}

#[test]
fn an_unreadable_or_altered_log_line_is_an_error_naming_the_line() {
    let dir = clone_with(
        &[observed("f1", "design/a", "a.go")],
        &[("f1", Judgment::Pass)],
    );
    let log = log_of(dir.path());
    let path = Store::log_path_in(dir.path());

    fs::write(&path, format!("{log}not json\n")).unwrap();
    let error = Store::open(dir.path()).err().unwrap();
    assert!(matches!(error, Error::Log { line: 2, .. }), "{error}");

    fs::write(
        &path,
        log.replace("\"judgment\":\"pass\"", "\"judgment\":\"fail\""),
    )
    .unwrap();
    let error = Store::open(dir.path()).err().unwrap();
    assert!(
        error.to_string().contains("the id does not match"),
        "{error}"
    );
}

#[test]
fn a_line_of_any_other_kind_is_an_error_naming_the_file_and_the_line() {
    let dir = clone_with(
        &[observed("f1", "design/a", "a.go")],
        &[("f1", Judgment::Pass)],
    );
    let log = log_of(dir.path());
    let path = Store::log_path_in(dir.path());
    let signal = r#"{"apiVersion":"lighthouse/v1alpha1","kind":"Signal","metadata":{"name":"s1"},"spec":{}}"#;
    let flat = r#"{"fingerprint":"f9","id":"x"}"#;
    let newer = log.replace("v1alpha1", "v9");

    for (line, mention) in [
        (signal, "`Signal` is not a kind of the judgment log"),
        (flat, "no `kind`"),
        (newer.as_str().trim_end(), "`apiVersion`"),
    ] {
        fs::write(&path, format!("{log}{line}\n")).unwrap();
        let error = Store::open(dir.path()).err().unwrap();
        let message = error.to_string();
        assert!(matches!(error, Error::Log { line: 2, .. }), "{message}");
        assert!(message.contains("judgments.jsonl"), "{message}");
        assert!(message.contains(mention), "{message}");
    }
}

#[test]
fn an_append_after_a_line_without_a_newline_starts_a_new_line() {
    let dir = clone_with(
        &[observed("f1", "design/a", "a.go")],
        &[("f1", Judgment::Pass)],
    );
    let path = Store::log_path_in(dir.path());
    let log = log_of(dir.path());
    fs::write(&path, log.trim_end()).unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    store
        .record(&run(vec![observed("f1", "design/a", "a.go")]))
        .unwrap();
    judge(&mut store, "f1", Judgment::Fail);
    assert_eq!(log_of(dir.path()).lines().count(), 2);
    drop(store);
    assert_eq!(
        Store::open(dir.path())
            .unwrap()
            .history("f1")
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn a_judgment_with_a_field_this_build_does_not_know_is_still_read() {
    let dir = clone_with(
        &[observed("f1", "design/a", "a.go")],
        &[("f1", Judgment::Pass)],
    );
    let path = Store::log_path_in(dir.path());
    let mut record: serde_json::Value = serde_json::from_str(log_of(dir.path()).trim()).unwrap();
    record["spec"]["futureField"] = serde_json::json!({ "from": "a newer build" });
    let canonical = serde_json::to_string(&record["spec"]).unwrap();
    record["metadata"]["name"] = lighthouse_protocol::hash::short(&canonical, 16).into();
    fs::write(&path, format!("{record}\n")).unwrap();
    fs::remove_file(Store::path_in(dir.path())).unwrap();

    let store = Store::open(dir.path()).unwrap();

    assert_eq!(store.history("f1").unwrap().len(), 1);
}

#[test]
fn an_in_source_suppression_is_never_a_record_of_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    store
        .record(&run(vec![observed("f1", "design/a", "a.go")]))
        .unwrap();
    judge_suppressed(&mut store, "f1", "named policy");
    drop(store);
    let path = Store::log_path_in(dir.path());
    let lines: Vec<String> = log_of(dir.path()).lines().map(str::to_owned).collect();
    let mut record: serde_json::Value = serde_json::from_str(&lines[1]).unwrap();
    record["spec"]["kind"] = "inSource".into();
    let canonical = serde_json::to_string(&record["spec"]).unwrap();
    record["metadata"]["name"] = lighthouse_protocol::hash::short(&canonical, 16).into();
    fs::write(&path, format!("{}\n{record}\n", lines[0])).unwrap();

    let error = Store::open(dir.path()).err().unwrap();

    assert!(
        error
            .to_string()
            .contains("inSource suppression is never recorded"),
        "{error}"
    );
}

#[test]
fn suppression_record() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    store
        .record(&run(vec![observed("f1", "design/a", "a.go")]))
        .unwrap();
    judge_suppressed(&mut store, "f1", "named policy");

    let record = store.history("f1").unwrap().remove(0);
    let suppression = &record.suppressions[0];

    assert_eq!(suppression.spec.judgment, record.id);
    assert_eq!(suppression.spec.justification, "named policy");
    assert_eq!(
        suppression.spec.was_attributed_to,
        record.spec.was_attributed_to
    );
    assert_eq!(
        suppression.spec.generated_at_time,
        record.spec.generated_at_time
    );
}

#[test]
fn to_json_shows_a_judgment_in_camel_case_with_its_id_label_and_suppressions() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    store
        .record(&run(vec![observed("f1", "design/a", "a.go")]))
        .unwrap();
    judge_suppressed(&mut store, "f1", "named policy");
    let record = store.history("f1").unwrap().remove(0);

    let json = record.to_json();

    assert_eq!(json["ruleName"], "design/a");
    assert_eq!(json["judgment"], "fail");
    assert_eq!(json["wasAttributedTo"]["id"], "claude");
    assert_eq!(json["id"], record.id.as_str());
    assert_eq!(json["label"], "separate");
    assert_eq!(json["suppressions"][0]["kind"], "external");
    assert_eq!(json["suppressions"][0]["status"], "accepted");
    assert_eq!(json["suppressions"][0]["justification"], "named policy");
    assert!(json.get("rule_name").is_none());
}

#[test]
fn the_records_of_the_log_have_schemas() {
    let kinds: Vec<_> = lighthouse_store::descriptors()
        .iter()
        .map(|d| d.kind)
        .collect();
    assert_eq!(kinds, ["Judgment", "Suppression", "Revision"]);
}

#[test]
fn a_judgment_spec_is_what_a_recorded_judgment_shows() {
    let (_dir, mut store) = store_with(&[observed("f1", "design/a", "a.go")]);
    let record = store
        .resolve(&review("f1", Judgment::Pass), stamp("sem1"))
        .unwrap()
        .record;

    let spec: lighthouse_store::JudgmentSpec = serde_json::from_value(record.to_json()).unwrap();

    assert_eq!(spec.rule, "design/a");
    assert_eq!(spec.judgment, Judgment::Pass);
    assert_eq!(spec.meaning_version.as_deref(), Some("sem1"));
    assert_eq!(spec.generated_at_time, record.spec.generated_at_time);
}

#[test]
fn a_branch_switch_shows_only_the_judgments_of_the_log_that_is_there() {
    let findings = [
        observed("f1", "design/a", "a.go"),
        observed("f2", "design/a", "b.go"),
    ];
    let main = clone_with(&findings, &[("f1", Judgment::Pass)]);
    let feature = clone_with(&findings, &[("f2", Judgment::NotApplicable)]);

    // One working tree, one cache, the log of one branch and then of the other.
    let tree = tempfile::tempdir().unwrap();
    fs::create_dir_all(tree.path().join(".lighthouse")).unwrap();
    let log = Store::log_path_in(tree.path());
    fs::write(&log, log_of(main.path())).unwrap();
    {
        let mut store = Store::open(tree.path()).unwrap();
        store.record(&run(findings.to_vec())).unwrap();
        assert_eq!(standing_of(&store, "f1"), Some(Standing::Suppressed));
        assert_eq!(standing_of(&store, "f2"), None);
    }

    fs::write(&log, log_of(feature.path())).unwrap();
    let store = Store::open(tree.path()).unwrap();
    assert_eq!(standing_of(&store, "f1"), None, "main's judgment is gone");
    assert_eq!(standing_of(&store, "f2"), Some(Standing::Suppressed));
    assert!(store.history("f1").unwrap().is_empty());
    assert_eq!(
        log_of(tree.path()),
        log_of(feature.path()),
        "opening wrote nothing to the log"
    );
}

#[test]
fn a_removed_log_line_stays_removed() {
    let dir = clone_with(
        &[observed("f1", "design/a", "a.go")],
        &[("f1", Judgment::Pass), ("f1", Judgment::Fail)],
    );
    let log = log_of(dir.path());
    assert_eq!(log.lines().count(), 2);
    let kept: String = log.lines().take(1).map(|l| format!("{l}\n")).collect();
    fs::write(Store::log_path_in(dir.path()), &kept).unwrap();

    let store = Store::open(dir.path()).unwrap();
    assert_eq!(store.history("f1").unwrap().len(), 1);
    drop(store);
    assert_eq!(log_of(dir.path()), kept, "and the log was not written back");
    assert_eq!(
        Store::open(dir.path())
            .unwrap()
            .history("f1")
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn concurrent_opens_and_resolves_write_each_line_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut seed = Store::open(dir.path()).unwrap();
    seed.record(&run(vec![observed("f1", "design/a", "a.go")]))
        .unwrap();
    drop(seed);
    let root = dir.path().to_owned();
    let workers: Vec<_> = (0..4)
        .map(|n| {
            let root = root.clone();
            std::thread::spawn(move || {
                for round in 0..5 {
                    let mut store = Store::open(&root).unwrap();
                    if round % 2 == 0 {
                        let mut input = review("f1", Judgment::Fail);
                        input.reason = Some(format!("worker {n} round {round}"));
                        store.resolve(&input, stamp("sem1")).unwrap();
                    }
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap();
    }

    let log = log_of(dir.path());
    let lines: Vec<&str> = log.lines().collect();
    let distinct: std::collections::BTreeSet<&str> = lines.iter().copied().collect();
    assert_eq!(lines.len(), 12, "four workers, three resolves each");
    assert_eq!(distinct.len(), lines.len(), "no duplicate line");
    assert_eq!(
        Store::open(dir.path())
            .unwrap()
            .history("f1")
            .unwrap()
            .len(),
        12
    );
}

#[test]
fn a_judgment_and_its_suppression_are_one_write_to_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    store
        .record(&run(vec![observed("f1", "design/a", "a.go")]))
        .unwrap();
    judge_suppressed(&mut store, "f1", "named policy");
    let log = log_of(dir.path());
    let kinds: Vec<String> = log
        .lines()
        .map(|l| {
            serde_json::from_str::<serde_json::Value>(l).unwrap()["kind"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(kinds, ["Judgment", "Suppression"]);
    assert!(log.ends_with('\n'));
}

#[test]
fn a_last_line_an_interrupted_write_cut_short_is_skipped_with_a_notice() {
    let dir = clone_with(
        &[observed("f1", "design/a", "a.go")],
        &[("f1", Judgment::Pass)],
    );
    let path = Store::log_path_in(dir.path());
    let log = log_of(dir.path());
    fs::write(&path, format!("{log}{{\"apiVersion\":\"lighthouse/v1al")).unwrap();

    let store = Store::open(dir.path()).unwrap();

    assert_eq!(store.history("f1").unwrap().len(), 1);
    let skipped = lighthouse_store::take_skipped();
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert!(skipped[0].contains("line 2 is cut short"));
    drop(store);

    // The next judgment cuts the torn line off instead of gluing to it.
    let mut store = Store::open(dir.path()).unwrap();
    judge(&mut store, "f1", Judgment::Fail);
    drop(store);
    lighthouse_store::take_skipped();
    let healed = Store::open(dir.path()).unwrap();
    assert!(lighthouse_store::take_skipped().is_empty());
    assert_eq!(healed.history("f1").unwrap().len(), 2);

    // A bad line anywhere else is still an error.
    fs::write(&path, format!("garbage\n{log}")).unwrap();
    let error = Store::open(dir.path()).err().unwrap();
    assert!(matches!(error, Error::Log { line: 1, .. }), "{error}");
}

#[test]
fn a_suppression_without_its_judgment_is_ignored_with_a_notice() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    store
        .record(&run(vec![
            observed("f1", "design/a", "a.go"),
            observed("f2", "design/a", "b.go"),
        ]))
        .unwrap();
    judge_suppressed(&mut store, "f1", "named policy");
    judge(&mut store, "f2", Judgment::Fail);
    drop(store);
    let log = log_of(dir.path());
    let mut lines: Vec<&str> = log.lines().collect();
    let suppression = lines.remove(1).to_owned();
    let path = Store::log_path_in(dir.path());

    // Its judgment is missing.
    fs::write(&path, format!("{}\n{suppression}\n", lines[1])).unwrap();
    let store = Store::open(dir.path()).unwrap();
    let skipped = lighthouse_store::take_skipped();
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert_eq!(standing_of(&store, "f1"), None);
    assert_eq!(standing_of(&store, "f2"), Some(Standing::Judged));
    drop(store);
    let without: String = lines.iter().map(|l| format!("{l}\n")).collect();

    // Its judgment is another finding's.
    let mut record: serde_json::Value = serde_json::from_str(&suppression).unwrap();
    record["spec"]["judgment"] =
        serde_json::from_str::<serde_json::Value>(lines[1]).unwrap()["metadata"]["name"].clone();
    let canonical = serde_json::to_string(&record["spec"]).unwrap();
    record["metadata"]["name"] = lighthouse_protocol::hash::short(&canonical, 16).into();
    fs::write(&path, format!("{without}{record}\n")).unwrap();
    // What the reads above left behind.
    lighthouse_store::take_skipped();
    let store = Store::open(dir.path()).unwrap();
    let skipped = lighthouse_store::take_skipped();
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert_eq!(standing_of(&store, "f1"), Some(Standing::Judged));
}

#[test]
fn the_bytes_and_ids_of_records_are_what_they_always_were() {
    let judgment = JudgmentSpec {
        fingerprint: "f1".to_owned(),
        rule: "design/a".to_owned(),
        rule_uid: None,
        meaning_version: None,
        check_revision: None,
        model_version: None,
        rule_hash: None,
        catalog_version: None,
        lighthouse_version: None,
        judgment: Judgment::Fail,
        reason: None,
        was_attributed_to: Attribution {
            kind: AgentKind::Person,
            id: Some("ada".to_owned()),
            role: None,
        },
        generated_at_time: "2026-01-02T03:04:05.678Z".to_owned(),
        language: None,
        scope: None,
        evidence_digest: None,
        snapshot: serde_json::json!({ "evidence": { "n": 1 } }),
        commit: None,
    };
    let suppression = SuppressionSpec {
        judgment: "63f3651ff8c421c61db79ac6378f561c".to_owned(),
        fingerprint: "f1".to_owned(),
        kind: SuppressionKind::External,
        status: SuppressionStatus::Accepted,
        justification: "why".to_owned(),
        was_attributed_to: judgment.was_attributed_to.clone(),
        generated_at_time: judgment.generated_at_time.clone(),
    };

    let bytes = canonical(&serde_json::to_value(&judgment).unwrap());
    assert_eq!(
        bytes,
        r#"{"fingerprint":"f1","generatedAtTime":"2026-01-02T03:04:05.678Z","judgment":"fail","ruleName":"design/a","snapshot":{"evidence":{"n":1}},"wasAttributedTo":{"id":"ada","type":"Person"}}"#
    );
    assert_eq!(hash::short(&bytes, 16), "63f3651ff8c421c61db79ac6378f561c");
    let bytes = canonical(&serde_json::to_value(&suppression).unwrap());
    assert_eq!(
        bytes,
        r#"{"fingerprint":"f1","generatedAtTime":"2026-01-02T03:04:05.678Z","judgment":"63f3651ff8c421c61db79ac6378f561c","justification":"why","kind":"external","status":"accepted","wasAttributedTo":{"id":"ada","type":"Person"}}"#
    );
    assert_eq!(hash::short(&bytes, 16), "f06527fd28800ace6272ef667dab1619");
}

#[test]
fn reading_the_log_attaches_a_suppression_to_the_judgment_it_goes_with() {
    let dir = clone_with(&[observed("f1", "design/a", "a.go")], &[]);
    let mut store = Store::open(dir.path()).unwrap();
    judge_suppressed(&mut store, "f1", "named policy");
    drop(store);

    let records = Records::read(dir.path()).unwrap();

    assert_eq!(records.judgments.len(), 1);
    let judgment = &records.judgments[0];
    assert_eq!(judgment.suppressions.len(), 1);
    assert_eq!(judgment.suppressions[0].spec.judgment, judgment.id);
    assert_eq!(judgment.label(), Label::Separate);
}

#[test]
fn an_open_store_follows_the_log_as_it_changes() {
    let findings = [observed("f1", "design/a", "a.go")];
    let judged = clone_with(&findings, &[("f1", Judgment::Pass)]);
    let tree = tempfile::tempdir().unwrap();
    let mut store = Store::open(tree.path()).unwrap();
    store.record(&run(findings.to_vec())).unwrap();
    assert_eq!(standing_of(&store, "f1"), None);

    fs::write(Store::log_path_in(tree.path()), log_of(judged.path())).unwrap();
    assert_eq!(standing_of(&store, "f1"), Some(Standing::Suppressed));

    fs::write(Store::log_path_in(tree.path()), "").unwrap();
    assert_eq!(standing_of(&store, "f1"), None, "the judgment left the log");
}

#[test]
fn retire_suppressions() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    store
        .record(&run(vec![
            observed("f1", "design/a", "a.go"),
            observed("f2", "design/a", "b.go"),
        ]))
        .unwrap();
    judge_suppressed(&mut store, "f1", "named policy");
    judge_suppressed(&mut store, "f2", "another");
    assert_eq!(log_of(dir.path()).lines().count(), 4);

    let gone = std::collections::BTreeSet::from(["f1".to_owned()]);
    let dropped = store.retire_suppressions(&gone).unwrap();

    assert_eq!(dropped, 1);
    assert_eq!(
        log_of(dir.path()).lines().count(),
        3,
        "only f1's suppression"
    );
    assert_eq!(standing_of(&store, "f1"), Some(Standing::Judged));
    assert_eq!(standing_of(&store, "f2"), Some(Standing::Suppressed));
    assert_eq!(store.history("f1").unwrap().len(), 1, "the judgment stays");
    drop(store);
    let reopened = Store::open(dir.path()).unwrap();
    assert_eq!(standing_of(&reopened, "f1"), Some(Standing::Judged));
    assert_eq!(store_none(&reopened), 0);
}

fn store_none(store: &Store) -> usize {
    store
        .history("f1")
        .unwrap()
        .iter()
        .map(|e| e.suppressions.len())
        .sum()
}

#[test]
fn an_open_store_shows_the_judgment_another_one_made() {
    let findings = [observed("f1", "design/a", "a.go")];
    let dir = clone_with(&findings, &[]);
    let mut judging = Store::open(dir.path()).unwrap();
    let listing = Store::open(dir.path()).unwrap();
    judge_suppressed(&mut judging, "f1", "named policy");
    assert_eq!(standing_of(&listing, "f1"), Some(Standing::Suppressed));
    assert_eq!(
        fingerprints(&listing, &status(StatusFilter::Suppressed)),
        ["f1"]
    );
    assert_eq!(listing.history("f1").unwrap().len(), 1);
    assert_eq!(
        standing_for(&listing, &findings[0]),
        Some(Standing::Suppressed)
    );
}

#[test]
fn an_open_store_shows_a_line_the_log_got_from_elsewhere() {
    let findings = [observed("f1", "design/a", "a.go")];
    let other = clone_with(&findings, &[("f1", Judgment::Pass)]);
    let dir = clone_with(&findings, &[]);
    let listing = Store::open(dir.path()).unwrap();
    fs::write(Store::log_path_in(dir.path()), log_of(other.path())).unwrap();
    assert_eq!(standing_of(&listing, "f1"), Some(Standing::Suppressed));
}

#[test]
fn a_store_holds_of_its_own_judgments_what_a_new_one_reads() {
    let findings = [
        observed("f1", "design/a", "a.go"),
        observed("f2", "design/a", "b.go"),
    ];
    let dir = clone_with(&findings, &[]);
    let mut judging = Store::open(dir.path()).unwrap();
    judge(&mut judging, "f2", Judgment::Pass);
    judge_suppressed(&mut judging, "f1", "named policy");
    judge(&mut judging, "f2", Judgment::Fail);
    let read = Store::open(dir.path()).unwrap();
    for fingerprint in ["f1", "f2"] {
        assert_eq!(
            judging.history(fingerprint).unwrap(),
            read.history(fingerprint).unwrap()
        );
        assert_eq!(
            standing_of(&judging, fingerprint),
            standing_of(&read, fingerprint)
        );
    }
}

#[test]
fn a_line_that_lands_while_a_store_judges_is_not_lost_to_it() {
    let findings = [
        observed("f1", "design/a", "a.go"),
        observed("f2", "design/a", "b.go"),
    ];
    let other = clone_with(&findings, &[("f2", Judgment::Pass)]);
    let dir = clone_with(&findings, &[]);
    let mut judging = Store::open(dir.path()).unwrap();
    let pulled = log_of(other.path());
    judging
        .resolve(&review("f1", Judgment::Pass), |finding| {
            // What a `git pull` does: it takes no lock of the store.
            fs::write(Store::log_path_in(dir.path()), &pulled).unwrap();
            stamp("sem1")(finding)
        })
        .unwrap();
    assert_eq!(judging.history("f2").unwrap().len(), 1);
}

#[test]
fn prune_keeps_a_finding_another_store_judged_meanwhile() {
    let findings = [observed("f1", "design/a", "a.go")];
    let dir = clone_with(&findings, &[]);
    let mut judging = Store::open(dir.path()).unwrap();
    let mut pruning = Store::open(dir.path()).unwrap();
    pruning.record(&run(Vec::new())).unwrap();
    judge(&mut judging, "f1", Judgment::Pass);
    assert_eq!(pruning.prune(None).unwrap(), 0);
    assert_eq!(pruning.history("f1").unwrap().len(), 1);
}

#[test]
fn take_skipped() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join(".lighthouse")).unwrap();
    fs::write(Store::log_path_in(dir.path()), "{\"apiVersion\":").unwrap();
    let store = Store::open(dir.path()).unwrap();
    store.history("0123456789").unwrap_err();
    Records::read(dir.path()).unwrap();
    assert_eq!(lighthouse_store::take_skipped().len(), 1);
    assert!(lighthouse_store::take_skipped().is_empty());
}
