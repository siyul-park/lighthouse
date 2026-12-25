//! Reading the rows of the store into findings, with the judgments of the log
//! on them, and writing the judgment that reviewing one records.

use std::collections::BTreeSet;

use lighthouse_model::{Fingerprint, Judgment, Role, Severity, Suppression, SuppressionStatus};
use rusqlite::{Connection, OptionalExtension, Row, params, types::Type};
use serde_json::{Value, json};

use crate::{
    Error, FindingRecord, JudgmentRecord, JudgmentSpec, NewJudgment, Observed, Records, Route,
    Standing, Status, Versions, standings::Standings,
};

use super::{MAX_CANDIDATES, SNAPSHOT_VERSION};

/// The columns of a finding with its last sighting, and the tables they come from.
pub(super) const FINDING_COLUMNS: &str = "f.*, s.last_seen, s.last_commit, s.last_dirty, \
     a.kind AS allow_kind, a.file AS allow_file, a.line AS allow_line, \
     a.justification AS allow_justification \
     FROM findings f JOIN sightings s ON s.fingerprint = f.fingerprint \
     LEFT JOIN suppressions a ON a.fingerprint = f.fingerprint";

/// The full fingerprint that `prefix` names, among findings and judgments: a
/// whole fingerprint, or a unique prefix of at least [`Fingerprint::MIN_PREFIX`]
/// characters. A judgment can outlive its finding, so both are searched.
pub(super) fn expand(conn: &Connection, judged: &Records, prefix: &str) -> Result<String, Error> {
    let judged = || judged.judgments.iter().map(|j| j.spec.fingerprint.as_str());
    let seen: Option<String> = conn
        .query_row(
            "SELECT fingerprint FROM findings WHERE fingerprint = ?1",
            params![prefix],
            |row| row.get(0),
        )
        .optional()?;
    if seen.is_some() || judged().any(|f| f == prefix) {
        return Ok(prefix.to_owned());
    }
    if prefix.len() < Fingerprint::MIN_PREFIX {
        return Err(Error::ShortFingerprint(prefix.to_owned()));
    }
    let mut stmt = conn.prepare(
        "SELECT fingerprint FROM findings WHERE substr(fingerprint, 1, length(?1)) = ?1 \
         ORDER BY 1 LIMIT 6",
    )?;
    let mut found: BTreeSet<String> = stmt
        .query_map(params![prefix], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    found.extend(
        judged()
            .filter(|f| f.starts_with(prefix))
            .map(str::to_owned),
    );
    match found.len() {
        0 => Err(Error::UnknownFinding(prefix.to_owned())),
        1 => Ok(found.pop_first().unwrap_or_default()),
        _ => Err(Error::AmbiguousFinding {
            prefix: prefix.to_owned(),
            candidates: found.into_iter().take(MAX_CANDIDATES).collect(),
        }),
    }
}

pub(super) fn load_finding(
    conn: &Connection,
    judged: &Records,
    prefix: &str,
) -> Result<FindingRecord, Error> {
    let full = expand(conn, judged, prefix)?;
    let standings = Standings::of(
        judged
            .judgments
            .iter()
            .filter(|j| j.spec.fingerprint == full),
    );
    conn.query_row(
        &format!("SELECT {FINDING_COLUMNS} WHERE f.fingerprint = ?1"),
        params![full],
        |row| finding_record(row, &standings),
    )
    .optional()?
    .ok_or_else(|| Error::UnknownFinding(prefix.to_owned()))
}

/// The judgment that recording `review` on `finding` writes: the finding
/// frozen as it was last seen, with the id its content determines.
pub(super) fn record_of(
    review: &NewJudgment,
    finding: &FindingRecord,
    versions: Versions,
    generated_at_time: String,
) -> Result<JudgmentRecord, Error> {
    let snapshot = json!({
        "v": SNAPSHOT_VERSION,
        "message": finding.message,
        "path": finding.path,
        "locator": finding.locator,
        "symbol": finding.symbol,
        "evidence": finding.evidence,
        "attributes": finding.attributes,
        "params": finding.params,
        "severity": finding.severity,
        "authored": finding.authored_severity,
        "seenAt": finding.last_seen,
        "commit": finding.commit,
        "dirty": finding.dirty,
        "lighthouseVersion": finding.lighthouse_version,
    });
    JudgmentRecord::new(JudgmentSpec {
        fingerprint: finding.fingerprint.clone(),
        rule: finding.rule.clone(),
        rule_uid: versions.rule_uid.or_else(|| finding.rule_uid.clone()),
        meaning_version: versions.meaning_version,
        check_revision: versions.check_revision,
        model_version: finding.model_version.clone(),
        rule_hash: versions.rule_hash,
        catalog_version: versions.catalog_version,
        lighthouse_version: Some(review.lighthouse_version.clone()),
        judgment: review.judgment,
        reason: review.reason.clone(),
        was_attributed_to: review.attribution.clone(),
        generated_at_time,
        language: finding
            .attributes
            .get("language")
            .and_then(Value::as_str)
            .map(str::to_owned),
        scope: versions.scope,
        evidence_digest: Some(finding.evidence_digest()),
        snapshot,
        commit: review.commit.clone(),
    })
}

pub(super) fn finding_record(row: &Row, standings: &Standings) -> rusqlite::Result<FindingRecord> {
    let observed = Observed {
        fingerprint: row.get("fingerprint")?,
        rule: row.get("rule")?,
        rule_uid: row.get("rule_uid")?,
        severity: severity(row, "severity")?,
        authored_severity: severity(row, "authored_severity")?,
        path: row.get("path")?,
        locator: json_column(row, "locator")?,
        symbol: row.get("symbol")?,
        message: row.get("last_message")?,
        evidence: json_column(row, "last_evidence")?,
        attributes: json_column(row, "last_attributes")?,
        params: json_column(row, "last_params")?,
        meaning_version: row.get("meaning_version")?,
        check_revision: row.get("check_revision")?,
        model_version: row.get("model_version")?,
        rule_hash: row.get("rule_hash")?,
        suppression: suppression(row)?,
        // What is remembered was seen: its evidence is the one to compare.
        route: if row.get("by_model")? {
            Route::Model
        } else {
            Route::Check
        },
    };
    let ruling = standings.ruling(&observed);
    let standing = if observed.suppression.is_some() {
        Some(Standing::Allowed)
    } else {
        ruling.as_ref().map(|r| r.standing)
    };
    let resolved_at: Option<String> = row.get("resolved_at")?;
    let inactive_at: Option<String> = row.get("inactive_at")?;
    let status = if matches!(standing, Some(Standing::Suppressed | Standing::Allowed)) {
        Status::Suppressed
    } else if inactive_at.is_some() {
        Status::Inactive
    } else if resolved_at.is_some() {
        Status::Resolved
    } else {
        Status::Open
    };
    Ok(FindingRecord {
        observed,
        first_seen: row.get("first_seen")?,
        last_seen: row.get("last_seen")?,
        resolved_at,
        inactive_at,
        status,
        reopened: row.get("reopened")?,
        commit: row.get("last_commit")?,
        dirty: row.get("last_dirty")?,
        lighthouse_version: row.get("lighthouse_version")?,
        catalog_version: row.get("catalog_version")?,
        judgment: ruling.as_ref().map(|r| r.record.spec.judgment),
        standing,
        justification: ruling.as_ref().and_then(|r| r.justification.clone()),
        proposal: ruling.as_ref().and_then(|r| r.proposal.clone()),
        narrowing: ruling
            .as_ref()
            .is_some_and(|r| r.record.spec.judgment == Judgment::NotApplicable),
    })
}

pub(super) fn parse<T: std::str::FromStr>(text: &str) -> rusqlite::Result<T>
where
    T::Err: std::error::Error + Send + Sync + 'static,
{
    text.parse().map_err(conversion)
}

pub(super) fn conversion(error: impl std::error::Error + Send + Sync + 'static) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(0, Type::Text, Box::new(error))
}

pub(super) fn role_of(text: Option<String>) -> rusqlite::Result<Option<Role>> {
    text.map(|text| parse(&text)).transpose()
}

fn severity(row: &Row, name: &str) -> rusqlite::Result<Severity> {
    parse(&row.get::<_, String>(name)?)
}

fn json_column(row: &Row, name: &str) -> rusqlite::Result<Value> {
    let text: String = row.get(name)?;
    serde_json::from_str(&text).map_err(conversion)
}

/// The directive that allows the finding of `row`, if the last run found one.
fn suppression(row: &Row) -> rusqlite::Result<Option<Suppression>> {
    let Some(kind) = row.get::<_, Option<String>>("allow_kind")? else {
        return Ok(None);
    };
    Ok(Some(Suppression {
        kind: parse(&kind)?,
        status: SuppressionStatus::Accepted,
        file: row.get("allow_file")?,
        line: row.get("allow_line")?,
        justification: row.get("allow_justification")?,
    }))
}
