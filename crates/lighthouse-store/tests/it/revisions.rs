use std::{fs, path::Path, sync::mpsc, thread, time::Duration};

use crate::support::*;

use lighthouse_model::{AgentKind, Attribution, Judgment};
use lighthouse_protocol::{canonical, hash};
use lighthouse_store::{Records, RevisionSpec, Store};
use serde_json::json;

fn revision(rule: &str, model: Option<&str>) -> RevisionSpec {
    RevisionSpec {
        rule: rule.to_owned(),
        parent: None,
        meaning_version: Some("m1".to_owned()),
        check_revision: Some("c1".to_owned()),
        evaluation: json!({ "precision": 0.95, "n": 40 }),
        approval: Attribution::new(AgentKind::Person, Some("kim".to_owned())),
        model: model.map(str::to_owned),
        generated_at_time: "2026-10-11T00:00:00Z".to_owned(),
    }
}

fn append(root: &Path, spec: RevisionSpec) -> String {
    Store::open(root).unwrap().append_revision(spec).unwrap()
}

#[test]
fn a_project_without_a_log_has_no_revisions() {
    let dir = tempfile::tempdir().unwrap();
    let records = Records::read(dir.path()).unwrap();
    assert!(records.revisions.is_empty() && records.attached().is_empty());
}

#[test]
fn the_latest_revision_of_a_rule_decides_the_model_it_is_bound_to() {
    let dir = tempfile::tempdir().unwrap();
    append(dir.path(), revision("uid-a", Some("local/learned@1")));
    append(dir.path(), revision("uid-b", Some("openai/gpt")));
    append(dir.path(), revision("uid-a", Some("local/learned@2")));
    let attached = Records::read(dir.path()).unwrap().attached();
    assert_eq!(attached["uid-a"], "local/learned@2");
    assert_eq!(attached["uid-b"], "openai/gpt");

    append(dir.path(), revision("uid-a", None));
    let attached = Records::read(dir.path()).unwrap().attached();
    assert!(!attached.contains_key("uid-a"));
}

#[test]
fn a_revision_is_read_back_whole_and_the_store_still_opens_over_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let id = append(dir.path(), revision("uid-a", Some("openai/gpt")));
    let records = Records::read(dir.path()).unwrap();
    assert_eq!(records.revisions.len(), 1);
    assert_eq!(records.revisions[0].id, id);
    assert_eq!(
        records.revisions[0].spec,
        revision("uid-a", Some("openai/gpt"))
    );
    assert!(Store::open(dir.path()).is_ok());
}

#[test]
fn the_latest_revision_of_a_rule_is_the_last_one_logged_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let first = append(dir.path(), revision("uid-a", Some("local/learned@1")));
    let other = append(dir.path(), revision("uid-b", None));
    let records = Records::read(dir.path()).unwrap();
    assert_eq!(records.latest("uid-a").unwrap().id, first);
    assert_eq!(records.latest("uid-b").unwrap().id, other);
    assert!(records.latest("uid-c").is_none());

    let next = append(dir.path(), revision("uid-a", None));
    let records = Records::read(dir.path()).unwrap();
    assert_eq!(records.latest("uid-a").unwrap().id, next);
    assert_eq!(records.latest("uid-a").unwrap().spec.parent, Some(first));
}

#[test]
fn a_revision_waits_for_the_write_lock_of_the_store() {
    let (dir, mut judging) = store_with(&[observed("f1", "design/a", "a.go")]);
    let (started, starting) = mpsc::channel();
    let (appended, landed) = mpsc::channel();
    let mut other = Store::open(dir.path()).unwrap();
    let mut writer = None;
    judging
        .resolve(&review("f1", Judgment::Pass), |finding| {
            // The judging store holds the lock while it asks for versions.
            writer = Some(thread::spawn(move || {
                started.send(()).unwrap();
                other.append_revision(revision("uid-a", None)).unwrap();
                appended.send(()).unwrap();
            }));
            // The wait below says something only once the writer runs.
            starting.recv().unwrap();
            assert!(
                landed.recv_timeout(Duration::from_millis(300)).is_err(),
                "a revision was appended under another writer's lock"
            );
            stamp("sem1")(finding)
        })
        .unwrap();
    writer.unwrap().join().unwrap();
    assert_eq!(Records::read(dir.path()).unwrap().revisions.len(), 1);
}

#[test]
fn a_revision_written_with_a_change_is_still_read_under_its_id() {
    let dir = tempfile::tempdir().unwrap();
    let spec = serde_json::json!({
        "rule": "uid-a",
        "change": "minor",
        "approval": {"type": "Person", "id": "ana"},
        "model": "openai/gpt",
        "generatedAtTime": "2026-01-01T00:00:00.000Z",
    });
    let id = hash::short_digest(&spec, 16);
    let line = serde_json::json!({
        "apiVersion": "lighthouse/v1alpha1",
        "kind": "Revision",
        "metadata": {"name": id},
        "spec": spec,
    });
    fs::create_dir_all(dir.path().join(".lighthouse")).unwrap();
    fs::write(
        Store::log_path_in(dir.path()),
        format!("{}\n", canonical(&line)),
    )
    .unwrap();

    let records = Records::read(dir.path()).unwrap();

    assert_eq!(records.latest("uid-a").unwrap().id, id);
    assert_eq!(records.attached()["uid-a"], "openai/gpt");
}
