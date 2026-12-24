use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    path::PathBuf,
};

use lighthouse_model::{Diagnostic, Fingerprint, Preview, Severity, Suppressed, squash};
use lighthouse_spec::{Catalog, Rule, authored_severity};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{Value, json};

use crate::{
    descriptor::Descriptor,
    expected::{ExampleKey, Expected, expected},
    group::{
        Entry, GroupOptions, Grouped, Groups, Judgments, judgments, judgments_line, resolve_command,
    },
    text::{evidence, evidence_line},
};

/// What the agent formats add to a bare diagnostic: the catalog the rules
/// come from, what the analysis knew about each finding, how many findings
/// judgments and source directives kept out of the report, and how many to
/// print.
#[derive(Debug, Default, Clone, Copy)]
pub struct Briefing<'a> {
    /// The rules findings cite. Whether a finding asks for review is
    /// the authored severity of its rule; without the catalog a finding is
    /// told by its severity alone, so every frontend that counts reviews
    /// passes it.
    pub catalog: Option<&'a Catalog>,
    /// Subject attributes by fingerprint; the `language`, `kind` and `visibility`
    /// entries pick the expected structure.
    pub attributes: Option<&'a BTreeMap<Fingerprint, Value>>,
    /// Why a finding is reported although a judgment was recorded on it, by
    /// fingerprint.
    pub notes: Option<&'a BTreeMap<Fingerprint, String>>,
    /// The findings a judgment stands for and that are reported: they do not
    /// ask for review.
    pub judged: Option<&'a BTreeSet<Fingerprint>>,
    /// The store holds nothing of the run, so no judgment can name one of its
    /// findings: none offers a `resolve:`.
    pub unrecorded: bool,
    /// Findings judgments kept out of the report.
    pub suppressed: usize,
    /// Findings source directives suppress.
    pub allowed: usize,
    /// Every suppressed finding with its suppression: SARIF lists them.
    pub suppressions: Option<&'a [Suppressed]>,
    /// Print at most this many findings, errors first, and say how many were
    /// left out.
    pub limit: Option<usize>,
    pub detail: Detail,
    /// The verified previews of a fix run, by fingerprint: the SARIF `fixes`
    /// of the findings they are for, each relative to the original text. A
    /// check computes none.
    pub fixes: Option<&'a BTreeMap<String, Preview>>,
    /// The text of the files of findings, by project-relative path, for
    /// formats whose columns count characters and not bytes (SARIF).
    pub sources: Option<&'a BTreeMap<String, String>>,
    /// The report is data for a program: hints name tool calls
    /// (`fix {...}`), not command lines.
    pub tool_form: bool,
    /// How the check and the fix of each rule run, by rule id.
    pub descriptors: Option<&'a BTreeMap<String, Descriptor>>,
    /// What the run adds to SARIF's property bag of the run, such as what the
    /// agents of a fix run did.
    pub properties: Option<&'a serde_json::Map<String, Value>>,
}

/// How much each finding carries.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Detail {
    /// Findings grouped by rule, then by file: what is common to a
    /// rule is said once and a finding is one short line.
    #[default]
    Compact,
    /// One self-contained record per finding.
    Full,
}

impl Briefing<'_> {
    /// How the compact shape is cut.
    pub fn group_options(&self) -> GroupOptions<'_> {
        GroupOptions {
            catalog: self.catalog,
            limit: self.limit,
            tool_form: self.tool_form,
            descriptors: self.descriptors,
            unrecorded: self.unrecorded,
        }
    }

    /// Whether the finding is a review task: no judgment stands for it, and no
    /// model decided it or its rule authored `warn` or `info`, whatever
    /// severity the configuration reports it at. An authored `error` is
    /// definitive. A finding without a rule is told by its severity.
    pub fn needs_review(&self, diagnostic: &Diagnostic) -> bool {
        let rule = self
            .catalog
            .and_then(|catalog| catalog.rule(&diagnostic.rule_id));
        let judged = self
            .judged
            .is_some_and(|judged| judged.contains(&diagnostic.fingerprint));
        deciding_severity(diagnostic, rule).needs_review(judged)
    }

    /// Whether a judgment can be recorded on the finding and is asked for.
    fn offers_judgment(&self, diagnostic: &Diagnostic) -> bool {
        !self.unrecorded && self.needs_review(diagnostic)
    }
}

/// The JSON report of a check as typed data, which a frontend prints or
/// wraps: the findings grouped by rule, or one self-contained record per
/// finding.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum Report {
    Compact(Compact),
    Full(Full),
}

/// The report with the findings grouped by rule.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct Compact {
    pub(crate) status: Status,
    pub(crate) counts: Counts,
    #[serde(flatten)]
    pub(crate) groups: Groups,
    /// What was not checked: `[path, reason]` pairs.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) incomplete: Vec<(Option<PathBuf>, String)>,
}

/// The counts of a run: findings by severity (a subject left to
/// review is no finding) and those that ask for review, always; the rest when
/// they are not zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Counts {
    pub error: usize,
    pub warn: usize,
    pub review: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub info: usize,
    /// Findings judgments kept out of the report.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(crate) suppressed: usize,
    /// Findings source directives suppress.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(crate) allowed: usize,
}

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Clean,
    /// Some finding is a rule's verdict.
    Findings,
    /// Every finding is a subject nothing decided, left to review.
    Review,
    /// Part of the project was not checked. It wins over the others: "not
    /// checked" is never "passed".
    Incomplete,
}

/// The report with one record per finding.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct Full {
    pub(crate) findings: Vec<Value>,
    pub(crate) incomplete: Vec<Incomplete>,
    /// Findings the limit left out.
    pub(crate) omitted: usize,
    /// What each judgment says; present when a shown finding asks for review.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) judgments: Option<Judgments>,
    pub status: Status,
    pub counts: Counts,
}

/// A part of the project that was not checked, and why.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct Incomplete {
    /// `incomplete`.
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub path: Option<PathBuf>,
    pub reason: String,
}

impl From<&lighthouse_model::Incomplete> for Incomplete {
    fn from(item: &lighthouse_model::Incomplete) -> Self {
        Self {
            kind: "incomplete",
            path: item.path.clone(),
            reason: item.message(),
        }
    }
}

impl std::fmt::Display for Incomplete {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(path) = &self.path {
            write!(f, "{}: ", path.display())?;
        }
        write!(f, "incomplete: {}", self.reason)
    }
}

#[derive(Serialize)]
struct Finding<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    rule: &'a str,
    severity: Severity,
    authored: Severity,
    location: Location,
    #[serde(skip_serializing_if = "Option::is_none")]
    symbol: Option<&'a str>,
    message: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    requirement: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    context: Option<String>,
    #[serde(skip_serializing_if = "Value::is_null")]
    evidence: Value,
    /// The model that decided the finding, with its version; evidence of
    /// nothing, so apart from it.
    #[serde(rename = "modelVersion", skip_serializing_if = "Option::is_none")]
    model_version: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expected: Option<Expected>,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
    fingerprint: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    resolve: Option<Resolve>,
}

/// How a judgment is recorded on a finding.
#[derive(Serialize)]
struct Resolve {
    command: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Location {
    path: String,
    line: u32,
    column: u32,
    end_line: u32,
}

/// The agent text: grouped by rule unless `briefing.detail` is full.
pub(crate) fn text(
    diagnostics: &[Diagnostic],
    incomplete: &[lighthouse_model::Incomplete],
    briefing: &Briefing,
) -> String {
    match briefing.detail {
        Detail::Compact => compact_text(diagnostics, incomplete, briefing),
        Detail::Full => full_text(diagnostics, incomplete, briefing),
    }
}

/// Builds the [`Report`]: the JSON report of a check.
pub fn report(
    diagnostics: &[Diagnostic],
    incomplete: &[lighthouse_model::Incomplete],
    briefing: &Briefing,
) -> Report {
    match briefing.detail {
        Detail::Compact => Report::Compact(compact(diagnostics, incomplete, briefing)),
        Detail::Full => Report::Full(full(diagnostics, incomplete, briefing)),
    }
}

/// The counts of `diagnostics`, all of them, whatever `briefing.limit` shows.
pub fn counts(diagnostics: &[Diagnostic], briefing: &Briefing) -> Counts {
    let count = |s: Severity| {
        diagnostics
            .iter()
            .filter(|d| d.review.is_none() && d.severity == s)
            .count()
    };
    Counts {
        error: count(Severity::Error),
        warn: count(Severity::Warn),
        review: diagnostics
            .iter()
            .filter(|d| briefing.needs_review(d))
            .count(),
        info: count(Severity::Info),
        suppressed: briefing.suppressed,
        allowed: briefing.allowed,
    }
}

/// The severity that decides whether `diagnostic` waits for a judgment and
/// whether one may hide it: the one `rule` authored, and its own for a subject
/// nothing decided, where no verdict is definitive.
pub fn deciding_severity(diagnostic: &Diagnostic, rule: Option<&Rule>) -> Severity {
    if diagnostic.review.is_some() {
        diagnostic.severity
    } else {
        authored_severity(diagnostic.severity, rule)
    }
}

/// The findings to print: all of them, or the first `limit` by severity
/// (errors first) in their original order, and how many were left out.
pub(crate) fn select(
    diagnostics: &[Diagnostic],
    limit: Option<usize>,
) -> (Vec<&Diagnostic>, usize) {
    let Some(limit) = limit.filter(|&l| l < diagnostics.len()) else {
        return (diagnostics.iter().collect(), 0);
    };
    let mut order: Vec<usize> = (0..diagnostics.len()).collect();
    order.sort_by_key(|&i| diagnostics[i].severity);
    order.truncate(limit);
    order.sort_unstable();
    let shown = order.into_iter().map(|i| &diagnostics[i]).collect();
    (shown, diagnostics.len() - limit)
}

/// The line that states one incomplete part of the analysis.
pub(crate) fn incomplete_line(item: &lighthouse_model::Incomplete) -> String {
    Incomplete::from(item).to_string()
}

/// One header per rule with its requirement and expected structure, one
/// line per finding under it, then the incomplete parts, how to record a judgment and the
/// judgments it accepts when a shown finding asks for review, and the summary.
fn compact_text(
    diagnostics: &[Diagnostic],
    incomplete: &[lighthouse_model::Incomplete],
    briefing: &Briefing,
) -> String {
    let grouped = Grouped::of(entries(diagnostics, briefing), &briefing.group_options());
    let mut out = grouped.text();
    for item in incomplete {
        let _ = writeln!(out, "{}", incomplete_line(item));
    }
    if grouped.offers_judgment() {
        let _ = writeln!(out, "resolve: {}", resolve_command("<fingerprint>"));
        let _ = writeln!(out, "judgments: {}", judgments_line());
    }
    let _ = writeln!(out, "{}", summary_line(diagnostics, incomplete, briefing));
    out
}

/// The diagnostics as entries of the compact shape.
fn entries(diagnostics: &[Diagnostic], briefing: &Briefing<'_>) -> Vec<Entry> {
    diagnostics
        .iter()
        .map(|d| {
            let rule = briefing.catalog.and_then(|c| c.rule(&d.rule_id));
            Entry {
                rule: d.rule_id.clone(),
                severity: d.severity,
                authored: authored_severity(d.severity, rule),
                review: briefing.needs_review(d),
                path: d.file.display().to_string(),
                line: d.span.start.line,
                col: d.span.start.col,
                message: d.message.clone(),
                symbol: d.symbol.clone(),
                evidence: d.evidence.clone(),
                attributes: d
                    .model_version
                    .iter()
                    .map(|model| ("modelVersion".to_owned(), json!(model)))
                    .collect(),
                note: note_of(d, briefing),
                fingerprint: d.fingerprint.as_str().to_owned(),
                subject: briefing
                    .attributes
                    .and_then(|f| f.get(&d.fingerprint))
                    .cloned(),
            }
        })
        .collect()
}

/// Why the finding is reported although a judgment was recorded on it: its
/// own review note, else the briefing's.
fn note_of(diagnostic: &Diagnostic, briefing: &Briefing) -> Option<String> {
    let review = diagnostic.review.as_ref().map(ToString::to_string);
    review.or_else(|| {
        briefing
            .notes
            .and_then(|notes| notes.get(&diagnostic.fingerprint))
            .cloned()
    })
}

/// One block per finding, then the incomplete parts, a footer naming the judgments review
/// accepts when a finding asks for review, and the summary.
fn full_text(
    diagnostics: &[Diagnostic],
    incomplete: &[lighthouse_model::Incomplete],
    briefing: &Briefing,
) -> String {
    let (shown, omitted) = select(diagnostics, briefing.limit);
    let prefixes = prefixes(diagnostics);
    let mut out = String::new();
    for diagnostic in &shown {
        let prefix = prefixes[diagnostic.fingerprint.as_str()];
        out.push_str(&block(&finding(diagnostic, briefing, prefix), prefix));
        out.push('\n');
    }
    if omitted > 0 {
        let _ = writeln!(
            out,
            "... {omitted} more finding(s) not shown (raise --limit)"
        );
    }
    for item in incomplete {
        let _ = writeln!(out, "{}", incomplete_line(item));
    }
    if shown.iter().any(|d| briefing.offers_judgment(d)) {
        let _ = writeln!(out, "judgments: {}", judgments_line());
    }
    let _ = writeln!(out, "{}", summary_line(diagnostics, incomplete, briefing));
    out
}

/// The compact report: the grouped findings with the status and counts of the
/// whole run, and the incomplete parts.
fn compact(
    diagnostics: &[Diagnostic],
    incomplete: &[lighthouse_model::Incomplete],
    briefing: &Briefing,
) -> Compact {
    let grouped = Grouped::of(entries(diagnostics, briefing), &briefing.group_options());
    Compact {
        status: status(diagnostics, incomplete),
        counts: counts(diagnostics, briefing),
        groups: grouped.data(),
        incomplete: incomplete
            .iter()
            .map(|item| (item.path.clone(), item.message()))
            .collect(),
    }
}

/// The full report: the findings that fit `briefing.limit`, the incomplete parts, how many
/// findings were left out, and the judgments table when a shown finding asks
/// for review.
fn full(
    diagnostics: &[Diagnostic],
    incomplete: &[lighthouse_model::Incomplete],
    briefing: &Briefing,
) -> Full {
    let (shown, omitted) = select(diagnostics, briefing.limit);
    let prefixes = prefixes(diagnostics);
    let findings = shown
        .iter()
        .map(|d| {
            let record = finding(d, briefing, prefixes[d.fingerprint.as_str()]);
            serde_json::to_value(record).expect("finding serializes")
        })
        .collect();
    Full {
        findings,
        incomplete: incomplete.iter().map(Incomplete::from).collect(),
        omitted,
        judgments: shown
            .iter()
            .any(|d| briefing.offers_judgment(d))
            .then(judgments),
        status: status(diagnostics, incomplete),
        counts: counts(diagnostics, briefing),
    }
}

/// How a run that reports `diagnostics` and leaves `incomplete` ended.
fn status(diagnostics: &[Diagnostic], incomplete: &[lighthouse_model::Incomplete]) -> Status {
    if !incomplete.is_empty() {
        Status::Incomplete
    } else if diagnostics.is_empty() {
        Status::Clean
    } else if diagnostics.iter().all(|d| d.review.is_some()) {
        Status::Review
    } else {
        Status::Findings
    }
}

/// Each fingerprint of the run by the prefix it is printed at.
fn prefixes(diagnostics: &[Diagnostic]) -> BTreeMap<&str, &str> {
    let all: Vec<&str> = diagnostics.iter().map(|d| d.fingerprint.as_str()).collect();
    let cut = Fingerprint::prefixes(&all);
    all.into_iter().zip(cut).collect()
}

fn finding<'a>(diagnostic: &'a Diagnostic, briefing: &Briefing, prefix: &str) -> Finding<'a> {
    let rule = briefing
        .catalog
        .and_then(|catalog| catalog.rule(&diagnostic.rule_id));
    let attributes = briefing
        .attributes
        .and_then(|attributes| attributes.get(&diagnostic.fingerprint));
    let key = ExampleKey::new(attributes);
    let fingerprint = diagnostic.fingerprint.as_str();
    Finding {
        kind: if diagnostic.review.is_some() {
            "review"
        } else {
            "finding"
        },
        rule: &diagnostic.rule_id,
        severity: diagnostic.severity,
        authored: authored_severity(diagnostic.severity, rule),
        location: Location {
            path: diagnostic.file.display().to_string(),
            line: diagnostic.span.start.line,
            column: diagnostic.span.start.col,
            end_line: diagnostic.span.end.line,
        },
        symbol: diagnostic.symbol.as_deref(),
        message: &diagnostic.message,
        requirement: rule.map(|d| squash(&d.requirement)),
        context: rule.map(|d| squash(&d.context)),
        evidence: evidence(&diagnostic.evidence, diagnostic.symbol.as_deref()),
        model_version: diagnostic.model_version.as_deref(),
        expected: rule.and_then(|d| expected(d, &key, &diagnostic.file)),
        note: note_of(diagnostic, briefing),
        fingerprint,
        resolve: briefing.offers_judgment(diagnostic).then(|| Resolve {
            command: resolve_command(prefix),
        }),
    }
}

fn block(finding: &Finding, prefix: &str) -> String {
    let location = &finding.location;
    let authored = if finding.authored == finding.severity {
        String::new()
    } else {
        format!(" (authored {})", finding.authored)
    };
    let mut out = format!(
        "{}  {}{authored}  {}:{}:{}\n",
        finding.rule, finding.severity, location.path, location.line, location.column
    );
    for (label, value) in fields(finding, prefix) {
        let mut lines = value.lines();
        let first = format!("  {label:<13}{}", lines.next().unwrap_or_default());
        let _ = writeln!(out, "{}", first.trim_end());
        for line in lines {
            let _ = writeln!(out, "{}", format!("               {line}").trim_end());
        }
    }
    out
}

/// The labeled lines of a finding's block, in reading order; a value may span
/// several lines.
fn fields(finding: &Finding, prefix: &str) -> Vec<(&'static str, String)> {
    let mut fields = Vec::new();
    if let Some(symbol) = finding.symbol {
        fields.push(("owner:", symbol.to_owned()));
    }
    fields.push(("message:", finding.message.to_owned()));
    fields.extend(
        finding
            .requirement
            .clone()
            .map(|text| ("requirement:", text)),
    );
    fields.extend(finding.context.clone().map(|text| ("context:", text)));
    fields.extend(evidence_line(&finding.evidence).map(|text| ("evidence:", text)));
    if let Some(expected) = &finding.expected {
        let picture = expected.excerpt.lines().map(|l| format!("  {l}"));
        let lines: Vec<String> = std::iter::once(expected.heading()).chain(picture).collect();
        fields.push(("expected:", lines.join("\n")));
    }
    fields.extend(finding.note.clone().map(|text| ("note:", text)));
    fields.push(("fingerprint:", prefix.to_owned()));
    if let Some(resolve) = &finding.resolve {
        fields.push(("resolve:", resolve.command.clone()));
    }
    fields
}

fn summary_line(
    diagnostics: &[Diagnostic],
    incomplete: &[lighthouse_model::Incomplete],
    briefing: &Briefing,
) -> String {
    let counts = counts(diagnostics, briefing);
    format!(
        "summary: {} error, {} warn, {} info, {} review, {} incomplete, {} suppressed, {} allowed",
        counts.error,
        counts.warn,
        counts.info,
        counts.review,
        incomplete.len(),
        counts.suppressed,
        counts.allowed
    )
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}
