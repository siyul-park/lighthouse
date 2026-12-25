use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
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
    Error, Filter, FindingRecord, JudgmentRecord, NewJudgment, Observed, Records, Resolved,
    RevisionSpec, Route, Ruling, Run, SuppressionRecord, Unchecked, Versions, log, schema,
    standings::Standings,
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
    /// emptied) and reading the judgment log.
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
        let store = Self {
            conn,
            log: log.map(Log::new),
        };
        // A log that cannot be read is told when the store opens.
        store.judged()?;
        Ok(store)
    }

    /// The judgment log as the file has it now, so that a store kept open sees
    /// what another process or a `git pull` added. It is read again under the
    /// write lock, which orders appends: a record being appended is never half
    /// seen.
    fn judged(&self) -> Result<Arc<Records>, Error> {
        let Some(log) = &self.log else {
            return Ok(Arc::default());
        };
        if let Some(records) = log.current() {
            return Ok(records);
        }
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let records = log.read()?;
        tx.commit()?;
        Ok(records)
    }

    /// What reading the log skipped: a last line an interrupted write cut
    /// short, a suppression that goes with no judgment.
    pub fn notices(&self) -> Result<Vec<String>, Error> {
        Ok(self.judged()?.notices.clone())
    }

    /// Records what a run saw. Seen findings are inserted or refreshed (a
    /// resolved one is reopened); findings that were open inside the run's
    /// reported paths and rules and are not seen now are resolved, except
    /// where the run could not check; findings of rules the configuration
    /// no longer enables become inactive.
    pub fn record(&mut self, run: &Run) -> Result<(), Error> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = lighthouse_model::now();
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
            return Ok(());
        }
        let open = open_observations(&tx)?;
        for (observed, digest) in run.observed.iter().zip(digests) {
            if open.get(&observed.fingerprint) == Some(&digest) {
                sight(&tx, &observed.fingerprint, run, &now)?;
            } else {
                upsert(&tx, (observed, &digest), run, &now)?;
            }
        }
        resolve_absent(&tx, run, &now)?;
        reconcile_suppressions(&tx, run)?;
        reconcile_inactive(&tx, run, &now)?;
        LastRun::write(&tx, &digest, &now)?;
        tx.commit()?;
        Ok(())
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
        let judged = self.judged()?;
        let standings = Standings::of(&judged.judgments);
        Ok(findings
            .into_iter()
            .filter_map(|f| Some((f.fingerprint.clone(), standings.ruling(f)?)))
            .collect())
    }

    /// The judgment that stands on `finding`, if it was judged.
    pub fn ruling(&self, finding: &FindingRecord) -> Result<Option<Ruling>, Error> {
        Ok(Standings::of(&self.judged()?.judgments).ruling(finding))
    }

    /// The findings matching `filter`, by path and first sighting.
    pub fn list(&self, filter: &Filter) -> Result<Vec<FindingRecord>, Error> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {FINDING_COLUMNS} WHERE (?1 IS NULL OR f.rule = ?1) \
             ORDER BY f.path, f.first_seen, f.fingerprint"
        ))?;
        let judged = self.judged()?;
        let standings = Standings::of(&judged.judgments);
        let rows = stmt.query_map(params![filter.rule], |row| finding_record(row, &standings))?;
        let found: Vec<FindingRecord> = rows.collect::<Result<_, _>>()?;
        Ok(found
            .into_iter()
            .filter(|f| filter.status.includes(f))
            .collect())
    }

    /// The finding whose fingerprint is, or uniquely starts with, `fingerprint`.
    pub fn finding(&self, fingerprint: &str) -> Result<FindingRecord, Error> {
        let judged = self.judged()?;
        load_finding(&self.conn, &judged, fingerprint)
    }

    /// The judgments on a finding, oldest first. The finding need not have
    /// been seen on this machine: a judgment from the judgment log is enough.
    pub fn history(&self, fingerprint: &str) -> Result<Vec<JudgmentRecord>, Error> {
        let judged = self.judged()?;
        let full = expand(&self.conn, &judged, fingerprint)?;
        Ok(judged
            .judgments
            .iter()
            .filter(|j| j.spec.fingerprint == full)
            .cloned()
            .collect())
    }

    /// Appends a judgment, and the suppression that goes with it, to the
    /// judgment log. The finding is read inside the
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
        let judged = match &self.log {
            Some(log) => log.read()?,
            None => Arc::default(),
        };
        let finding = load_finding(&tx, &judged, &review.fingerprint)?;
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
        if let Some(log) = &self.log {
            let lines = std::iter::once(log::line(&record.id, record.spec.clone()))
                .chain(
                    record
                        .suppressions
                        .iter()
                        .map(|s| log::line(&s.id, s.spec.clone())),
                )
                .collect::<Result<Vec<_>, _>>()?;
            log.append(judged, &record, &lines)?;
        }
        tx.commit()?;
        Ok(Resolved { record, finding })
    }

    /// Appends a revision of its rule on top of the latest in the log, under
    /// the write lock, and returns its id.
    pub fn append_revision(&mut self, mut spec: RevisionSpec) -> Result<String, Error> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let records = match &self.log {
            Some(log) => log.read()?,
            None => Arc::default(),
        };
        spec.parent = records.latest(&spec.rule).map(|latest| latest.id.clone());
        let id = log::id_of(&spec)?;
        if let Some(log) = &self.log {
            log::append(&log.path, &[log::line(&id, spec)?])?;
        }
        tx.commit()?;
        Ok(id)
    }

    /// Removes the suppression records of `fingerprints` from the judgment
    /// log: the suppression now lives in the code. The judgments stay.
    /// Returns how many records were removed.
    pub fn retire_suppressions(&mut self, fingerprints: &BTreeSet<String>) -> Result<usize, Error> {
        let Some(log) = &self.log else {
            return Ok(0);
        };
        // The log is rewritten: no judgment may be appended meanwhile.
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let dropped = log::drop_suppressions(&log.path, fingerprints)?;
        tx.commit()?;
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
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Read under the lock: a judgment made until now keeps its finding.
        let judged = match &self.log {
            Some(log) => log.read()?,
            None => Arc::default(),
        };
        let judged: BTreeSet<&str> = judged
            .judgments
            .iter()
            .map(|j| j.spec.fingerprint.as_str())
            .collect();
        let gone: Vec<String> = tx
            .prepare(&format!(
                "SELECT fingerprint FROM findings \
                 WHERE (resolved_at IS NOT NULL OR inactive_at IS NOT NULL) {age}"
            ))?
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut deleted = 0;
        let mut delete = tx.prepare("DELETE FROM findings WHERE fingerprint = ?1")?;
        for fingerprint in gone.iter().filter(|f| !judged.contains(f.as_str())) {
            deleted += delete.execute(params![fingerprint])?;
        }
        drop(delete);
        tx.execute(
            "DELETE FROM sightings WHERE fingerprint NOT IN (SELECT fingerprint FROM findings)",
            [],
        )?;
        tx.commit()?;
        Ok(deleted)
    }
}

/// The quality store of one project. Findings and their sightings live in a
/// SQLite file that is a local cache; judgments and suppressions live in the
/// committed judgment log, which the store reads, so that anyone with the log
/// reaches the same standings. Safe to share between processes.
pub struct Store {
    conn: Connection,
    log: Option<Log>,
}

/// The judgment log of a store, with what was last read of it.
struct Log {
    path: PathBuf,
    read: RefCell<Option<Read>>,
}

/// What a read of the log found, and when the file was so.
struct Read {
    stamp: Stamp,
    /// When the file was read; `None` after a write of this store.
    at: Option<SystemTime>,
    records: Arc<Records>,
}

/// The size and modification time of the log; `None` when there is no log.
#[derive(PartialEq)]
struct Stamp(Option<(u64, SystemTime)>);

impl Log {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            read: RefCell::default(),
        }
    }

    /// The records last read, if the file still holds what they were read
    /// from.
    fn current(&self) -> Option<Arc<Records>> {
        let read = self.read.borrow();
        let read = read.as_ref()?;
        read.covers(&Stamp::of(&self.path)).then(|| {
            log::tell(&read.records.notices);
            Arc::clone(&read.records)
        })
    }

    /// The records as the file has them now, its judgments oldest first. The
    /// caller holds the write lock.
    fn read(&self) -> Result<Arc<Records>, Error> {
        if let Some(records) = self.current() {
            return Ok(records);
        }
        // Freed first: two copies of a long log need not be held at once.
        self.read.take();
        let stamp = Stamp::of(&self.path);
        let mut records = log::read(&self.path)?;
        records.judgments.sort_by(|a, b| {
            (&a.spec.generated_at_time, &a.id).cmp(&(&b.spec.generated_at_time, &b.id))
        });
        let records = Arc::new(records);
        *self.read.borrow_mut() = Some(Read {
            stamp,
            at: Some(SystemTime::now()),
            records: Arc::clone(&records),
        });
        Ok(records)
    }

    /// Appends the judgment `record` as `lines` and adds it to `records`,
    /// which `read` just returned, so that a batch does not read the log
    /// back after each of its own judgments. The caller holds the write
    /// lock.
    fn append(
        &self,
        mut records: Arc<Records>,
        record: &JudgmentRecord,
        lines: &[String],
    ) -> Result<(), Error> {
        log::append(&self.path, lines)?;
        let Some(before) = self.read.take() else {
            return Ok(());
        };
        let added: usize = lines.iter().map(|line| line.len() + 1).sum();
        let now = Stamp::of(&self.path);
        // The log is read again if it grew by more or less than these lines,
        // as after a `git pull` meanwhile, or if the reader skipped something
        // that may be gone now.
        if now.len() == before.stamp.len() + added as u64 && records.notices.is_empty() {
            drop(before);
            let judgments = &mut Arc::make_mut(&mut records).judgments;
            if judgments.iter().all(|j| j.id != record.id) {
                let at = judgments.partition_point(|j| {
                    (&j.spec.generated_at_time, &j.id)
                        <= (&record.spec.generated_at_time, &record.id)
                });
                judgments.insert(at, record.clone());
            }
            *self.read.borrow_mut() = Some(Read {
                stamp: now,
                at: None,
                records,
            });
        }
        Ok(())
    }
}

impl Read {
    /// Whether the log as `now` has it is the one that was read: the same
    /// stamp, written long enough before the read to be told from a write
    /// that came after it, or left by a write of this store.
    fn covers(&self, now: &Stamp) -> bool {
        let settled = self.stamp.0.is_none_or(|(_, modified)| {
            self.at
                .is_none_or(|at| at.duration_since(modified).is_ok_and(|age| age > RACY))
        });
        settled && self.stamp == *now
    }
}

impl Stamp {
    /// The size of the log, nothing if there is none.
    fn len(&self) -> u64 {
        self.0.map_or(0, |(len, _)| len)
    }

    fn of(log: &Path) -> Self {
        Self(
            fs::metadata(log)
                .ok()
                .and_then(|meta| Some((meta.len(), meta.modified().ok()?))),
        )
    }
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
) -> Result<(), Error> {
    // A run that could not ask leaves what one that could saw of an open
    // finding.
    if observed.route == Route::Refused {
        let open: Option<bool> = tx
            .prepare_cached("SELECT resolved_at IS NULL FROM findings WHERE fingerprint = ?1")?
            .query_row(params![observed.fingerprint], |row| row.get(0))
            .optional()?;
        if open == Some(true) {
            return sight(tx, &observed.fingerprint, run, now);
        }
    }
    tx.prepare_cached(
        "INSERT INTO findings (fingerprint, rule, rule_uid, severity, authored_severity, path, locator, symbol, \
             first_seen, last_message, last_evidence, last_attributes, last_params, \
             lighthouse_version, catalog_version, meaning_version, \
             check_revision, model_version, rule_hash, observation, by_model) \
         VALUES (:fingerprint, :rule, :rule_uid, :severity, :authored, :path, :locator, :symbol, :now, \
             :message, :evidence, :attributes, :params, :version, :catalog, \
             :meaning_version, :check_revision, :model_version, :rule_hash, :observation, :by_model) \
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
             rule_hash = excluded.rule_hash, \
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
            ":observation": digest,
            ":by_model": observed.route != Route::Check,
        },
    )?;
    sight(tx, &observed.fingerprint, run, now)
}

fn resolve_absent(tx: &Transaction, run: &Run, now: &str) -> Result<(), Error> {
    if run.unchecked == Unchecked::Everything {
        return Ok(());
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
    Ok(())
}

/// Writes that `suppression` allows the finding `fingerprint`.
fn put_suppression(
    tx: &Transaction,
    fingerprint: &str,
    suppression: &Suppression,
) -> Result<(), Error> {
    tx.prepare_cached(
        "INSERT OR REPLACE INTO suppressions (fingerprint, kind, file, line, justification) \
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

/// Makes the suppressions hold what the run saw: those of the findings it saw
/// are replaced by the directives it found, and a finding no longer open has
/// none.
fn reconcile_suppressions(tx: &Transaction, run: &Run) -> Result<(), Error> {
    let mut clear = tx.prepare_cached("DELETE FROM suppressions WHERE fingerprint = ?1")?;
    for observed in &run.observed {
        clear.execute(params![observed.fingerprint])?;
        if let Some(suppression) = &observed.suppression {
            put_suppression(tx, &observed.fingerprint, suppression)?;
        }
    }
    tx.execute(
        "DELETE FROM suppressions WHERE fingerprint IN \
         (SELECT fingerprint FROM findings WHERE resolved_at IS NOT NULL)",
        [],
    )?;
    Ok(())
}

/// Marks open findings of rules the configuration no longer enables as
/// inactive, and clears the mark of those whose rule is enabled again.
fn reconcile_inactive(tx: &Transaction, run: &Run, now: &str) -> Result<(), Error> {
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
    for entry in candidates {
        let (fingerprint, rule, inactive) = entry?;
        let active = run.active.contains(&rule);
        if active == inactive {
            let value = (!active).then_some(now);
            tx.execute(
                "UPDATE findings SET inactive_at = ?2 WHERE fingerprint = ?1",
                params![fingerprint, value],
            )?;
        }
    }
    Ok(())
}
