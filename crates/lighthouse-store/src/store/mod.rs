use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, SystemTime},
};

use lighthouse_model::{Judgment, STATE_DIR, Suppression, SuppressionStatus};
use rayon::prelude::*;
use rusqlite::{
    Connection, ErrorCode, OptionalExtension, Transaction, TransactionBehavior, named_params,
    params,
};

use crate::{
    Error, Filter, FindingRecord, JudgmentRecord, NewJudgment, Observed, Resolved, Route, Ruling,
    Run, RunSummary, SuppressionRecord, Unchecked, Versions, log, schema, standings::Standings,
};

mod lexical;
mod rows;
mod signals;
mod skip;

use rows::*;
use skip::{LastRun, run_digest};

/// File name of the database inside the store directory.
const FILE: &str = "lighthouse.db";
/// How long a writer waits for another process holding the database.
const BUSY: Duration = Duration::from_secs(5);
/// Attempts to switch a database that another process is switching, and the
/// pause between them.
const OPEN_ATTEMPTS: u32 = 100;
const OPEN_PAUSE: Duration = Duration::from_millis(20);
/// How long after a write the size and time of the log may not tell it from
/// the same log: a write within the granularity of the clock leaves both as
/// they were.
const RACY: Duration = Duration::from_secs(2);
/// Format version of the feature snapshot of a judgment.
const SNAPSHOT_VERSION: u32 = 2;

const JUDGMENT_COLUMNS: &str = "judgment_id, fingerprint, rule, rule_uid, meaning_version, \
     check_revision, model_version, rule_hash, catalog_version, lighthouse_version, judgment, reason, \
     agent_type, agent_id, agent_role, language, scope, evidence_digest, feature_snapshot, git_commit, \
     generated_at";

/// Most fingerprints an ambiguous prefix error lists.
const MAX_CANDIDATES: usize = 5;

impl Store {
    /// Where a project's cache lives: `<root>/.lighthouse/lighthouse.db`.
    pub fn path_in(root: &Path) -> PathBuf {
        root.join(STATE_DIR).join(FILE)
    }

    /// Where a project's judgment log lives: `<root>/.lighthouse/judgments.jsonl`.
    pub fn log_path_in(root: &Path) -> PathBuf {
        root.join(STATE_DIR).join(log::FILE)
    }

    /// Opens the store of the project at `root`, creating the cache and its
    /// directory, building its schema (a cache of another schema version is
    /// emptied) and importing the judgment log.
    pub fn open(root: &Path) -> Result<Self, Error> {
        let path = Self::path_in(root);
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|source| Error::io(dir, source))?;
        }
        let log = Self::log_path_in(root);
        Self::connect(&path, Some(log))
    }

    /// Opens the store only if the project has a cache or a judgment log.
    pub fn open_existing(root: &Path) -> Result<Option<Self>, Error> {
        let exists = Self::path_in(root).is_file() || Self::log_path_in(root).is_file();
        exists.then(|| Self::open(root)).transpose()
    }

    /// A store without a log that lives and dies with this value.
    pub fn open_in_memory() -> Result<Self, Error> {
        let conn = Connection::open_in_memory()?;
        Self::prepare(conn, None)
    }

    fn connect(path: &Path, log: Option<PathBuf>) -> Result<Self, Error> {
        let attempt = || -> Result<Self, Error> {
            let conn = Connection::open(path)?;
            Self::prepare(conn, log.clone())
        };
        retry_busy(attempt).map_err(|e| diagnose(e, path))
    }

    fn prepare(mut conn: Connection, log: Option<PathBuf>) -> Result<Self, Error> {
        conn.busy_timeout(BUSY)?;
        conn.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get::<_, String>(0))?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        schema::prepare(&mut conn)?;
        let mut store = Self {
            conn,
            log,
            notices: Vec::new(),
            synced: None,
        };
        store.sync()?;
        Ok(store)
    }

    /// Brings the cache up to date with the log if the log changed since it
    /// was last imported, as opening the store does: a store kept open across
    /// runs sees the judgments another process appended.
    pub fn refresh(&mut self) -> Result<(), Error> {
        let unchanged = match (&self.log, &self.synced) {
            (Some(log), Some(synced)) => synced.covers(&Stamp::of(log)),
            _ => true,
        };
        if unchanged {
            return Ok(());
        }
        self.notices.clear();
        self.sync()
    }

    /// What opening the store skipped in the log: a last line an interrupted
    /// write cut short, a suppression that goes with no judgment.
    pub fn notices(&self) -> &[String] {
        &self.notices
    }

    /// Records what a run saw. Seen findings are inserted or refreshed (a
    /// resolved one is reopened); findings that were open inside the run's
    /// reported paths and rules and are not seen now are resolved, except
    /// where the run could not check; findings of rules the configuration
    /// no longer enables become inactive.
    pub fn record(&mut self, run: &Run) -> Result<RunSummary, Error> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = lighthouse_model::now();
        let mut summary = RunSummary::default();
        let (mut unchanged, mut written) = (BTreeSet::new(), BTreeSet::new());
        let digests: Vec<String> = run
            .observed
            .par_iter()
            .map(|observed| observation(observed, run))
            .collect();
        let digest = run_digest(run, &digests);
        let last = LastRun::read(&tx)?;
        if last.digest.as_deref() == Some(digest.as_str()) {
            last.see_again(&tx, run, &now)?;
            tx.commit()?;
            return Ok(summary);
        }
        let open = open_observations(&tx)?;
        for (observed, digest) in run.observed.iter().zip(digests) {
            if open.get(&observed.fingerprint) == Some(&digest) {
                unchanged.insert(observed.fingerprint.as_str());
                continue;
            }
            let seen = upsert(&tx, (observed, &digest), run, &now)?;
            // A finding the run lists twice is opened or reopened once.
            if !written.insert(observed.fingerprint.as_str()) {
                continue;
            }
            match seen {
                Seen::New => summary.opened += 1,
                Seen::Reopened => summary.reopened += 1,
                Seen::Open => {}
            }
        }
        for fingerprint in &unchanged {
            sight(&tx, fingerprint, run, &now)?;
        }
        summary.resolved = resolve_absent(&tx, run, &now)?;
        reconcile_allowances(&tx, run)?;
        summary.deactivated = reconcile_inactive(&tx, run, &now)?;
        LastRun::write(&tx, &digest, &now)?;
        tx.commit()?;
        Ok(summary)
    }

    /// What the judgment that stands does to each of `findings`, the findings a
    /// run saw: it keeps one out of reports, stands without hiding it, has
    /// expired because the rule or the evidence moved, or cannot hide it
    /// because the finding is an error (its authored severity, not its
    /// severity, decides). It is computed from the judgments alone, so it holds
    /// on a clone that has no findings recorded yet.
    pub fn standings_for<'a>(
        &self,
        findings: impl IntoIterator<Item = &'a Observed>,
    ) -> Result<BTreeMap<String, Ruling>, Error> {
        let standings = standings(&self.conn)?;
        Ok(findings
            .into_iter()
            .filter_map(|f| Some((f.fingerprint.clone(), standings.ruling(f)?)))
            .collect())
    }

    /// The judgment that stands on `finding`, if it was judged.
    pub fn ruling(&self, finding: &FindingRecord) -> Result<Option<Ruling>, Error> {
        let of_finding = judgments_of(&self.conn, Some(&finding.fingerprint))?;
        Ok(Standings::of(of_finding).ruling(finding))
    }

    /// The findings matching `filter`, by path and first sighting.
    pub fn list(&self, filter: &Filter) -> Result<Vec<FindingRecord>, Error> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {FINDING_COLUMNS} WHERE (?1 IS NULL OR f.rule = ?1) \
             ORDER BY f.path, f.first_seen, f.fingerprint"
        ))?;
        let standings = standings(&self.conn)?;
        let rows = stmt.query_map(params![filter.rule], |row| finding_record(row, &standings))?;
        let found: Vec<FindingRecord> = rows.collect::<Result<_, _>>()?;
        Ok(found
            .into_iter()
            .filter(|f| filter.status.includes(f))
            .collect())
    }

    /// The finding whose fingerprint is, or uniquely starts with, `fingerprint`.
    pub fn finding(&self, fingerprint: &str) -> Result<FindingRecord, Error> {
        load_finding(&self.conn, fingerprint)
    }

    /// The judgments on a finding, oldest first. The finding need not have
    /// been seen on this machine: a judgment from the judgment log is enough.
    pub fn history(&self, fingerprint: &str) -> Result<Vec<JudgmentRecord>, Error> {
        let full = expand(&self.conn, fingerprint)?;
        judgments_of(&self.conn, Some(&full))
    }

    /// Appends a judgment, and the suppression that goes with it, to the
    /// judgment log, then to the cache. The finding is read inside the
    /// transaction that records the judgment, and its evidence and the attributes
    /// of its last sighting are frozen as the feature snapshot. `versions`
    /// supplies the versions of the finding's rule. A suppression belongs
    /// to a `fail`, and when `expect_seen` is set the finding must not have
    /// been seen again since.
    pub fn resolve(
        &mut self,
        review: &NewJudgment,
        versions: impl FnOnce(&FindingRecord) -> Versions,
    ) -> Result<Resolved, Error> {
        if review.suppress.is_some() && review.judgment != Judgment::Fail {
            return Err(Error::SuppressionWithoutFail(review.judgment));
        }
        if review
            .suppress
            .as_deref()
            .is_some_and(|j| j.trim().is_empty())
        {
            return Err(Error::EmptyJustification);
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let finding = load_finding(&tx, &review.fingerprint)?;
        if let Some(expected) = &review.expect_seen
            && *expected != finding.last_seen
        {
            return Err(Error::Changed {
                expected: expected.clone(),
                actual: finding.last_seen,
            });
        }
        let mut record = record_of(
            review,
            &finding,
            versions(&finding),
            lighthouse_model::now(),
        )?;
        if let Some(justification) = &review.suppress {
            let suppression = SuppressionRecord::external(
                &record,
                justification,
                if review.proposed {
                    SuppressionStatus::UnderReview
                } else {
                    SuppressionStatus::Accepted
                },
            )?;
            record.suppressions.push(suppression);
        }
        if let Some(path) = &self.log {
            let lines = std::iter::once(log::line(&record.id, record.spec.clone()))
                .chain(
                    record
                        .suppressions
                        .iter()
                        .map(|s| log::line(&s.id, s.spec.clone())),
                )
                .collect::<Result<Vec<_>, _>>()?;
            log::append(path, &lines)?;
        }
        insert_judgment(&tx, &record)?;
        tx.commit()?;
        Ok(Resolved { record, finding })
    }

    /// Removes the suppression records of `fingerprints` from the judgment log
    /// and the cache: the suppression now lives in the code. The judgments
    /// stay. Returns how many records were removed.
    pub fn retire_suppressions(&mut self, fingerprints: &BTreeSet<String>) -> Result<usize, Error> {
        let Some(path) = self.log.clone() else {
            return Ok(0);
        };
        let dropped = log::drop_suppressions(&path, fingerprints)?;
        self.notices.clear();
        self.sync()?;
        Ok(dropped)
    }

    /// Remembers the directives just written that allow findings, as the next
    /// run would find them. The digest of the last run is forgotten, so that
    /// the next one says which of them still stand even when it equals it.
    pub fn allow(&mut self, allowed: &[(&str, Suppression)]) -> Result<(), Error> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for (fingerprint, suppression) in allowed {
            put_suppression(&tx, fingerprint, suppression)?;
        }
        LastRun::forget(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// Deletes findings that are resolved or inactive, were never judged and
    /// have been so for at least `older_than_days` days (any time when `None`).
    /// Judged findings stay: their judgments are labels. Returns how many
    /// were deleted.
    pub fn prune(&mut self, older_than_days: Option<u32>) -> Result<usize, Error> {
        let age = match older_than_days {
            Some(days) => format!(
                "AND COALESCE(resolved_at, inactive_at) < strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-{days} days')"
            ),
            None => String::new(),
        };
        let sql = format!(
            "DELETE FROM findings WHERE (resolved_at IS NOT NULL OR inactive_at IS NOT NULL) \
             AND NOT EXISTS (SELECT 1 FROM judgments j WHERE j.fingerprint = findings.fingerprint) \
             {age}"
        );
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let deleted = tx.execute(&sql, [])?;
        tx.execute(
            "DELETE FROM sightings WHERE fingerprint NOT IN (SELECT fingerprint FROM findings)",
            [],
        )?;
        tx.commit()?;
        Ok(deleted)
    }

    /// Makes the cache hold exactly what the judgment log holds, the only source
    /// of truth: records the log has are imported, records it lacks (a branch
    /// switch, a removed line) are dropped from the cache. The log is read after
    /// the write lock is taken, so a record being appended is never half seen.
    /// Nothing is ever written to the log from here.
    fn sync(&mut self) -> Result<(), Error> {
        let Some(path) = self.log.clone() else {
            return Ok(());
        };
        let stamp = Stamp::of(&path);
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let read = log::read(&path)?;
        self.notices.extend(read.notices);
        let wanted: BTreeSet<&str> = read
            .judgments
            .iter()
            .flat_map(|e| {
                std::iter::once(e.id.as_str()).chain(e.suppressions.iter().map(|s| s.id.as_str()))
            })
            .collect();
        let mut stale: Vec<(&str, &str, String)> = Vec::new();
        for (table, column) in [
            ("judgments", "judgment_id"),
            ("suppressions", "suppression_id"),
        ] {
            let mut stmt = tx.prepare(&format!("SELECT {column} FROM {table}"))?;
            let ids = stmt.query_map([], |row| row.get::<_, String>(0))?;
            for id in ids {
                let id = id?;
                if !wanted.contains(id.as_str()) {
                    stale.push((table, column, id));
                }
            }
        }
        if !stale.is_empty() {
            schema::lift_guards(&tx)?;
            for (table, column, id) in &stale {
                tx.execute(
                    &format!("DELETE FROM {table} WHERE {column} = ?1"),
                    params![id],
                )?;
            }
            schema::restore_guards(&tx)?;
        }
        for record in &read.judgments {
            insert_judgment(&tx, record)?;
        }
        tx.commit()?;
        self.synced = Some(Synced {
            stamp,
            at: SystemTime::now(),
        });
        Ok(())
    }
}

/// The quality store of one project. Findings and their sightings live in a
/// SQLite file that is a local cache; judgments and suppressions live in the
/// committed judgment log, which the cache is synchronized from whenever the
/// store is opened, so that anyone with the log reaches the same standings.
/// Safe to share between processes.
pub struct Store {
    conn: Connection,
    log: Option<PathBuf>,
    notices: Vec<String>,
    /// The log as it was when the cache last imported it.
    synced: Option<Synced>,
}

/// What the cache imported, and when.
struct Synced {
    stamp: Stamp,
    at: SystemTime,
}

/// The size and modification time of the log; `None` when there is no log.
#[derive(PartialEq)]
struct Stamp(Option<(u64, SystemTime)>);

impl Stamp {
    fn of(log: &Path) -> Self {
        Self(
            fs::metadata(log)
                .ok()
                .and_then(|meta| Some((meta.len(), meta.modified().ok()?))),
        )
    }
}

impl Synced {
    /// Whether the log as `now` has it is the one that was imported: the same
    /// stamp, written long enough before the import to be told from a write
    /// that came after it.
    fn covers(&self, now: &Stamp) -> bool {
        let settled = self.stamp.0.is_none_or(|(_, modified)| {
            self.at.duration_since(modified).is_ok_and(|age| age > RACY)
        });
        settled && self.stamp == *now
    }
}

/// What the store knew of a finding before a run saw it again.
enum Seen {
    New,
    Reopened,
    Open,
}

fn retry_busy<T>(mut attempt: impl FnMut() -> Result<T, Error>) -> Result<T, Error> {
    let mut tries = 0;
    loop {
        match attempt() {
            Err(Error::Sqlite(e))
                if tries < OPEN_ATTEMPTS
                    && matches!(
                        e.sqlite_error_code(),
                        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
                    ) =>
            {
                tries += 1;
                thread::sleep(OPEN_PAUSE);
            }
            other => return other,
        }
    }
}

/// Names the file when SQLite says it is not a database.
fn diagnose(error: Error, path: &Path) -> Error {
    match &error {
        Error::Sqlite(e)
            if matches!(
                e.sqlite_error_code(),
                Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt)
            ) =>
        {
            Error::Corrupt {
                path: path.display().to_string(),
            }
        }
        _ => error,
    }
}

/// The observation digest of each open, active finding the store holds, by
/// fingerprint: a run that sees one of them the same leaves it as it is.
fn open_observations(tx: &Transaction) -> Result<BTreeMap<String, String>, Error> {
    let mut stmt = tx.prepare(
        "SELECT fingerprint, observation FROM findings \
         WHERE resolved_at IS NULL AND inactive_at IS NULL AND observation IS NOT NULL",
    )?;
    let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// What a run says of a finding besides when it saw it: the digest of the
/// columns an observation sets, which a sighting of it again leaves as they are.
fn observation(observed: &Observed, run: &Run) -> String {
    let mut hasher = blake3::Hasher::new();
    let mut part = |text: &str| {
        hasher.update(&(text.len() as u64).to_le_bytes());
        hasher.update(text.as_bytes());
    };
    part(&observed.fingerprint);
    part(&observed.rule);
    part(observed.rule_uid.as_deref().unwrap_or_default());
    part(&observed.path);
    part(observed.symbol.as_deref().unwrap_or_default());
    part(&observed.message);
    part(observed.meaning_version.as_deref().unwrap_or_default());
    part(observed.check_revision.as_deref().unwrap_or_default());
    part(observed.model_version.as_deref().unwrap_or_default());
    part(observed.rule_hash.as_deref().unwrap_or_default());
    part(&run.lighthouse_version);
    part(run.catalog_version.as_deref().unwrap_or_default());
    if let Some(suppression) = &observed.suppression {
        part(suppression.kind.as_str());
        part(suppression.file.as_deref().unwrap_or_default());
        part(&suppression.line.map(|l| l.to_string()).unwrap_or_default());
        part(&suppression.justification);
    }
    part(&observed.severity.to_string());
    part(&observed.authored_severity.to_string());
    part(&format!("{:?}", observed.route));
    for value in [
        &observed.locator,
        &observed.evidence,
        &observed.attributes,
        &observed.params,
    ] {
        // Hashing never fails: the writer is the hasher.
        let _ = serde_json::to_writer(&mut hasher, value);
        hasher.update(&[0]);
    }
    hasher.finalize().to_hex().to_string()
}

/// Records that a finding was seen now: when, at which commit and whether the
/// tree was dirty. The open findings the run did not see keep their sighting.
fn sight(tx: &Transaction, fingerprint: &str, run: &Run, now: &str) -> Result<(), Error> {
    tx.prepare_cached(
        "INSERT INTO sightings (fingerprint, last_seen, last_commit, last_dirty) \
         VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT (fingerprint) DO UPDATE SET last_seen = excluded.last_seen, \
             last_commit = excluded.last_commit, last_dirty = excluded.last_dirty",
    )?
    .execute(params![fingerprint, now, run.commit, run.dirty])?;
    Ok(())
}

fn upsert(
    tx: &Transaction,
    (observed, digest): (&Observed, &str),
    run: &Run,
    now: &str,
) -> Result<Seen, Error> {
    let was_resolved: Option<bool> = tx
        .prepare_cached("SELECT resolved_at IS NOT NULL FROM findings WHERE fingerprint = ?1")?
        .query_row(params![observed.fingerprint], |row| row.get(0))
        .optional()?;
    let seen = match was_resolved {
        None => Seen::New,
        Some(true) => Seen::Reopened,
        // A run that could not ask leaves what one that could saw.
        Some(false) if observed.route == Route::Refused => {
            sight(tx, &observed.fingerprint, run, now)?;
            return Ok(Seen::Open);
        }
        Some(false) => Seen::Open,
    };
    tx.prepare_cached(
        "INSERT INTO findings (fingerprint, rule, rule_uid, severity, authored_severity, path, locator, symbol, \
             first_seen, last_message, last_evidence, last_attributes, last_params, \
             lighthouse_version, catalog_version, meaning_version, \
             check_revision, model_version, rule_hash, evidence_digest, observation, by_model) \
         VALUES (:fingerprint, :rule, :rule_uid, :severity, :authored, :path, :locator, :symbol, :now, \
             :message, :evidence, :attributes, :params, :version, :catalog, \
             :meaning_version, :check_revision, :model_version, :rule_hash, :digest, :observation, :by_model) \
         ON CONFLICT (fingerprint) DO UPDATE SET \
             rule = excluded.rule, \
             rule_uid = COALESCE(excluded.rule_uid, rule_uid), \
             severity = excluded.severity, \
             authored_severity = excluded.authored_severity, path = excluded.path, locator = excluded.locator, \
             symbol = excluded.symbol, \
             reopened = reopened + (resolved_at IS NOT NULL), resolved_at = NULL, \
             inactive_at = NULL, last_message = excluded.last_message, \
             last_evidence = excluded.last_evidence, last_attributes = excluded.last_attributes, \
             last_params = excluded.last_params, \
             lighthouse_version = excluded.lighthouse_version, \
             catalog_version = excluded.catalog_version, meaning_version = excluded.meaning_version, \
             check_revision = excluded.check_revision, model_version = excluded.model_version, \
             rule_hash = excluded.rule_hash, evidence_digest = excluded.evidence_digest, \
             observation = excluded.observation, by_model = excluded.by_model",
    )?
    .execute(
        named_params! {
            ":fingerprint": observed.fingerprint,
            ":rule": observed.rule,
            ":rule_uid": observed.rule_uid,
            ":severity": observed.severity.to_string(),
            ":authored": observed.authored_severity.to_string(),
            ":path": observed.path,
            ":locator": observed.locator.to_string(),
            ":symbol": observed.symbol,
            ":now": now,
            ":message": observed.message,
            ":evidence": observed.evidence.to_string(),
            ":attributes": observed.attributes.to_string(),
            ":params": observed.params.to_string(),
            ":version": run.lighthouse_version,
            ":catalog": run.catalog_version,
            ":meaning_version": observed.meaning_version,
            ":check_revision": observed.check_revision,
            ":model_version": observed.model_version,
            ":rule_hash": observed.rule_hash,
            ":digest": observed.evidence_digest(),
            ":observation": digest,
            ":by_model": observed.route != Route::Check,
        },
    )?;
    sight(tx, &observed.fingerprint, run, now)?;
    Ok(seen)
}

fn resolve_absent(tx: &Transaction, run: &Run, now: &str) -> Result<usize, Error> {
    if run.unchecked == Unchecked::Everything {
        return Ok(0);
    }
    let seen: BTreeSet<&str> = run
        .observed
        .iter()
        .map(|o| o.fingerprint.as_str())
        .collect();
    let mut stmt = tx.prepare(
        "SELECT fingerprint, rule, path, by_model FROM findings WHERE resolved_at IS NULL",
    )?;
    let open = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, bool>(3)?,
        ))
    })?;
    let mut gone = Vec::new();
    for entry in open {
        let (fingerprint, rule, path, by_model) = entry?;
        let in_scope = run.ran.contains(&rule)
            && !(by_model && run.unjudged.contains(&rule))
            && run.reported.iter().any(|p| Path::new(&path).starts_with(p))
            && !run.unchecked.covers(&path);
        if in_scope && !seen.contains(fingerprint.as_str()) {
            gone.push(fingerprint);
        }
    }
    for fingerprint in &gone {
        tx.execute(
            "UPDATE findings SET resolved_at = ?2 WHERE fingerprint = ?1",
            params![fingerprint, now],
        )?;
    }
    Ok(gone.len())
}

/// Writes that `suppression` allows the finding `fingerprint`.
fn put_suppression(
    tx: &Transaction,
    fingerprint: &str,
    suppression: &Suppression,
) -> Result<(), Error> {
    tx.prepare_cached(
        "INSERT OR REPLACE INTO allowances (fingerprint, kind, file, line, justification) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?
    .execute(params![
        fingerprint,
        suppression.kind.as_str(),
        suppression.file,
        suppression.line,
        suppression.justification
    ])?;
    Ok(())
}

/// Makes the allowances hold what the run saw: those of the findings it saw
/// are replaced by the directives it found, and a finding no longer open has
/// none.
fn reconcile_allowances(tx: &Transaction, run: &Run) -> Result<(), Error> {
    let mut clear = tx.prepare_cached("DELETE FROM allowances WHERE fingerprint = ?1")?;
    for observed in &run.observed {
        clear.execute(params![observed.fingerprint])?;
        if let Some(suppression) = &observed.suppression {
            put_suppression(tx, &observed.fingerprint, suppression)?;
        }
    }
    tx.execute(
        "DELETE FROM allowances WHERE fingerprint IN \
         (SELECT fingerprint FROM findings WHERE resolved_at IS NOT NULL)",
        [],
    )?;
    Ok(())
}

/// Marks open findings of rules the configuration no longer enables as
/// inactive, and clears the mark of those whose rule is enabled again.
fn reconcile_inactive(tx: &Transaction, run: &Run, now: &str) -> Result<usize, Error> {
    let mut stmt = tx.prepare(
        "SELECT fingerprint, rule, inactive_at IS NOT NULL FROM findings \
         WHERE resolved_at IS NULL OR inactive_at IS NOT NULL",
    )?;
    let candidates = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, bool>(2)?,
        ))
    })?;
    let mut deactivated = 0;
    for entry in candidates {
        let (fingerprint, rule, inactive) = entry?;
        let active = run.active.contains(&rule);
        if active == inactive {
            let value = (!active).then_some(now);
            tx.execute(
                "UPDATE findings SET inactive_at = ?2 WHERE fingerprint = ?1",
                params![fingerprint, value],
            )?;
            deactivated += usize::from(!active);
        }
    }
    Ok(deactivated)
}
