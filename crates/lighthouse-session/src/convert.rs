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
    review::{named, resolve},
    suppress::{Target, appeared, remember_allowed, verdict, write},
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

/// What the files accepted so far add up to: the run over the project with
/// all their directives (none before the first file), their texts, and where
/// each file's lines moved.
struct Accepted {
    outcome: Option<Outcome>,
    overlays: Overlays,
    moves: BTreeMap<String, Vec<(u32, u32)>>,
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
    named(acceptor, "convert suppressions")?;
    let root = session.root.as_path();
    let store = Store::open_existing(root)?.ok_or("no judgment log: nothing to convert")?;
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
    let mut state = Accepted {
        outcome: None,
        overlays: Overlays::new(),
        moves: BTreeMap::new(),
    };
    for (file, findings) in by_file {
        match convert_file(&engine, &mut state, &before, root, (file, &findings)) {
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
    for (file, text) in &state.overlays {
        fs::write(root.join(file), text).map_err(|e| format!("{}: {e}", file.display()))?;
    }
    let (rerun, _) = session.engine()?;
    let after = rerun.check_project(&[], &[])?;
    if let Some(new) = appeared(&before, &after, &state.moves) {
        return Err(format!(
            "the conversion made {} report at {}:{}: {} (the files converted stay written; restore them from version control)",
            new.rule_id,
            new.file.display(),
            new.span.start.line,
            new.message
        )
        .into());
    }
    remember_allowed(root, &after.suppressed)?;
    done.suppressed = -i64::try_from(converted.len()).unwrap_or(0);
    done.allowed = i64::try_from(after.suppressed.len()).unwrap_or(0)
        - i64::try_from(before.suppressed.len()).unwrap_or(0);
    (done.retired, done.reattributed) =
        leave_the_log(session, store, &converted, (acceptor, commit))?;
    Ok(done)
}

/// The suppression records of `converted` leave the log, and each decision of
/// an agent among them is recorded again as the acceptor's. How many records
/// left and how many decisions moved.
fn leave_the_log(
    session: &Session,
    mut store: Store,
    converted: &[&FindingRecord],
    (acceptor, commit): (&Attribution, Option<String>),
) -> Result<(usize, usize)> {
    let agents: Vec<&str> = converted
        .iter()
        .filter(|f| decided_by_agent(&store, f))
        .map(|f| f.fingerprint.as_str())
        .collect();
    let fingerprints: BTreeSet<String> = converted.iter().map(|f| f.fingerprint.clone()).collect();
    let retired = store.retire_suppressions(&fingerprints)?;
    drop(store);
    for fingerprint in &agents {
        resolve(
            &session.root,
            &session.user,
            &NewJudgment {
                fingerprint: (*fingerprint).to_owned(),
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
    Ok((retired, agents.len()))
}

/// One file: every directive written in one trial on top of the files
/// accepted before it, kept only if every finding is allowed and nothing else
/// changes. The count of directives, or why the file stays as it is. An
/// accepted file is written by the caller, after the last trial.
fn convert_file(
    engine: &Engine,
    state: &mut Accepted,
    first: &Outcome,
    root: &Path,
    (file, findings): (&str, &[&FindingRecord]),
) -> std::result::Result<usize, String> {
    let before = state.outcome.as_ref().unwrap_or(first);
    let mut targets = Vec::with_capacity(findings.len());
    for finding in findings {
        let why = finding.justification.as_deref().unwrap_or_default();
        targets.push(Target::build(engine, before, root, (finding, why))?);
    }
    let written = write(&targets)?;
    let mut overlays = state.overlays.clone();
    overlays.insert(file.into(), written.text);
    let after = engine
        .check_overlaid(&[], &[], &overlays)
        .map_err(|e| e.to_string())?;
    verdict((before, &after), findings, (file, &written.moves))?;
    state.outcome = Some(after);
    state.overlays = overlays;
    state.moves.insert(file.to_owned(), written.moves);
    Ok(targets.len())
}

/// Whether the judgment that hid `finding` was an agent's.
fn decided_by_agent(store: &Store, finding: &FindingRecord) -> bool {
    store
        .ruling(finding)
        .ok()
        .flatten()
        .is_some_and(|ruling| ruling.record.spec.was_attributed_to.kind == AgentKind::SoftwareAgent)
}
