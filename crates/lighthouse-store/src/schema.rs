use rusqlite::{Connection, TransactionBehavior};

use crate::Error;

/// The schema version this build writes (`PRAGMA user_version`). The database
/// is a cache of the judgment log and of what runs saw, so it has no migration
/// chain: one with another version is dropped and built again, and the
/// judgments come back from `judgments.jsonl`.
pub(crate) const VERSION: i64 = 17;

/// Findings with the judgments and suppressions on them. Locators, evidence and
/// attributes are JSON text, so nothing here assumes the artifact is code.
///
/// `judgments` and `suppressions` are a copy of the judgment log, which is the
/// only source of truth: a record is written to the log first, and opening the
/// store makes the tables hold exactly the log's records. While the cache is in
/// use they are append-only, enforced by triggers. What a judgment does to a
/// finding is computed from them, not stored.
const SCHEMA: &str = "
CREATE TABLE findings (
    fingerprint       TEXT PRIMARY KEY,
    rule          TEXT NOT NULL,
    rule_uid      TEXT,
    severity          TEXT NOT NULL CHECK (severity IN ('error', 'warn', 'info')),
    authored_severity TEXT NOT NULL CHECK (authored_severity IN ('error', 'warn', 'info')),
    path              TEXT NOT NULL,
    locator           TEXT NOT NULL,
    symbol            TEXT,
    first_seen        TEXT NOT NULL,
    resolved_at       TEXT,
    inactive_at       TEXT,
    reopened          INTEGER NOT NULL DEFAULT 0,
    last_message      TEXT NOT NULL,
    last_evidence     TEXT NOT NULL,
    last_attributes   TEXT NOT NULL,
    last_params       TEXT NOT NULL DEFAULT '{}',
    lighthouse_version TEXT,
    catalog_version   TEXT,
    meaning_version   TEXT,
    check_revision    TEXT,
    model_version     TEXT,
    rule_hash     TEXT,
    evidence_digest   TEXT,
    observation       TEXT
);
CREATE INDEX findings_rule ON findings (rule);
CREATE INDEX findings_path ON findings (path);

-- When and where a finding was last seen, apart from the finding so that a
-- run that saw it again rewrites a small row, not the finding.
CREATE TABLE sightings (
    fingerprint TEXT PRIMARY KEY,
    last_seen   TEXT NOT NULL,
    last_commit TEXT,
    last_dirty  INTEGER
) WITHOUT ROWID;

-- What the last recorded run was: its digest and when it ran, so a run that
-- equals it only refreshes the sightings it made.
CREATE TABLE meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

-- The directives in the code that allow a finding, as the last run saw them:
-- a cache of the code, rewritten by every run, not of the judgment log.
CREATE TABLE allowances (
    fingerprint   TEXT PRIMARY KEY,
    kind          TEXT NOT NULL CHECK (kind IN ('inSource', 'external')),
    file          TEXT,
    line          INTEGER,
    justification TEXT NOT NULL
) WITHOUT ROWID;

CREATE TABLE judgments (
    judgment_id        TEXT PRIMARY KEY,
    fingerprint        TEXT NOT NULL,
    rule           TEXT NOT NULL,
    rule_uid       TEXT,
    meaning_version    TEXT,
    check_revision     TEXT,
    model_version      TEXT,
    rule_hash      TEXT,
    catalog_version    TEXT,
    lighthouse_version TEXT,
    judgment           TEXT NOT NULL CHECK (judgment IN ('pass', 'fail', 'notApplicable')),
    reason             TEXT,
    agent_type         TEXT NOT NULL CHECK (agent_type IN ('Person', 'SoftwareAgent')),
    agent_id           TEXT,
    agent_role         TEXT CHECK (agent_role IN ('agent', 'model')),
    language           TEXT,
    scope              TEXT,
    evidence_digest    TEXT,
    feature_snapshot   TEXT NOT NULL,
    git_commit         TEXT,
    generated_at       TEXT NOT NULL
);
CREATE INDEX judgments_fingerprint ON judgments (fingerprint, generated_at);
CREATE INDEX judgments_rule ON judgments (rule);

CREATE TABLE suppressions (
    suppression_id TEXT PRIMARY KEY,
    judgment_id    TEXT NOT NULL,
    fingerprint    TEXT NOT NULL,
    kind           TEXT NOT NULL CHECK (kind IN ('inSource', 'external')),
    status         TEXT NOT NULL CHECK (status IN ('accepted', 'underReview', 'rejected')),
    justification  TEXT NOT NULL,
    agent_type     TEXT NOT NULL CHECK (agent_type IN ('Person', 'SoftwareAgent')),
    agent_id       TEXT,
    agent_role     TEXT CHECK (agent_role IN ('agent', 'model')),
    generated_at   TEXT NOT NULL
);
CREATE INDEX suppressions_judgment ON suppressions (judgment_id);

-- Local Evidence that is not in the judgment log: what a session told
-- Lighthouse, and the proposals agents made from it. Neither is committed.
CREATE TABLE signals (
    signal_id    TEXT PRIMARY KEY,
    session      TEXT NOT NULL,
    generated_at TEXT NOT NULL,
    event        TEXT NOT NULL,
    class        TEXT NOT NULL CHECK (class IN ('directive', 'correction', 'preference', 'finding', 'none', 'abstain')),
    excerpt      TEXT NOT NULL,
    features     TEXT NOT NULL,
    rule         TEXT NOT NULL,
    agent_type   TEXT NOT NULL CHECK (agent_type IN ('Person', 'SoftwareAgent')),
    agent_id     TEXT,
    agent_role   TEXT CHECK (agent_role IN ('agent', 'model')),
    status       TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'recorded', 'linked', 'dismissed')),
    detail       TEXT,
    settled_by   TEXT,
    asked        INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX signals_session ON signals (session, generated_at);

CREATE TABLE proposals (
    rule_uid TEXT PRIMARY KEY,
    rule     TEXT NOT NULL,
    generated_at TEXT NOT NULL,
    duplicates   TEXT NOT NULL
);
";

/// The guards that keep a record from being edited or deleted while the cache
/// is in use. Rebuilding the cache from the log lifts them for the moment it
/// takes.
const TRIGGERS: &str = "
CREATE TRIGGER judgments_append_only_update BEFORE UPDATE ON judgments
BEGIN SELECT RAISE(ABORT, 'judgments is append-only'); END;
CREATE TRIGGER judgments_append_only_delete BEFORE DELETE ON judgments
BEGIN SELECT RAISE(ABORT, 'judgments is append-only'); END;
CREATE TRIGGER suppressions_append_only_update BEFORE UPDATE ON suppressions
BEGIN SELECT RAISE(ABORT, 'suppressions is append-only'); END;
CREATE TRIGGER suppressions_append_only_delete BEFORE DELETE ON suppressions
BEGIN SELECT RAISE(ABORT, 'suppressions is append-only'); END;
";

/// Brings the database to this build's schema. The version is read after
/// taking the write lock, so two processes opening a fresh database take
/// turns and the second finds nothing to do. A database of another version,
/// or one that has objects but no version, is emptied and built again in the
/// same transaction; nothing is lost that the log does not hold.
pub(crate) fn prepare(conn: &mut Connection) -> Result<(), Error> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let found: i64 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if found != VERSION {
        drop_all(&tx)?;
        tx.execute_batch(SCHEMA)?;
        tx.execute_batch(TRIGGERS)?;
        tx.execute_batch(&format!("PRAGMA user_version = {VERSION}"))?;
    }
    tx.commit()?;
    Ok(())
}

/// Lifts the append-only guards, for the moment the cache is made to hold what
/// the log holds.
pub(crate) fn lift_guards(conn: &Connection) -> Result<(), Error> {
    for table in ["judgments", "suppressions"] {
        for op in ["update", "delete"] {
            conn.execute_batch(&format!("DROP TRIGGER IF EXISTS {table}_append_only_{op}"))?;
        }
    }
    Ok(())
}

/// Puts the append-only guards back.
pub(crate) fn restore_guards(conn: &Connection) -> Result<(), Error> {
    Ok(conn.execute_batch(TRIGGERS)?)
}

/// The version recorded in the database.
pub(crate) fn version(conn: &Connection) -> Result<i64, Error> {
    Ok(conn.pragma_query_value(None, "user_version", |row| row.get(0))?)
}

/// Drops every table, view and trigger.
fn drop_all(conn: &Connection) -> Result<(), Error> {
    let mut stmt = conn.prepare(
        "SELECT type, name FROM sqlite_master \
         WHERE type IN ('trigger', 'view', 'table') AND name NOT LIKE 'sqlite_%' \
         ORDER BY CASE type WHEN 'trigger' THEN 0 WHEN 'view' THEN 1 ELSE 2 END",
    )?;
    let objects: Vec<(String, String)> = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (kind, name) in objects {
        conn.execute_batch(&format!("DROP {kind} IF EXISTS \"{name}\""))?;
    }
    Ok(())
}
