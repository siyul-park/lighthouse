use std::{fmt, path::Path};

use lighthouse_model::{
    Attribution, Diagnostic, Judgment, Severity, SuppressionKind, evidence_digest, slashed,
};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{Value, json};

use crate::JudgmentEvent;

/// A finding as the current run saw it: what the judgments on its fingerprint
/// are compared with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subject {
    pub fingerprint: String,
    pub authored_severity: Severity,
    pub meaning_version: Option<String>,
    pub evidence_digest: String,
}

/// What one analysis run saw and what it covered. Findings absent from
/// `observed` are resolved only inside `reported` and `ran`, and not where
/// the run `unchecked` something.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    /// Every finding of the report scope, suppressed ones included.
    pub observed: Vec<Observed>,
    /// Project-relative paths whose findings the run reports: a file or a
    /// directory prefix; the empty path is everything.
    pub reported: Vec<String>,
    /// The rules that ran.
    pub ran: Vec<String>,
    /// Every rule the configuration enables; remembered findings of any
    /// other rule become inactive.
    pub active: Vec<String>,
    pub unchecked: Unchecked,
    /// The commit and whether the working tree differed from it.
    pub commit: Option<String>,
    pub dirty: bool,
    pub catalog_version: Option<String>,
    pub lighthouse_version: String,
}

/// What a run could not check, and therefore cannot say was fixed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unchecked {
    Nothing,
    /// Directories (project-relative, `/`-separated) holding files that could
    /// not be analyzed; findings under them are left as they are.
    Paths(Vec<String>),
    /// A gap that cannot be placed, such as a language provider that failed.
    Everything,
}

impl Unchecked {
    /// Whether the run could not check the file at `path`.
    pub(crate) fn covers(&self, path: &str) -> bool {
        match self {
            Self::Nothing => false,
            Self::Everything => true,
            Self::Paths(dirs) => dirs.iter().any(|dir| Path::new(path).starts_with(dir)),
        }
    }
}

/// One finding as a run saw it. The locator and evidence are JSON so that
/// artifacts other than source code fit the same record.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Observed {
    pub fingerprint: String,
    pub rule: String,
    /// The uid of the finding's rule, when the catalog gave it one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule_uid: Option<String>,
    pub severity: Severity,
    /// The severity its rule authored: what decides whether a judgment may
    /// hide the finding. For a rule without a rule, the severity it
    /// reported.
    pub authored_severity: Severity,
    /// The artifact, project-relative with `/` separators.
    pub path: String,
    /// Where in the artifact: `{"span": {"start": {"line", "col"}, "end": ...}}`
    /// for text.
    pub locator: Value,
    pub symbol: Option<String>,
    pub message: String,
    pub evidence: Value,
    /// What the analysis knew about the subject: language, symbol shape,
    /// measures. Frozen into a judgment's feature snapshot.
    pub attributes: Value,
    /// The params the rule ran with, defaults included.
    pub params: Value,
    /// Hash of what the rule means; judgments expire when it moves.
    pub meaning_version: Option<String>,
    /// Hash of how the rule is checked. Recorded, never compared to
    /// expire a judgment; a record does not show it.
    #[serde(skip)]
    pub check_revision: Option<String>,
    /// The model that decided the finding and the version of its program
    /// (`provider/model@hash`). Recorded, never compared to expire a judgment.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_version: Option<String>,
    /// Hash of the whole rule definition, wording and examples included;
    /// a record does not show it.
    #[serde(skip)]
    pub rule_hash: Option<String>,
    /// Set when a directive in the code allows the finding: the run saw it,
    /// and the directive kept it out of the report.
    #[serde(skip)]
    pub allowance: Option<Allowance>,
}

/// What allows a finding, other than a judgment: the directive in the code
/// that suppresses it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Allowance {
    pub kind: SuppressionKind,
    /// The file of the directive and its line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    pub justification: String,
}

impl Observed {
    /// The record of a diagnostic, with the attributes the analysis gathered for
    /// it. The rule's uid, params and versions start unknown; set them
    /// directly.
    pub fn from_diagnostic(diagnostic: &Diagnostic, attributes: Value) -> Self {
        Self {
            fingerprint: diagnostic.fingerprint.as_str().to_owned(),
            rule: diagnostic.rule_id.clone(),
            rule_uid: None,
            severity: diagnostic.severity,
            authored_severity: diagnostic.severity,
            path: slashed(&diagnostic.file),
            locator: json!({ "span": diagnostic.span }),
            symbol: diagnostic.symbol.clone(),
            message: diagnostic.message.clone(),
            evidence: diagnostic.evidence.clone(),
            attributes,
            params: json!({}),
            meaning_version: None,
            check_revision: None,
            model_version: diagnostic.model_version.clone(),
            rule_hash: None,
            allowance: None,
        }
    }

    /// The finding as a judgment is compared with it.
    pub fn subject(&self) -> Subject {
        Subject {
            fingerprint: self.fingerprint.clone(),
            authored_severity: self.authored_severity,
            meaning_version: self.meaning_version.clone(),
            evidence_digest: self.evidence_digest(),
        }
    }

    /// Identifies the evidence for as long as it says the same thing: a hash
    /// of its normalized values.
    pub fn evidence_digest(&self) -> String {
        evidence_digest(&self.evidence)
    }
}

/// What recording a run changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RunSummary {
    pub opened: usize,
    pub reopened: usize,
    pub resolved: usize,
    pub deactivated: usize,
}

/// What a listing selects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    pub rule: Option<String>,
    pub status: StatusFilter,
}

/// Which findings a listing includes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusFilter {
    /// Still reported: not resolved, inactive or kept out by a judgment.
    Open,
    /// Kept out of reports by their latest judgment.
    Suppressed,
    /// Judged `notApplicable`: the rule should be narrowed.
    Narrowing,
    /// A suppression proposed and awaiting `review accept`.
    Proposed,
    /// Of a rule the configuration no longer enables.
    Inactive,
    /// No longer reported by a complete run.
    Resolved,
    All,
}

impl StatusFilter {
    /// Whether a finding belongs to a listing of this status.
    pub(crate) fn includes(self, finding: &FindingRecord) -> bool {
        let hidden = matches!(
            finding.standing,
            Some(Standing::Suppressed | Standing::Allowed)
        );
        match self {
            Self::Open => finding.resolved_at.is_none() && finding.inactive_at.is_none() && !hidden,
            Self::Suppressed => hidden,
            Self::Proposed => finding.proposal.is_some() && !hidden,
            Self::Narrowing => hidden && finding.narrowing,
            Self::Inactive => finding.inactive_at.is_some() && !hidden,
            Self::Resolved => finding.resolved_at.is_some(),
            Self::All => true,
        }
    }
}

/// The judgment that stands on a finding, and what it does to it now.
#[derive(Debug, Clone, PartialEq)]
pub struct Ruling {
    pub standing: Standing,
    /// The judgment that stands: the strongest, not always the latest.
    pub event: JudgmentEvent,
    /// The justification of the suppression that goes with it, if any.
    pub justification: Option<String>,
    /// The suppression proposed with it, if it awaits review.
    pub proposal: Option<Proposed>,
}

/// A suppression an agent proposed and nobody accepted yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Proposed {
    pub by: Attribution,
    pub justification: String,
}

/// What the latest judgment does to a finding now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Standing {
    /// The finding stays out of reports.
    Suppressed,
    /// A directive in the code allows the finding; the [`Allowance`] says
    /// which.
    Allowed,
    /// The finding is judged and stays in the report (`fail` with no
    /// suppression).
    Judged,
    /// The rule's meaning changed since the judgment: ask again.
    RuleChanged,
    /// The finding's evidence changed since the judgment: ask again.
    EvidenceChanged,
    /// Errors are definitive: no judgment hides them, whatever level they
    /// are configured at.
    Unsuppressible,
}

impl Standing {
    /// The text the standing is stored as.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Suppressed => "suppressed",
            Self::Allowed => "allowed",
            Self::Judged => "judged",
            Self::RuleChanged => "rule-changed",
            Self::EvidenceChanged => "evidence-changed",
            Self::Unsuppressible => "unsuppressible",
        }
    }

    /// Whether the judgment still stands for the finding: it neither expired
    /// nor was refused.
    pub fn stands(self) -> bool {
        matches!(self, Self::Suppressed | Self::Allowed | Self::Judged)
    }
}

/// A judgment to record. `fingerprint` may be an unambiguous prefix.
#[derive(Debug, Clone, PartialEq)]
pub struct NewJudgment {
    pub fingerprint: String,
    pub judgment: Judgment,
    /// Why, written for the next reader.
    pub reason: Option<String>,
    /// The justification of an external suppression recorded with a `fail`.
    pub suppress: Option<String>,
    /// The suppression is a proposal, `underReview` until someone accepts it.
    pub proposed: bool,
    pub attribution: Attribution,
    /// The commit the judged code was at, when known.
    pub commit: Option<String>,
    /// Refuse the judgment unless the finding's last sighting is this one.
    pub expect_seen: Option<String>,
    pub lighthouse_version: String,
}

/// What a judgment records about the rule beyond the finding: the versions
/// of the rule it judged and its scope.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Versions {
    /// The uid of the finding's rule, when it differs from what the
    /// finding was recorded with.
    pub rule_uid: Option<String>,
    /// Meaning version of the rule, which decides when the judgment expires.
    pub meaning_version: Option<String>,
    /// How the rule was checked; recorded, never expires the judgment.
    pub check_revision: Option<String>,
    /// Hash of the whole rule definition.
    pub rule_hash: Option<String>,
    pub catalog_version: Option<String>,
    /// The rule's scope (`symbol`, `file`, ...).
    pub scope: Option<String>,
}

/// A recorded judgment with the finding as the judgment saw it.
#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    pub event: JudgmentEvent,
    pub finding: FindingRecord,
}

/// A finding as stored: its latest sighting, its history and its standing.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FindingRecord {
    /// The latest sighting.
    #[serde(flatten)]
    pub observed: Observed,
    pub first_seen: String,
    pub last_seen: String,
    /// Set when a complete run no longer reported the finding.
    pub resolved_at: Option<String>,
    /// Set when the configuration no longer enables the finding's rule.
    pub inactive_at: Option<String>,
    pub state: State,
    /// How many times it came back after being resolved.
    pub reopened: u32,
    /// Commit and cleanliness of the working tree at the last sighting.
    pub commit: Option<String>,
    pub dirty: Option<bool>,
    pub lighthouse_version: Option<String>,
    pub catalog_version: Option<String>,
    /// The latest judgment, if the finding was judged.
    pub judgment: Option<Judgment>,
    /// What that judgment does to the finding now.
    pub standing: Option<Standing>,
    /// The justification of the suppression that goes with the judgment.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub justification: Option<String>,
    /// The suppression an agent proposed that awaits review.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proposal: Option<Proposed>,
    /// The directive that allows the finding, as the last run saw it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowance: Option<Allowance>,
    /// The judgment said the rule does not apply here.
    pub narrowing: bool,
}

impl std::ops::Deref for FindingRecord {
    type Target = Observed;

    fn deref(&self) -> &Observed {
        &self.observed
    }
}

impl FindingRecord {
    /// Whether the finding asks for review: its rule authored `warn` or
    /// `info`, and no judgment stands for it.
    pub fn needs_review(&self) -> bool {
        self.authored_severity
            .needs_review(self.standing.is_some_and(Standing::stands))
    }

    /// The line the finding starts at; 0 when its locator has no span.
    pub fn line(&self) -> u32 {
        self.position("line")
    }

    /// The column the finding starts at; 0 when its locator has no span.
    pub fn col(&self) -> u32 {
        self.position("col")
    }

    fn position(&self, key: &str) -> u32 {
        self.locator["span"]["start"][key]
            .as_u64()
            .map_or(0, |n| n as u32)
    }
}

/// Where a finding is in its life; a judgment that hides it wins over the
/// rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Open,
    Resolved,
    Inactive,
    Suppressed,
}

impl fmt::Display for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Open => "open",
            Self::Resolved => "resolved",
            Self::Inactive => "inactive",
            Self::Suppressed => "suppressed",
        })
    }
}
