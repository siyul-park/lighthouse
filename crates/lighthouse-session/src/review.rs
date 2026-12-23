//! Judgments: who is judging, which findings wait for one, and recording a
//! judgment on a finding. The store stays behind these functions.

pub use crate::suppress::Placed;
use std::env;
use std::path::Path;

use lighthouse_engine::{
    FixPlan,
    brief::{self, Target},
};
use lighthouse_model::{AgentKind, Attribution, Judgment, Severity, SuppressionKind};
use lighthouse_plugin::FixRule;
use lighthouse_report::{Aim, Detail, FixInfo};
use lighthouse_spec::{Catalog, Rule};
use lighthouse_store::{Filter, Status, Store, Versions};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

use crate::environment::User;
use crate::{
    Fixing, Result, RuleSet, Session, git::user_name, project::catalog_at, rule_set::long_enough,
    why,
};

use crate::suppress;
pub use crate::why::{Hiding, Precedent, Precedents};
pub use lighthouse_spec::{Stage, Step};
pub use lighthouse_store::{
    Allowance, FindingRecord, JudgmentRecord, NewJudgment, Standing, StatusFilter,
    SuppressionRecord,
};

/// A judgment that was recorded, with what the reviewer should know about it:
/// the `ReviewResolve` kind.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Recorded {
    #[serde(rename = "recorded")]
    pub record: JudgmentRecord,
    #[serde(skip)]
    pub finding: FindingRecord,
    pub notices: Vec<String>,
    /// What the judgment does to the finding now.
    pub standing: Option<Standing>,
    /// The catalog could not be read, so rule versions were not recorded.
    pub catalog_error: Option<String>,
    /// Where the suppression of a `fail` went, when it came with one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suppression: Option<Placed>,
}

/// Which remembered findings [`list`] gives.
pub struct Query {
    /// Only these rules: ids or globs over them; empty for all.
    pub rules: Vec<String>,
    pub status: StatusFilter,
    /// Also the findings that are no task: errors, and open ones a judgment
    /// stands for.
    pub all_tiers: bool,
}

/// The remembered findings that wait for review.
#[derive(Default)]
pub struct Listed {
    pub findings: Vec<FindingRecord>,
    /// What opening the store skipped in the log, such as a last line an
    /// interrupted write cut short.
    pub notices: Vec<String>,
}

/// A finding as `review show` gives it: the record, how its fix runs, and the
/// brief for whoever fixes it by hand or with an agent of their own when its
/// fix is absent, `unsafe` or not running (the `Finding` kind).
#[derive(Debug, Serialize, JsonSchema)]
pub struct Shown {
    #[serde(flatten)]
    pub finding: FindingRecord,
    /// What the fix of this finding is told, written as the prompt of an
    /// `agent` run is: the rule, the finding, its scope and how the result
    /// is checked. Present when the descriptor of its rule says `brief`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief: Option<String>,
    /// How the fix of the rule runs here, applied to this finding alone;
    /// absent when the rule has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<FixInfo>,
    /// How the severity of the finding was reached, layer by layer: the
    /// rule's own, then what each project layer that set the level of its
    /// rule here said; the last is the effective one. At full detail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precedence: Option<Vec<Step>>,
    /// The judgment that hides the finding or does not, and why. A finding an
    /// in-source directive allows has no judgment; its `allowance` says which
    /// directive. At full detail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suppressions: Option<Vec<Hiding>>,
    /// The judgments on the other findings of its rule. At full detail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precedents: Option<Precedents>,
}

/// How many findings of a rule each kind of suppression keeps out of the
/// report.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Suppressions {
    /// Allowed by a directive in the code.
    pub in_source: usize,
    /// Kept out by a recorded judgment.
    pub external: usize,
}

/// Who a record is attributed to (PROV `wasAttributedTo`): `spec` is
/// `person`, `person:<id>`, `agent` or `agent:<id>`; without it `default`
/// does. A missing id is the default's when it is of the same kind.
pub fn attribute_to(spec: Option<&str>, default: &Attribution) -> Result<Attribution> {
    let Some(text) = spec else {
        return Ok(default.clone());
    };
    let (kind, id) = match text.split_once(':') {
        Some((kind, id)) => (kind, Some(id)),
        None => (text, None),
    };
    let kind = match kind {
        "person" => AgentKind::Person,
        "agent" => AgentKind::SoftwareAgent,
        other => {
            return Err(
                format!("`{other}` is not person or agent (expected person|agent[:<id>])").into(),
            );
        }
    };
    let id = match id.filter(|id| !id.is_empty()) {
        Some(id) => Some(id.to_owned()),
        None if default.kind == kind => default.id.clone(),
        None => None,
    };
    Ok(Attribution::new(kind, id))
}

/// The person at the keyboard: the name configured for the repository, else
/// `$USER`.
pub fn person(root: &Path) -> Attribution {
    let id = user_name(root).or_else(|| env::var("USER").ok());
    Attribution::new(AgentKind::Person, id.filter(|id| !id.is_empty()))
}

/// The findings the store remembers that match `query`; `None` when no check
/// has recorded anything yet.
pub fn list(root: &Path, query: &Query) -> Result<Option<Listed>> {
    let Some(store) = Store::open_existing(root)? else {
        return Ok(None);
    };
    let named = RuleSet::new(&query.rules)?;
    let found = store.list(&Filter {
        rule: None,
        status: query.status,
    })?;
    Ok(Some(Listed {
        findings: found
            .into_iter()
            .filter(|f| named.matches(&f.rule))
            .filter(|f| query.all_tiers || waits(f, query.status))
            .collect(),
        notices: store.notices().to_vec(),
    }))
}

/// The suppressions of `rule`, as the store remembers them; `None` when no
/// check has recorded anything yet.
pub fn suppressions(root: &Path, rule: &str) -> Result<Option<Suppressions>> {
    let Some(store) = Store::open_existing(root)? else {
        return Ok(None);
    };
    let found = store.list(&Filter {
        rule: Some(rule.to_owned()),
        status: StatusFilter::Suppressed,
    })?;
    let in_source = found
        .iter()
        .filter(|f| {
            f.allowance
                .as_ref()
                .is_some_and(|a| a.kind == SuppressionKind::InSource)
        })
        .count();
    Ok(Some(Suppressions {
        in_source,
        external: found.len() - in_source,
    }))
}

/// The finding whose fingerprint starts with `fingerprint`, as remembered.
pub fn show(root: &Path, fingerprint: &str) -> Result<FindingRecord> {
    long_enough(fingerprint)?;
    Ok(existing_store(root)?.finding(fingerprint)?)
}

/// The finding whose fingerprint starts with `fingerprint`, with how its fix
/// runs and its brief when `session` (the project, if it can be read) knows
/// its rule; at [`Detail::Full`], also why it is as it is.
pub fn show_with_brief(
    root: &Path,
    session: Option<&Session>,
    fingerprint: &str,
    detail: Detail,
) -> Result<Shown> {
    let finding = show(root, fingerprint)?;
    let mut shown = fixed(session, finding)?;
    if detail == Detail::Full {
        let store = existing_store(root)?;
        shown.precedence = Some(why::precedence(session, &shown.finding)?);
        shown.suppressions = Some(why::hiding(&store, &shown.finding)?);
        shown.precedents = Some(why::precedents(&store, &shown.finding)?);
    }
    Ok(shown)
}

/// Every judgment recorded on a finding, oldest first.
pub fn history(root: &Path, fingerprint: &str) -> Result<Vec<JudgmentRecord>> {
    long_enough(fingerprint)?;
    Ok(existing_store(root)?.history(fingerprint)?)
}

/// Deletes the resolved and inactive findings nobody judged, only those that
/// have been for `older_than` days when given; returns how many.
pub fn prune(root: &Path, older_than: Option<u32>) -> Result<usize> {
    Ok(existing_store(root)?.prune(older_than)?)
}

/// Records the judgment, stamping it with the versions of the finding's
/// rule when the catalog can be read; a broken catalog is reported, not
/// fatal.
pub fn resolve(root: &Path, user: &User, review: &NewJudgment) -> Result<Recorded> {
    long_enough(&review.fingerprint)?;
    resolve_all(root, user, std::slice::from_ref(review))?.remove(0)
}

/// Records the judgment like [`resolve`], and puts the suppression that goes
/// with a `fail` where the finding is. A person's `--suppress` is written as
/// a directive in the code when the target holds one and the write verifies,
/// and recorded in the judgment log otherwise, the answer saying which and
/// why. An agent's is a proposal: recorded `underReview`, hiding nothing,
/// until someone else accepts it with [`accept`]. `session` is needed when
/// there is a directive to write.
pub fn resolve_placed(
    root: &Path,
    user: &User,
    session: Option<&Session>,
    review: &NewJudgment,
) -> Result<Recorded> {
    if review.suppress.is_none() {
        return resolve(root, user, review);
    }
    let proposes =
        review.judgment == Judgment::Fail && review.attribution.kind == AgentKind::SoftwareAgent;
    if proposes {
        let mut recorded = resolve(
            root,
            user,
            &NewJudgment {
                proposed: true,
                ..review.clone()
            },
        )?;
        recorded.suppression = Some(Placed::proposal());
        return Ok(recorded);
    }
    settle(root, user, session, review)
}

/// Refuses an agent that names no id: whoever stands behind a suppression
/// is someone `--attributed-to` names.
pub(crate) fn named(by: &Attribution, what: &str) -> Result<()> {
    if by.kind == AgentKind::SoftwareAgent && by.id.is_none() {
        return Err(
            format!("an agent must name itself to {what} (`--attributed-to agent:<id>`)").into(),
        );
    }
    Ok(())
}

/// Accepts the suppression an agent proposed for the finding `review` names:
/// a `fail` by the acceptor, with the proposed justification, placed like a
/// person's: written in the code when the target holds a directive, else
/// recorded as an accepted external suppression. The proposer cannot accept
/// its own proposal, and an agent that names no id cannot accept at all, so
/// that a second reviewer is always someone else.
pub fn accept(root: &Path, session: &Session, review: &NewJudgment) -> Result<Recorded> {
    long_enough(&review.fingerprint)?;
    let by = &review.attribution;
    named(by, "accept a suppression")?;
    let finding = show(root, &review.fingerprint)?;
    let fingerprint = finding.fingerprint.clone();
    let proposal = finding.proposal.clone().ok_or_else(|| {
        format!("no suppression is proposed for {fingerprint}: it is not awaiting review")
    })?;
    if proposal.by.kind == by.kind && proposal.by.id == by.id {
        return Err(format!(
            "{} proposed this suppression and cannot accept it: another reviewer must (`--attributed-to` names who)",
            who(&proposal.by)
        )
        .into());
    }
    settle(
        root,
        &session.user,
        Some(session),
        &NewJudgment {
            judgment: Judgment::Fail,
            suppress: Some(proposal.justification),
            proposed: false,
            fingerprint,
            ..review.clone()
        },
    )
}

/// An attribution as `--attributed-to` writes it.
pub fn who(by: &Attribution) -> String {
    let kind = match by.kind {
        AgentKind::Person => "person",
        AgentKind::SoftwareAgent => "agent",
    };
    match &by.id {
        Some(id) => format!("{kind}:{id}"),
        None => kind.to_owned(),
    }
}

/// Records the judgments one after the other, opening the store and reading
/// the catalog once. Each judgment succeeds or fails by itself.
pub fn resolve_all(
    root: &Path,
    user: &User,
    reviews: &[NewJudgment],
) -> Result<Vec<Result<Recorded>>> {
    let mut store = existing_store(root)?;
    let (catalog, catalog_error) = match catalog_at(root, user) {
        Ok(catalog) => (Some(catalog), None),
        Err(e) => (None, Some(e.to_string())),
    };
    let record = |store: &mut Store, review: &NewJudgment| -> Result<Recorded> {
        let resolved = store.resolve(review, |finding| stamp(catalog.as_ref(), finding))?;
        let standing = store.finding(&resolved.record.spec.fingerprint)?.standing;
        Ok(Recorded {
            notices: notices(&resolved.finding),
            record: resolved.record,
            finding: resolved.finding,
            standing,
            catalog_error: catalog_error.clone(),
            suppression: None,
        })
    };
    Ok(reviews
        .iter()
        .map(|review| record(&mut store, review))
        .collect())
}

/// Places the accepted suppression of a `fail` and records the judgment: the
/// directive when it can be written (the judgment is then alone), else the
/// external suppression with it.
fn settle(
    root: &Path,
    user: &User,
    session: Option<&Session>,
    review: &NewJudgment,
) -> Result<Recorded> {
    let why = review.suppress.as_deref().unwrap_or_default();
    long_enough(&review.fingerprint)?;
    let (placed, allowed) = if review.judgment == Judgment::Fail {
        let session = session.ok_or("placing a suppression needs the project's session")?;
        let finding = show(root, &review.fingerprint)?;
        suppress::place(session, &finding, why)?
    } else {
        (Placed::external(None), Vec::new())
    };
    let recorded = NewJudgment {
        suppress: (placed.kind == SuppressionKind::External).then(|| why.to_owned()),
        ..review.clone()
    };
    let mut recorded = resolve(root, user, &recorded)?;
    // Last: what the store remembers of the directive is a cache, and writing
    // it may fail without the code and the log disagreeing.
    if placed.kind == SuppressionKind::InSource {
        suppress::remember_allowed(root, &allowed)?;
        recorded.standing = show(root, &recorded.record.spec.fingerprint)?.standing;
    }
    recorded.suppression = Some(placed);
    Ok(recorded)
}

/// `finding` with how its fix runs and its brief.
fn fixed(session: Option<&Session>, finding: FindingRecord) -> Result<Shown> {
    let Some((session, rule)) = session.and_then(|s| Some((s, s.catalog.rule(&finding.rule)?)))
    else {
        return Ok(Shown {
            finding,
            brief: None,
            fix: None,
            precedence: None,
            suppressions: None,
            precedents: None,
        });
    };
    let fingerprints = [finding.fingerprint.as_str()];
    let described = Fixing::of(session)?.describe(rule, Aim::Findings(&fingerprints));
    let brief = match &described {
        Some(descriptor) if descriptor.brief => Some(brief_of(session, rule, &finding)?),
        _ => None,
    };
    Ok(Shown {
        finding,
        brief,
        fix: described.and_then(|descriptor| descriptor.fix),
        precedence: None,
        suppressions: None,
        precedents: None,
    })
}

/// The brief for fixing `finding` by `rule`.
fn brief_of(session: &Session, rule: &Rule, finding: &FindingRecord) -> Result<String> {
    let told = FixRule {
        id: rule.id().to_owned(),
        requirement: rule.requirement.clone(),
        context: rule.context.clone(),
    };
    // `primary_fix()` stands for the rule as a whole: the review is of the rule, not of a language.
    let target = Target {
        rule: &told,
        instruction: rule.primary_fix().and_then(|fix| fix.kind.block().prompt()),
        examples: brief::examples_for(&rule.examples),
        scope: rule
            .primary_fix()
            .map_or(session.config.fix().scope, |fix| {
                fix.scope(session.config.fix().scope)
            }),
        message: &finding.message,
        evidence: &finding.evidence,
        place: format!("{}:{}:{}", finding.path, finding.line(), finding.col()),
    };
    let plan = FixPlan::from_catalog(&session.catalog);
    let active = crate::active_rules(session)?;
    let tools: Vec<&str> = brief::safe_fixes(&plan, None)
        .into_iter()
        .filter(|id| active.contains(*id))
        .collect();
    Ok(brief::brief(&[target], &tools, None))
}

/// Whether a finding is a task of a listing: among the open ones, those that
/// ask for review; in any other status, those of rules that did not
/// author an error, judged or not.
fn waits(finding: &FindingRecord, status: StatusFilter) -> bool {
    if status == StatusFilter::Open {
        finding.needs_review()
    } else if finding.allowance.is_some() {
        true
    } else {
        finding.authored_severity != Severity::Error
    }
}

/// The store, which must already exist: nothing is remembered before a check.
fn existing_store(root: &Path) -> Result<Store> {
    Store::open_existing(root)?
        .ok_or_else(|| "no findings recorded yet (run `lighthouse check`)".into())
}

fn stamp(catalog: Option<&Catalog>, finding: &FindingRecord) -> Versions {
    let Some(catalog) = catalog else {
        return Versions::default();
    };
    let language = finding.attributes.get("language").and_then(Value::as_str);
    let rule = catalog.rule(&finding.rule);
    Versions {
        catalog_version: Some(catalog.version().to_owned()),
        ..rule.map_or_else(Versions::default, |rule| {
            crate::findings::versions(rule, language)
        })
    }
}

/// What the reviewer should know about the finding they just judged.
fn notices(finding: &FindingRecord) -> Vec<String> {
    let mut notices = Vec::new();
    match finding.state {
        Status::Resolved => notices.push(
            "the finding was already resolved: no complete run reports it any more, so the judgment only matters if it comes back".to_owned(),
        ),
        Status::Inactive => notices.push(
            "the finding's rule is no longer enabled by the configuration".to_owned(),
        ),
        Status::Open | Status::Suppressed => {}
    }
    if finding.attributes.get("ordinal") == Some(&Value::Bool(true)) {
        notices.push(
            "this finding's identity rests on its position among identical findings, so the judgment may stop matching when one of them is added or removed".to_owned(),
        );
    }
    notices
}
