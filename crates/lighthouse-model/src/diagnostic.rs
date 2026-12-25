use crate::vocabulary;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use lighthouse_protocol::hash::{Hasher, short_digest};

use crate::{Span, slashed, squash};

vocabulary!(Severity, "severity" {
    Error => "error",
    Warn => "warn",
    Info => "info",
});

impl Severity {
    /// Whether a finding of a rule that authored this severity asks for
    /// review: the check is not deterministic (an `error` is definitive: only a
    /// suppression waives it) and nobody has judged the finding yet.
    pub fn needs_review(self, judged: bool) -> bool {
        self != Self::Error && !judged
    }
}

/// Part of the analysis scope that could not be analyzed: a file, or the
/// whole run of a provider when `path` is `None`. Never silent: "not checked"
/// is not "passed".
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Incomplete {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    /// The plugin that reported it; none for an incomplete part of the host's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// The rule that could not finish; none for a part that is no rule's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    pub reason: String,
}

impl Incomplete {
    /// A part of no provider and no rule; set those fields directly.
    pub fn new(path: impl Into<Option<PathBuf>>, reason: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            provider: None,
            rule: None,
            reason: reason.into(),
        }
    }

    /// The reason as a person reads it: after the rule whose it is.
    pub fn message(&self) -> String {
        self.rule.as_ref().map_or_else(
            || self.reason.clone(),
            |rule| format!("{rule}: {}", self.reason),
        )
    }
}

vocabulary!(SuppressionKind, "suppression kind" {
    InSource => "inSource",
    External => "external",
});

vocabulary!(SuppressionStatus, "suppression status" {
    Accepted => "accepted",
    UnderReview => "underReview",
    Rejected => "rejected",
});

impl SuppressionStatus {
    fn is_default(&self) -> bool {
        *self == Self::Accepted
    }
}

/// A finding a suppression keeps out of the report. A run states how many
/// there were, and SARIF keeps them with their suppression.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Suppressed {
    pub diagnostic: Diagnostic,
    pub suppression: Suppression,
}

/// A finding that is right but is left in place on purpose: SARIF's
/// `suppression`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Suppression {
    pub kind: SuppressionKind,
    /// `accepted` unless said otherwise.
    #[serde(default, skip_serializing_if = "SuppressionStatus::is_default")]
    pub status: SuppressionStatus,
    /// Why the finding stays.
    pub justification: String,
    /// The file of the directive that declares it, where that is not said by
    /// the finding it is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// The line of the directive that declares it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
}

impl Suppression {
    /// An accepted suppression a directive in the code declares.
    pub fn in_source(justification: impl Into<String>) -> Self {
        Self::new(SuppressionKind::InSource, justification)
    }

    /// An accepted suppression the directive on `line` declares.
    pub fn in_source_at(justification: impl Into<String>, line: u32) -> Self {
        Self {
            line: Some(line),
            ..Self::in_source(justification)
        }
    }

    /// An accepted suppression recorded outside the code.
    pub fn external(justification: impl Into<String>) -> Self {
        Self::new(SuppressionKind::External, justification)
    }

    /// An accepted suppression of the given kind.
    fn new(kind: SuppressionKind, justification: impl Into<String>) -> Self {
        Self {
            kind,
            status: SuppressionStatus::Accepted,
            justification: justification.into(),
            file: None,
            line: None,
        }
    }

    /// Whether the suppression is in force.
    pub fn in_force(&self) -> bool {
        self.status == SuppressionStatus::Accepted
    }
}

/// How a suppression was declared, in the words of SARIF.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum SuppressionKind {
    /// By a directive in the code.
    #[serde(rename = "inSource")]
    InSource,
    /// Outside the code: a recorded rule to leave the finding in place.
    #[serde(rename = "external")]
    External,
}

/// Whether a suppression is in force, in the words of SARIF.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum SuppressionStatus {
    /// In force.
    #[default]
    #[serde(rename = "accepted")]
    Accepted,
    /// Proposed, not yet in force.
    #[serde(rename = "underReview")]
    UnderReview,
    /// Refused.
    #[serde(rename = "rejected")]
    Rejected,
}

/// One finding: where a rule found a violation and how to tell it apart from
/// the same finding in another run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Diagnostic {
    pub rule_id: String,
    pub severity: Severity,
    pub message: String,
    pub file: PathBuf,
    pub span: Span,
    pub fingerprint: Fingerprint,
    /// Id of the symbol the finding is about, when it is about one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub evidence: Value,
    /// The model that decided the finding, with the version of the program
    /// behind it (`provider/model@hash`). Recorded for reproducibility, never
    /// part of the evidence a judgment is compared with: the version moves with
    /// the binary and the environment a run finds, and says nothing of the
    /// finding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
    /// Why no check decided the subject: the diagnostic is a candidate for
    /// review, not a finding, and the engine reports it apart. The exit code
    /// does not count it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<Abstained>,
    /// A suppression the tool that reported the finding already carries, such
    /// as its own `//nolint`: the engine reports the finding as suppressed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suppression: Option<Suppression>,
    /// What the finding is about, as the rule that found it identifies the
    /// selected value (the `identity.subject` of its check, else the file and
    /// the key of the value): the same for two rules that report on the
    /// same value, which the fingerprint, hashed with the rule, is not. Set by
    /// the rules that select values; a finding of a command or a model has
    /// none, and a plugin's findings are without it. No output (check JSON,
    /// SARIF, a stored record) shows it; the engine keeps it with the finding
    /// (see [`crate::kept`]), so a finding read back from the cache has it.
    #[serde(skip)]
    pub subject: Option<String>,
}

impl Diagnostic {
    /// A finding without symbol, evidence or fix; set those fields directly.
    pub fn new(
        rule_id: impl Into<String>,
        severity: Severity,
        message: impl Into<String>,
        file: impl Into<PathBuf>,
        span: Span,
        fingerprint: Fingerprint,
    ) -> Self {
        Self {
            rule_id: rule_id.into(),
            severity,
            message: message.into(),
            file: file.into(),
            span,
            fingerprint,
            symbol: None,
            evidence: Value::Null,
            model_version: None,
            fix: None,
            review: None,
            suppression: None,
            subject: None,
        }
    }

    /// Makes the fingerprints of one run unique. Findings that share a rule,
    /// file and fingerprint are told apart by `discriminator`, which says
    /// something stable about where the finding is, and only findings that
    /// still collide get an ordinal. Returns the fingerprints that rest on an
    /// ordinal, which moves when an earlier identical finding appears or goes.
    pub fn disambiguate(
        found: &mut [Self],
        discriminator: impl Fn(&Self) -> String,
    ) -> BTreeSet<Fingerprint> {
        let mut groups: BTreeMap<(&str, &PathBuf, &Fingerprint), Vec<usize>> = BTreeMap::new();
        for (at, d) in found.iter().enumerate() {
            groups
                .entry((&d.rule_id, &d.file, &d.fingerprint))
                .or_default()
                .push(at);
        }
        let groups: Vec<Vec<usize>> = groups.into_values().filter(|g| g.len() > 1).collect();
        let mut ordinal = BTreeSet::new();
        for members in groups {
            let mut by_discriminator: BTreeMap<String, Vec<usize>> = BTreeMap::new();
            for at in members {
                by_discriminator
                    .entry(discriminator(&found[at]))
                    .or_default()
                    .push(at);
            }
            for (discriminator, same) in by_discriminator {
                for (n, &at) in same.iter().enumerate() {
                    let base = &found[at].fingerprint;
                    found[at].fingerprint = if discriminator.is_empty() {
                        base.occurrence(n)
                    } else {
                        base.discriminate(&discriminator).occurrence(n)
                    };
                    if same.len() > 1 {
                        ordinal.insert(found[at].fingerprint.clone());
                    }
                }
            }
        }
        ordinal
    }
}

/// A fail of an attached model that was treated as an abstention, to find out
/// what the layers below would say.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Explored {
    /// The model, `<provider>/<model>@<version>`.
    pub model: String,
    /// max(p, 1 - p) of the probability it gave.
    pub confidence: f64,
}

/// A probability, which is never NaN.
impl Eq for Explored {}

/// Why a subject was left undecided: it is a candidate for agent review. A
/// person reads it as its `Display`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Abstained {
    /// Every model of the route abstained or was unsure.
    Undecided,
    /// No model is bound to the rule, or models are off.
    Unbound,
    /// The run's budget was spent.
    OverBudget,
    /// A model failed; the reason.
    Failed(String),
    /// The attached model failed it and no layer below decided otherwise.
    Explored(Explored),
}

impl Abstained {
    /// Whether no model could be asked: the budget was spent or a model
    /// failed. Such a subject has no answer, so its absence from the findings
    /// says nothing of it.
    pub fn refused(&self) -> bool {
        matches!(self, Self::OverBudget | Self::Failed(_))
    }
}

impl std::fmt::Display for Abstained {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Undecided => f.write_str("no model decided"),
            Self::Unbound => f.write_str("no model is bound"),
            Self::OverBudget => f.write_str("the model budget was spent"),
            Self::Failed(reason) => write!(f, "a model failed: {reason}"),
            Self::Explored(Explored { model, confidence }) => {
                write!(f, "explored: {model} said fail at {confidence:.2}")
            }
        }
    }
}

/// How hard a finding fails a run; serialized and parsed as the lowercase
/// variant name. Whether a finding also asks for review is not a level: it
/// follows from the severity its rule authored.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Fails the run.
    Error,
    /// Fails the run only under `--strict` or past `--max-warnings`.
    Warn,
    /// Reported, never fails the run.
    Info,
}

/// Stable identity of a finding across runs and line shifts.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Fingerprint(String);

impl Fingerprint {
    /// Fewest characters of a fingerprint that name a finding, as in git: the
    /// least accepted as input and the least printed.
    pub const MIN_PREFIX: usize = 7;

    /// Hashes the rule, the symbol path (separators normalized to `/`) and the
    /// whitespace-normalized snippet.
    pub fn new(rule_id: &str, symbol_path: &str, snippet: &str) -> Self {
        let symbol_path = slashed(symbol_path.as_ref());
        let mut hash = Hasher::new();
        for part in [rule_id, symbol_path.as_str()] {
            hash.update(part);
            hash.update([0]);
        }
        hash.update(squash(snippet));
        Self(hash.hex())
    }

    /// Adopts a fingerprint computed elsewhere, such as by a plugin.
    pub fn from_raw(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Distinguishes the `n`th (0-based) repeat of an otherwise identical finding.
    pub fn occurrence(&self, n: usize) -> Self {
        if n == 0 {
            return self.clone();
        }
        let mut hash = Hasher::new();
        hash.update(&self.0);
        hash.update(n.to_le_bytes());
        Self(hash.hex())
    }

    /// Tells apart findings that share a fingerprint by something stable about
    /// where they are, such as the symbol that encloses them.
    pub fn discriminate(&self, discriminator: &str) -> Self {
        let mut hash = Hasher::new();
        hash.update(&self.0);
        hash.update([0xff]);
        hash.update(discriminator);
        Self(hash.hex())
    }

    /// The opaque hex string; equal fingerprints identify the same finding.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Each of `fingerprints` cut to the characters that tell it apart from
    /// every other one, at least [`Self::MIN_PREFIX`]: how it is printed.
    pub fn prefixes<'a>(fingerprints: &[&'a str]) -> Vec<&'a str> {
        let mut order: Vec<usize> = (0..fingerprints.len()).collect();
        order.sort_by_key(|&i| fingerprints[i]);
        let mut widths = vec![Self::MIN_PREFIX; fingerprints.len()];
        for pair in order.windows(2) {
            let (a, b) = (fingerprints[pair[0]], fingerprints[pair[1]]);
            let shared = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
            for &i in pair {
                widths[i] = widths[i].max(shared + 1);
            }
        }
        (fingerprints.iter().zip(widths))
            .map(|(&whole, width)| whole.get(..width).unwrap_or(whole))
            .collect()
    }

    /// `fingerprint` cut to [`Self::MIN_PREFIX`] characters.
    pub fn prefix(fingerprint: &str) -> &str {
        fingerprint.get(..Self::MIN_PREFIX).unwrap_or(fingerprint)
    }
}

/// A hash of evidence with whitespace in its strings collapsed, so
/// reformatting does not change what the evidence says.
pub fn evidence_digest(evidence: &Value) -> String {
    fn squashed(value: &Value) -> Value {
        match value {
            Value::String(s) => Value::String(squash(s)),
            Value::Array(items) => Value::Array(items.iter().map(squashed).collect()),
            Value::Object(map) => Value::Object(
                map.iter()
                    .map(|(key, value)| (key.clone(), squashed(value)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }
    short_digest(&squashed(evidence), 8)
}
