//! The one-time conversion of external suppressions to directives in the code.
//!
//! A project that recorded its suppressions in the judgment log before
//! directives could be written moves them to where the findings are: each
//! finding a judgment keeps out of the report, on a file that can hold a
//! directive, gets one through the same writer `review resolve --suppress`
//! uses, verified per file, all or nothing. The `Suppression` records of what
//! was converted leave the log; every judgment stays. The command is removed
//! after the run.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use lighthouse_engine::{Engine, Outcome, Overlays};
use lighthouse_model::{AgentKind, Attribution, Judgment};
use lighthouse_store::{Filter, FindingRecord, NewJudgment, Standing, StatusFilter, Store};
use schemars::JsonSchema;
use serde::Serialize;

use crate::{
    Result, Session,
    review::resolve,
    suppress::{Target, verdict, write},
};

/// What the conversion did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Conversion {
    /// The files that got their directives.
    pub converted: Vec<Converted>,
    /// The files whose suppressions stay external, and why.
    pub kept: Vec<Kept>,
    /// How many suppression records left the log.
    pub retired: usize,
    /// How many decisions of an agent the acceptor now stands behind.
    pub reattributed: usize,
    /// The change in what the store keeps out of reports (minus the findings
    /// converted) and in what directives allow.
    pub suppressed: i64,
    pub allowed: i64,
}

/// A file that got its directives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Converted {
    pub file: String,
    pub directives: usize,
}

/// A file whose suppressions were left in the log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Kept {
    pub file: String,
    pub findings: usize,
    pub reason: String,
}

/// Converts the suppressions the judgment log keeps out of the report, on
/// files that can hold a directive. A suppression decided by an agent is
/// attributed to `acceptor` from now on: the directive carries no
/// attribution, and the person who runs the conversion stands behind it. A
/// finding the project does not report now (an expired record, a missing
/// file) is left alone. Fails, with the files already written, when a new
/// finding appears after the conversion.
pub fn convert(
    session: &Session,
    acceptor: &Attribution,
    commit: Option<String>,
) -> Result<Conversion> {
    let root = session.root.as_path();
    let mut store = Store::open_existing(root)?.ok_or("no judgment log: nothing to convert")?;
    let hidden: Vec<FindingRecord> = store
        .list(&Filter {
            rule: None,
            status: StatusFilter::Suppressed,
        })?
        .into_iter()
        .filter(|f| f.standing == Some(Standing::Suppressed) && f.justification.is_some())
        .collect();
    let (engine, _) = session.engine()?;
    let before = engine.check_project(&[], &[])?;
    let mut by_file: BTreeMap<&str, Vec<&FindingRecord>> = BTreeMap::new();
    for finding in &hidden {
        let reported = before
            .diagnostics
            .iter()
            .any(|d| d.fingerprint.as_str() == finding.fingerprint);
        if reported {
            by_file
                .entry(finding.path.as_str())
                .or_default()
                .push(finding);
        }
    }
    let mut done = Conversion::default();
    let mut converted: Vec<&FindingRecord> = Vec::new();
    for (file, findings) in by_file {
        match convert_file(&engine, &before, root, (file, &findings)) {
            Ok(directives) => {
                done.converted.push(Converted {
                    file: file.to_owned(),
                    directives,
                });
                converted.extend(findings);
            }
            Err(reason) => done.kept.push(Kept {
                file: file.to_owned(),
                findings: findings.len(),
                reason,
            }),
        }
    }
    let (rerun, _) = session.engine()?;
    let after = rerun.check_project(&[], &[])?;
    if let Some(new) = after.diagnostics.iter().find(|a| {
        !before
            .diagnostics
            .iter()
            .any(|b| b.fingerprint == a.fingerprint)
    }) {
        return Err(format!(
            "the conversion made {} report at {}:{}: {} (the files converted stay written; restore them from version control)",
            new.rule_id,
            new.file.display(),
            new.span.start.line,
            new.message
        )
        .into());
    }
    done.suppressed = -i64::try_from(converted.len()).unwrap_or(0);
    done.allowed = i64::try_from(after.suppressed.len()).unwrap_or(0)
        - i64::try_from(before.suppressed.len()).unwrap_or(0);
    let agents: Vec<String> = converted
        .iter()
        .filter(|f| decided_by_agent(&store, f))
        .map(|f| f.fingerprint.clone())
        .collect();
    let fingerprints: BTreeSet<String> = converted.iter().map(|f| f.fingerprint.clone()).collect();
    done.retired = store.retire_suppressions(&fingerprints)?;
    drop(store);
    for fingerprint in &agents {
        resolve(
            root,
            &NewJudgment {
                fingerprint: fingerprint.clone(),
                judgment: Judgment::Fail,
                reason: Some("converted to a directive in the code".to_owned()),
                suppress: None,
                proposed: false,
                attribution: acceptor.clone(),
                commit: commit.clone(),
                expect_seen: None,
                lighthouse_version: env!("CARGO_PKG_VERSION").to_owned(),
            },
        )?;
    }
    done.reattributed = agents.len();
    Ok(done)
}

/// One file: every directive written in one trial, kept only if every finding
/// is allowed and nothing else changes. The count of directives, or why the
/// file stays as it is.
fn convert_file(
    engine: &Engine,
    before: &Outcome,
    root: &Path,
    (file, findings): (&str, &[&FindingRecord]),
) -> std::result::Result<usize, String> {
    let mut targets = Vec::with_capacity(findings.len());
    for finding in findings {
        let why = finding.justification.as_deref().unwrap_or_default();
        targets.push(Target::build(engine, before, root, (finding, why))?);
    }
    let written = write(&targets)?;
    let overlays = Overlays::from([(file.into(), written.text.clone())]);
    let after = engine
        .check_overlaid(&[], &[], &overlays)
        .map_err(|e| e.to_string())?;
    verdict((before, &after), findings, (file, &written.moves))?;
    fs::write(root.join(file), &written.text).map_err(|e| format!("{file}: {e}"))?;
    Ok(targets.len())
}

/// Whether the judgment that hid `finding` was an agent's.
fn decided_by_agent(store: &Store, finding: &FindingRecord) -> bool {
    store
        .history(&finding.fingerprint)
        .ok()
        .and_then(|mut events| events.pop())
        .is_some_and(|event| event.spec.was_attributed_to.kind == AgentKind::SoftwareAgent)
}
