//! The quality store as `check` uses it: record what a run saw, then keep out
//! of the report the findings that judgments hide.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use lighthouse_engine as engine;
use lighthouse_model::{
    Diagnostic, Fingerprint, Incomplete, Judgment, Suppressed, Suppression, slashed,
};
use lighthouse_report::deciding_severity;
use lighthouse_spec::{Catalog, Rule};
use lighthouse_store::{Observed, Ruling, Run, Standing, Store, Unchecked, Versions};
use serde_json::{Value, json};

use crate::git;

/// What the store decided about a run's findings.
#[derive(Default)]
pub struct Remembered {
    /// Findings left out of the report by a judgment.
    pub suppressed: usize,
    /// The ones among them that a `fail` with an external suppression keeps in
    /// place: a report that lists suppressions lists these.
    pub suppressions: Vec<Suppressed>,
    /// Findings a judgment stands for and that stay in the report: they no
    /// longer ask for review.
    pub judged: BTreeSet<Fingerprint>,
    /// Why a finding is reported although a judgment was recorded on it.
    pub notes: BTreeMap<Fingerprint, String>,
    /// What the user should know about how the store was used.
    pub notices: Vec<String>,
    /// The store holds the run, so a judgment can name its findings.
    pub recorded: bool,
}

impl Remembered {
    /// What of `found` is reported under `rulings`, noting what the judgments
    /// did to it.
    fn apply(
        &mut self,
        rulings: &BTreeMap<String, Ruling>,
        found: Vec<Diagnostic>,
    ) -> Vec<Diagnostic> {
        let mut kept = Vec::with_capacity(found.len());
        for d in found {
            let Some(ruling) = rulings.get(d.fingerprint.as_str()) else {
                kept.push(d);
                continue;
            };
            match ruling.standing {
                Standing::Suppressed => {
                    self.suppressed += 1;
                    if let Some(justification) = &ruling.justification {
                        self.suppressions.push(Suppressed {
                            diagnostic: d,
                            suppression: Suppression::external(justification.clone()),
                        });
                    }
                }
                Standing::Judged => {
                    self.judged.insert(d.fingerprint.clone());
                    if let Some(proposal) = &ruling.proposal {
                        self.notes.insert(
                            d.fingerprint.clone(),
                            format!(
                                "suppression proposed by {}, awaiting review (`lighthouse review accept`)",
                                crate::review::who(&proposal.by)
                            ),
                        );
                    }
                    kept.push(d);
                }
                _ => {
                    if let Some(note) = note(ruling.standing, ruling.record.spec.judgment) {
                        self.notes.insert(d.fingerprint.clone(), note);
                    }
                    kept.push(d);
                }
            }
        }
        kept
    }

    /// Says what the judgments did to the report.
    fn announce(&mut self) {
        if self.suppressed > 0 {
            self.notices.push(format!(
                "{} finding(s) kept out of the report by judgments (`lighthouse review list --status suppressed`)",
                self.suppressed
            ));
        }
        let count = |text: &str| self.notes.values().filter(|n| n.contains(text)).count();
        let mut expired = Vec::new();
        for (text, what) in [
            ("rule changed", "judgment expired: rule changed"),
            ("evidence changed", "judgment expired: evidence changed"),
            (
                "definitive",
                "judged error(s) stay reported: errors are definitive and no judgment hides them; fix the code",
            ),
        ] {
            let found = count(text);
            if found > 0 {
                expired.push(format!("{found} finding(s) reported again, {what}"));
            }
        }
        self.notices.extend(expired);
    }
}

/// What the store has to say about a run's findings, with what opening it
/// skipped.
type Rulings = (BTreeMap<String, Ruling>, Vec<String>);

/// The versions of the rules seen so far in a run, by rule id and
/// the language of the finding: the attributes a rule reads compute by
/// language, and so does its check.
#[derive(Default)]
struct Seen(BTreeMap<(String, Option<String>), Versions>);

impl Seen {
    fn of(&mut self, rule: &Rule, language: Option<&str>) -> &Versions {
        self.0
            .entry((rule.id().to_owned(), language.map(str::to_owned)))
            .or_insert_with(|| versions(rule, language))
    }
}

/// What a sighting or a judgment records about `rule` for a finding in
/// `language`; the catalog's own version is the caller's.
pub(crate) fn versions(rule: &Rule, language: Option<&str>) -> Versions {
    Versions {
        rule_uid: rule.uid().map(str::to_owned),
        meaning_version: Some(rule.meaning_version()),
        check_revision: Some(rule.check_revision(language)),
        rule_hash: Some(rule.version()),
        catalog_version: None,
        scope: Some(rule.scope.subject.to_string()),
    }
}

/// Records the run in the project's store and removes from `run` the
/// findings that a judgment hides. A judgment whose rule or
/// evidence changed no longer applies, and an error is never hidden; both stay
/// in the report with a note. A store that cannot be used never fails the
/// check: it is reported, and judgments already recorded are still applied
/// read-only. The store is opened into `kept` when it is not there, and a
/// store already in it is used again, brought up to date with the log.
pub(crate) fn remember(
    root: &Path,
    catalog: &Catalog,
    run: &mut engine::Run,
    kept: &mut Option<Store>,
) -> Remembered {
    let mut remembered = Remembered::default();
    let rulings = match record(root, catalog, run, kept) {
        Ok((rulings, notices)) => {
            remembered.recorded = true;
            remembered.notices.extend(notices);
            rulings
        }
        Err(e) => {
            remembered
                .notices
                .push(format!("findings not recorded: {e}"));
            match read_only(root, catalog, run) {
                Ok((rulings, notices)) => {
                    remembered.notices.extend(notices);
                    rulings
                }
                Err(e) => {
                    remembered.notices.push(format!(
                        "judgments not applied, so findings they hide are reported: {e}"
                    ));
                    BTreeMap::new()
                }
            }
        }
    };
    for found in [&mut run.diagnostics, &mut run.reviews] {
        *found = remembered.apply(&rulings, std::mem::take(found));
    }
    remembered.announce();
    remembered
}

/// Removes from `run` the findings that the committed judgment log hides,
/// without recording anything: for runs that do not use the store but still
/// honor what the team decided. The judgments are matched to the findings of
/// this run, so a clone that holds only the log applies them too. A log that
/// cannot be read is an error, never "nothing to apply".
pub(crate) fn apply_judgments(
    root: &Path,
    catalog: &Catalog,
    run: &mut engine::Run,
) -> Result<usize, lighthouse_store::Error> {
    let (rulings, _) = read_only(root, catalog, run)?;
    let before = run.diagnostics.len() + run.reviews.len();
    for found in [&mut run.diagnostics, &mut run.reviews] {
        found.retain(|d| {
            rulings
                .get(d.fingerprint.as_str())
                .is_none_or(|r| r.standing != Standing::Suppressed)
        });
    }
    Ok(before - run.diagnostics.len() - run.reviews.len())
}

/// Why a finding judged `judgment` with this `standing` is reported anyway;
/// `None` when nothing needs saying.
pub(crate) fn note(standing: Standing, judgment: Judgment) -> Option<String> {
    match standing {
        Standing::Suppressed | Standing::Allowed | Standing::Judged => None,
        Standing::RuleChanged => Some("judgment expired: rule changed".to_owned()),
        Standing::EvidenceChanged => Some("judgment expired: evidence changed".to_owned()),
        Standing::Unsuppressible => Some(format!(
            "judged {judgment} \u{2014} errors are definitive and no judgment hides them; fix the code or suppress it in the code"
        )),
    }
}

/// The suppression of a finding a run suppressed, as the store remembers it:
/// with the file of its directive.
pub(crate) fn suppression(suppressed: &Suppressed) -> Suppression {
    Suppression {
        file: Some(slashed(&suppressed.diagnostic.file)),
        ..suppressed.suppression.clone()
    }
}

fn record(
    root: &Path,
    catalog: &Catalog,
    run: &engine::Run,
    kept: &mut Option<Store>,
) -> Result<Rulings, lighthouse_store::Error> {
    let store = match kept.take() {
        Some(mut store) => {
            store.refresh()?;
            store
        }
        None => Store::open(root)?,
    };
    let store = kept.insert(store);
    let seen = run_of(root, catalog, run);
    store.record(&seen)?;
    Ok((
        store.standings_for(&seen.observed)?,
        store.notices().to_vec(),
    ))
}

/// The judgments already recorded, matched to this run's findings, without
/// recording the run.
fn read_only(
    root: &Path,
    catalog: &Catalog,
    run: &engine::Run,
) -> Result<Rulings, lighthouse_store::Error> {
    let Some(store) = Store::open_existing(root)? else {
        return Ok((BTreeMap::new(), Vec::new()));
    };
    Ok((
        store.standings_for(&observed_all(catalog, run))?,
        store.notices().to_vec(),
    ))
}

/// Every finding of the run and every subject left to review, as the store
/// records them.
fn observed_all(catalog: &Catalog, run: &engine::Run) -> Vec<Observed> {
    let mut seen = Seen::default();
    run.diagnostics
        .iter()
        .chain(&run.reviews)
        .map(|d| observed(d, catalog, run, &mut seen))
        .collect()
}

/// What the store needs to know about a run: its findings with their attributes,
/// params and rule versions, the paths and rules it covered, what it could not
/// check, and where and with which tools it ran.
fn run_of(root: &Path, catalog: &Catalog, run: &engine::Run) -> Run {
    let (commit, dirty) = git::state(root);
    Run {
        observed: observed_with_allowed(catalog, run),
        reported: run.reported.iter().map(|p| slashed(p)).collect(),
        ran: run.ran.clone(),
        unjudged: run.unjudged.clone(),
        active: run.active.clone(),
        unchecked: unchecked(&run.incomplete),
        commit,
        dirty,
        catalog_version: Some(catalog.version().to_owned()),
        lighthouse_version: env!("CARGO_PKG_VERSION").to_owned(),
    }
}

/// Every finding of the run as the store records it, and those a directive
/// in the code allows, with the directive that does.
fn observed_with_allowed(catalog: &Catalog, run: &engine::Run) -> Vec<Observed> {
    let mut seen = Seen::default();
    let mut all = observed_all(catalog, run);
    all.extend(run.suppressed.iter().map(|a| {
        let mut record = observed(&a.diagnostic, catalog, run, &mut seen);
        record.suppression = Some(suppression(a));
        record
    }));
    all
}

fn observed(d: &Diagnostic, catalog: &Catalog, run: &engine::Run, seen: &mut Seen) -> Observed {
    let attributes = run.attributes.get(&d.fingerprint);
    let rule = catalog.rule(&d.rule_id);
    let mut record = Observed::from_diagnostic(d, attributes.cloned().unwrap_or_else(|| json!({})));
    record.authored_severity = deciding_severity(d, rule);
    record.params = params(rule, d, attributes, run);
    let language = attributes
        .and_then(|f| f.get("language"))
        .and_then(Value::as_str);
    if let Some(versions) = rule.map(|d| seen.of(d, language)) {
        record.rule_uid.clone_from(&versions.rule_uid);
        record.meaning_version.clone_from(&versions.meaning_version);
        record.check_revision.clone_from(&versions.check_revision);
        record.rule_hash.clone_from(&versions.rule_hash);
    }
    record
}

/// The params the rule ran with: the configured ones over the rule's
/// defaults for the file's language.
fn params(
    rule: Option<&Rule>,
    d: &Diagnostic,
    attributes: Option<&Value>,
    run: &engine::Run,
) -> Value {
    let configured = run.params.get(&d.fingerprint).cloned().unwrap_or_default();
    let language = attributes
        .and_then(|f| f.get("language"))
        .and_then(Value::as_str);
    match rule.map(|d| d.resolve_params(&configured, language)) {
        Some(Ok(resolved)) => Value::Object(resolved),
        _ => Value::Object(configured),
    }
}

/// Where the run could not check: directories of the files that were not
/// analyzed, or everything when an incomplete part cannot be placed.
fn unchecked(incomplete: &[Incomplete]) -> Unchecked {
    let mut dirs = Vec::new();
    for part in incomplete {
        let Some(path) = &part.path else {
            return Unchecked::Everything;
        };
        let dir = path.parent().map(slashed);
        dirs.push(dir.unwrap_or_default());
    }
    if dirs.is_empty() {
        Unchecked::Nothing
    } else {
        Unchecked::Paths(dirs)
    }
}
