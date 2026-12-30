//! What the judgments on a finding do to it now. The judgment that stands is
//! picked from the records of the judgment log, and compared with the finding
//! as the current run saw it, so a clone that holds only the log applies a
//! committed judgment the same as the machine that recorded it.

use std::collections::BTreeMap;

use lighthouse_model::{Judgment, Severity, SuppressionStatus};

use crate::{JudgmentRecord, Observed, Proposed, Route, Ruling, Standing};

/// Judgments of the log, by fingerprint.
pub(crate) struct Standings<'a>(BTreeMap<&'a str, Vec<&'a JudgmentRecord>>);

impl<'a> Standings<'a> {
    pub(crate) fn of(records: impl IntoIterator<Item = &'a JudgmentRecord>) -> Self {
        let mut found: BTreeMap<&str, Vec<&JudgmentRecord>> = BTreeMap::new();
        for record in records {
            found
                .entry(record.spec.fingerprint.as_str())
                .or_default()
                .push(record);
        }
        Self(found)
    }

    /// What the judgment that stands does to `finding`, if one does.
    ///
    /// Only the judgments that hold for the finding as it is now compete: the
    /// stronger attribution stands, a person over an agent; at equal strength
    /// the later `generatedAtTime`, then the larger id. A weaker judgment is
    /// recorded and does not stand. When every judgment has expired, the same
    /// order picks the one that is told as expired.
    pub(crate) fn ruling(&self, finding: &Observed) -> Option<Ruling> {
        let all = self.0.get(finding.fingerprint.as_str())?;
        // A subject no model could be asked about has no evidence to tell.
        let evidence = (finding.route != Route::Refused).then(|| finding.evidence_digest());
        let (expired, top) = all
            .iter()
            .map(|record| (expired(record, finding, evidence.as_deref()), *record))
            .max_by(|(a, x), (b, y)| (a.is_none(), rank(x)).cmp(&(b.is_none(), rank(y))))?;
        let accepted = top
            .suppressions
            .iter()
            .find(|s| s.spec.status == SuppressionStatus::Accepted);
        let hides = top.spec.judgment != Judgment::Fail || accepted.is_some();
        let standing = if hides && finding.authored_severity == Severity::Error {
            Standing::Unsuppressible
        } else if let Some(expired) = expired {
            expired
        } else if hides {
            Standing::Suppressed
        } else {
            Standing::Judged
        };
        let proposal = top
            .suppressions
            .iter()
            .find(|s| s.spec.status == SuppressionStatus::UnderReview)
            .filter(|_| accepted.is_none())
            .map(|s| Proposed {
                by: s.spec.was_attributed_to.clone(),
                justification: s.spec.justification.clone(),
            });
        Some(Ruling {
            standing,
            proposal,
            record: top.clone(),
            justification: accepted
                .map(|s| s.spec.justification.clone())
                .filter(|j| !j.trim().is_empty()),
        })
    }
}

/// Why `record` no longer holds for `finding`, whose evidence has the digest
/// `evidence`: the rule or the evidence is not what was judged.
fn expired(
    record: &JudgmentRecord,
    finding: &Observed,
    evidence: Option<&str>,
) -> Option<Standing> {
    let spec = &record.spec;
    if !agree(
        spec.meaning_version.as_deref(),
        finding.meaning_version.as_deref(),
    ) {
        Some(Standing::RuleChanged)
    } else if !agree(spec.evidence_digest.as_deref(), evidence) {
        Some(Standing::EvidenceChanged)
    } else {
        None
    }
}

/// How strongly a judgment stands: the stronger attribution, then the later
/// `generatedAtTime`, then the larger id.
fn rank(record: &JudgmentRecord) -> (u8, &str, &str) {
    (
        record.spec.was_attributed_to.strength(),
        &record.spec.generated_at_time,
        &record.id,
    )
}

/// Whether a recorded version or digest matches the current one; a record
/// that holds none matches anything.
fn agree(recorded: Option<&str>, current: Option<&str>) -> bool {
    match (recorded, current) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    }
}
