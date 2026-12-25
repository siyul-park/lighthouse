//! Findings, runs and judgments for the store tests.

use std::thread;
use tempfile::TempDir;

use lighthouse_model::{AgentKind, Attribution, Judgment, Severity};
use lighthouse_store::{
    Filter, NewJudgment, Observed, Route, Run, Standing, StatusFilter, Store, Unchecked, Versions,
};
use serde_json::json;

pub fn observed(fingerprint: &str, rule: &str, path: &str) -> Observed {
    Observed {
        fingerprint: fingerprint.to_owned(),
        rule: rule.to_owned(),
        rule_uid: None,
        severity: Severity::Info,
        authored_severity: Severity::Info,
        path: path.to_owned(),
        locator: json!({ "span": { "start": { "line": 1 } } }),
        symbol: Some(format!("m::{fingerprint}#function")),
        message: format!("message of {fingerprint}"),
        evidence: json!({ "fan_out": 14 }),
        attributes: json!({ "language": "go", "callers": 2 }),
        params: json!({ "max": 3 }),
        meaning_version: Some("sem1".to_owned()),
        check_revision: None,
        model_version: None,
        rule_hash: Some("full1".to_owned()),
        suppression: None,
        route: Route::Check,
    }
}

pub fn run(observed: Vec<Observed>) -> Run {
    Run {
        observed,
        reported: vec![String::new()],
        ran: vec!["design/a".to_owned(), "design/b".to_owned()],
        active: vec!["design/a".to_owned(), "design/b".to_owned()],
        unjudged: Vec::new(),
        unchecked: Unchecked::Nothing,
        commit: Some("abc123".to_owned()),
        dirty: true,
        catalog_version: Some("cat1".to_owned()),
        lighthouse_version: "0.1.0".to_owned(),
    }
}

pub fn review(fingerprint: &str, judgment: Judgment) -> NewJudgment {
    NewJudgment {
        fingerprint: fingerprint.to_owned(),
        judgment,
        reason: None,
        suppress: None,
        proposed: false,
        attribution: Attribution::new(AgentKind::SoftwareAgent, Some("claude".to_owned())),
        commit: Some("def456".to_owned()),
        expect_seen: None,
        lighthouse_version: "0.1.0".to_owned(),
    }
}

pub fn stamp(version: &str) -> impl Fn(&lighthouse_store::FindingRecord) -> Versions + '_ {
    move |_| Versions {
        rule_uid: None,
        meaning_version: Some(version.to_owned()),
        check_revision: Some("chk1".to_owned()),
        rule_hash: Some("full1".to_owned()),
        catalog_version: Some("cat1".to_owned()),
        scope: Some("symbol".to_owned()),
    }
}

/// Records a judgment stamped with the meaning version `sem1`. The latest
/// judgment is the one with the latest millisecond, so each waits for the
/// next one.
pub fn judge(store: &mut Store, fingerprint: &str, judgment: Judgment) {
    store
        .resolve(&review(fingerprint, judgment), stamp("sem1"))
        .unwrap();
    thread::sleep(std::time::Duration::from_millis(2));
}

/// Records a `fail` that is left in place on purpose.
pub fn judge_suppressed(store: &mut Store, fingerprint: &str, justification: &str) {
    let mut input = review(fingerprint, Judgment::Fail);
    input.suppress = Some(justification.to_owned());
    store.resolve(&input, stamp("sem1")).unwrap();
    thread::sleep(std::time::Duration::from_millis(2));
}

/// A store that has recorded `findings`, in a project of its own, where the
/// judgment log is.
pub fn store_with(findings: &[Observed]) -> (TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    store.record(&run(findings.to_vec())).unwrap();
    (dir, store)
}

pub fn standing_of(store: &Store, fingerprint: &str) -> Option<Standing> {
    store.finding(fingerprint).unwrap().standing
}

/// What the judgments do to a finding as a run sees it, whether or not the
/// store has recorded the finding.
pub fn standing_for(store: &Store, finding: &Observed) -> Option<Standing> {
    store
        .standings_for(std::slice::from_ref(finding))
        .unwrap()
        .get(&finding.fingerprint)
        .map(|r| r.standing)
}

/// The text of the judgment log of the project at `dir`; empty if it has none.
pub fn log_of(dir: &std::path::Path) -> String {
    std::fs::read_to_string(Store::log_path_in(dir)).unwrap_or_default()
}

pub fn all() -> Filter {
    Filter {
        rule: None,
        status: StatusFilter::All,
    }
}

pub fn status(status: StatusFilter) -> Filter {
    Filter { rule: None, status }
}

pub fn fingerprints(store: &Store, filter: &Filter) -> Vec<String> {
    store
        .list(filter)
        .unwrap()
        .into_iter()
        .map(|f| f.observed.fingerprint)
        .collect()
}
