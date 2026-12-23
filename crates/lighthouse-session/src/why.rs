//! Why a remembered finding is as it is: the layers its severity went
//! through, the judgment that hides it or not, and what the project decided
//! about the same rule before. `review show --detail full` gives it.

use std::path::Path;

use lighthouse_model::{Attribution, Fingerprint, Judgment, RunScope, SuppressionStatus};
use lighthouse_spec::{Stage, Step};
use lighthouse_store::{Filter, FindingRecord, Standing, StatusFilter, Store};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

use crate::{Result, Session, findings};

/// Precedents listed with their reasons.
const RECENT: usize = 3;

/// The judgment that stands on a finding, and what it does to the finding now.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Hiding {
    pub judgment: Judgment,
    pub by: Attribution,
    pub at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The justification of the suppression: of the directive that allows the
    /// finding, else of the `external` one that goes with a `fail`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suppression: Option<String>,
    /// Told when that suppression is not `accepted`: a proposed one hides
    /// nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suppression_status: Option<SuppressionStatus>,
    pub standing: Standing,
    /// Why the judgment hides the finding or does not.
    pub note: String,
}

/// The judgments on the other findings of the same rule.
#[derive(Debug, Clone, Default, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Precedents {
    pub pass: usize,
    pub fail: usize,
    pub not_applicable: usize,
    /// Findings a directive in the code allows.
    pub allowed: usize,
    /// The most recent that gave a reason, newest first.
    pub recent: Vec<Precedent>,
}

/// A judgment on another finding of the rule.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Precedent {
    /// The first characters of the finding's fingerprint.
    pub fingerprint: String,
    pub path: String,
    pub judgment: Judgment,
    pub reason: String,
    pub at: String,
}

/// How the severity of `finding` was reached: the rule's own, then each
/// layer of the project that set the level of the rule where the finding is
/// (a rule judged over the project is resolved at no path, as the engine
/// does), the last being the effective one. Without a session only the rule's own
/// is known.
pub(crate) fn precedence(session: Option<&Session>, finding: &FindingRecord) -> Result<Vec<Step>> {
    let authored = Step {
        stage: Stage::Authored,
        source: finding.rule.clone(),
        matched: None,
        level: Some(finding.authored_severity).into(),
    };
    let Some(session) = session else {
        return Ok(vec![authored]);
    };
    let judged_over_project = session
        .catalog
        .rule(&finding.rule)
        .is_some_and(|d| d.scope.subject.run_scope() == RunScope::Project);
    let (path, language) = if judged_over_project {
        (Path::new(""), "")
    } else {
        let language = finding.attributes.get("language").and_then(Value::as_str);
        (Path::new(&finding.path), language.unwrap_or_default())
    };
    let rules = session
        .config
        .resolve(path, language, session.catalog.projects())?;
    let steps = rules
        .get(&finding.rule)
        .map(|rule| rule.precedence.0.clone())
        .unwrap_or_default();
    Ok(std::iter::once(authored).chain(steps).collect())
}

/// What the judgment that stands on `finding` does to it; nothing when it was
/// never judged.
pub(crate) fn hiding(store: &Store, finding: &FindingRecord) -> Result<Vec<Hiding>> {
    let Some(standing) = finding.standing else {
        return Ok(Vec::new());
    };
    let Some(ruling) = store.ruling(finding)? else {
        return Ok(Vec::new());
    };
    let spec = ruling.record.spec;
    // A directive hides the finding whatever the log says, so it is the
    // suppression told.
    let logged = ruling.record.suppressions.first().map(|s| &s.spec);
    let (suppression, status) = match &finding.allowance {
        Some(allowance) => (Some(&allowance.justification), None),
        None => (
            logged.map(|s| &s.justification),
            logged
                .map(|s| s.status)
                .filter(|status| *status != SuppressionStatus::Accepted),
        ),
    };
    Ok(vec![Hiding {
        judgment: spec.judgment,
        note: note(standing, spec.judgment, status),
        by: spec.was_attributed_to,
        at: spec.generated_at_time,
        reason: spec.reason,
        suppression: suppression.cloned(),
        suppression_status: status,
        standing,
    }])
}

/// The judgments on the other findings of `finding`'s rule.
pub(crate) fn precedents(store: &Store, finding: &FindingRecord) -> Result<Precedents> {
    let others = store.list(&Filter {
        rule: Some(finding.rule.clone()),
        status: StatusFilter::All,
    })?;
    let mut out = Precedents::default();
    let mut recent = Vec::new();
    for other in others
        .into_iter()
        .filter(|other| other.fingerprint != finding.fingerprint)
    {
        if other.allowance.is_some() {
            out.allowed += 1;
        }
        if other.judgment.is_none() {
            continue;
        }
        let Some(spec) = store.ruling(&other)?.map(|ruling| ruling.record.spec) else {
            continue;
        };
        match spec.judgment {
            Judgment::Pass => out.pass += 1,
            Judgment::Fail => out.fail += 1,
            Judgment::NotApplicable => out.not_applicable += 1,
        }
        if let Some(reason) = spec.reason {
            recent.push(Precedent {
                fingerprint: Fingerprint::prefix(&other.fingerprint).to_owned(),
                path: other.path.clone(),
                judgment: spec.judgment,
                reason,
                at: spec.generated_at_time,
            });
        }
    }
    recent.sort_by(|a, b| b.at.cmp(&a.at));
    recent.truncate(RECENT);
    out.recent = recent;
    Ok(out)
}

/// Why a judgment with this `standing` hides the finding or does not.
fn note(standing: Standing, judgment: Judgment, status: Option<SuppressionStatus>) -> String {
    match standing {
        Standing::Judged if status == Some(SuppressionStatus::UnderReview) => {
            "reported: the suppression is proposed, awaiting review".to_owned()
        }
        Standing::Suppressed => {
            "hidden: the judgment stands while its rule and evidence stay as they are".to_owned()
        }
        Standing::Allowed => {
            "hidden: a directive in the code allows it, whatever the judgment says".to_owned()
        }
        Standing::Judged => "reported: a `fail` hides nothing without a suppression".to_owned(),
        other => findings::note(other, judgment).unwrap_or_default(),
    }
}
