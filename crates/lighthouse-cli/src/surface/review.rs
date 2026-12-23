//! `review list|show|resolve|history|prune`: the findings the store remembers
//! and the judgments on them.

use std::fmt::Write;

use lighthouse_model::{Fingerprint, SuppressionKind, SuppressionStatus};
use lighthouse_report::{Entry, GroupOptions, Grouped, Groups};
use lighthouse_session::{
    Conversion, Fixing, catalog_at, head,
    review::{
        self, Allowance, FindingRecord, JudgmentRecord, Query, Recorded, Shown, Standing, Step,
    },
};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{Map, json};

use crate::surface::{
    Result,
    args::{
        Detail, FingerprintArgs, ReviewAcceptArgs, ReviewConvertArgs, ReviewListArgs,
        ReviewResolveArgs, ReviewShowArgs,
    },
    list::{omitted_line, page},
    reply::{Context, Format, Reply},
};

/// Findings of a JSON listing when `--limit` is not given.
const JSON_LIMIT: usize = 50;
/// Said when no check has recorded anything yet.
const NOTHING_RECORDED: &str = "no findings recorded yet: run `check` first";

/// The `ReviewList` kind: the findings that ask for review.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(untagged)]
pub(super) enum ReviewList {
    /// Grouped by rule.
    Compact {
        #[serde(flatten)]
        groups: Groups,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        notices: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        note: Option<&'static str>,
    },
    /// One record per finding.
    Full {
        tasks: Vec<FindingRecord>,
        /// How many findings `limit` left out.
        omitted: usize,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        notices: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        note: Option<&'static str>,
    },
}

/// The `JudgmentHistory` kind: every judgment recorded on a finding, oldest
/// first.
#[derive(Debug, Serialize, JsonSchema)]
pub(super) struct JudgmentHistory {
    fingerprint: String,
    events: Vec<JudgmentRecord>,
}

/// `review list`.
pub(crate) fn list(ctx: &Context, args: &ReviewListArgs, format: Format) -> Result<Reply> {
    let root = ctx.root()?;
    let query = Query {
        rules: args.rule.clone(),
        status: args.status.into(),
        all_tiers: args.all,
    };
    let Some(tasks) = review::list(&root, &query)? else {
        let nothing = Some(NOTHING_RECORDED);
        let list = match args.detail {
            Detail::Compact => ReviewList::Compact {
                groups: Grouped::of(Vec::new(), &GroupOptions::default()).data(),
                notices: Vec::new(),
                note: nothing,
            },
            Detail::Full => ReviewList::Full {
                tasks: Vec::new(),
                omitted: 0,
                notices: Vec::new(),
                note: nothing,
            },
        };
        let reply = match format {
            Format::Json => Reply::json(&list)?,
            Format::Text => Reply::text(String::new()),
        };
        return Ok(
            reply.with_notices(&["no findings recorded yet (run `lighthouse check`)".into()])
        );
    };
    let reply = match format {
        Format::Text => {
            let shown = page(tasks.findings, args.limit);
            let ids: Vec<&str> = shown.items.iter().map(|f| f.fingerprint.as_str()).collect();
            let mut text: String = (shown.items.iter().zip(Fingerprint::prefixes(&ids)))
                .map(|(f, prefix)| row(f, prefix) + "\n")
                .collect();
            text.push_str(&omitted_line(shown.omitted));
            Reply::text(text)
        }
        Format::Json => {
            let limit = args.limit.unwrap_or(JSON_LIMIT);
            let notices = tasks.notices.clone();
            Reply::json(&match args.detail {
                Detail::Compact => {
                    let catalog = catalog_at(&root, &ctx.user).ok();
                    let descriptors = match ctx.session() {
                        Ok(session) => Some(Fixing::of(&session)?.all(
                            &session.catalog,
                            tasks.findings.iter().map(|f| f.rule.as_str()),
                        )),
                        Err(_) => None,
                    };
                    let options = GroupOptions {
                        catalog: catalog.as_ref(),
                        limit: Some(limit),
                        tool_form: true,
                        descriptors: descriptors.as_ref(),
                    };
                    let entries = tasks.findings.iter().map(entry).collect();
                    ReviewList::Compact {
                        groups: Grouped::of(entries, &options).data(),
                        notices,
                        note: None,
                    }
                }
                Detail::Full => ReviewList::Full {
                    omitted: tasks.findings.len().saturating_sub(limit),
                    tasks: tasks.findings.into_iter().take(limit).collect(),
                    notices,
                    note: None,
                },
            })?
        }
    };
    Ok(reply.with_notices(&tasks.notices))
}

/// `review show`.
pub(crate) fn show(ctx: &Context, args: &ReviewShowArgs, format: Format) -> Result<Reply> {
    let session = ctx.session()?;
    let shown = review::show_with_brief(
        &ctx.root()?,
        Some(&session),
        &args.finding.fingerprint,
        args.detail.into(),
    )?;
    Reply::data(format, &shown, || detail(&shown))
}

/// `review history`.
pub(crate) fn history(ctx: &Context, args: &FingerprintArgs, format: Format) -> Result<Reply> {
    let events = review::history(&ctx.root()?, &args.fingerprint)?;
    let notices = if events.is_empty() {
        vec![format!("no judgments recorded for {}", args.fingerprint)]
    } else {
        Vec::new()
    };
    let history = JudgmentHistory {
        fingerprint: args.fingerprint.clone(),
        events,
    };
    let reply = Reply::data(format, &history, || {
        let ids: Vec<&str> = history.events.iter().map(|e| e.id.as_str()).collect();
        let rows = history.events.iter().zip(Fingerprint::prefixes(&ids));
        rows.map(|(record, prefix)| record_row(record, prefix) + "\n")
            .collect()
    })?;
    Ok(reply.with_notices(&notices))
}

/// `review prune`.
pub(crate) fn prune(ctx: &Context, older_than: Option<u32>) -> Result<Reply> {
    let removed = review::prune(&ctx.root()?, older_than)?;
    Ok(Reply::text(format!(
        "removed {removed} unreviewed finding(s) that are resolved or inactive\n"
    )))
}

/// `review accept`.
pub(crate) fn accept(ctx: &Context, args: &ReviewAcceptArgs, format: Format) -> Result<Reply> {
    let recorded = review::accept(&ctx.root()?, &ctx.session()?, &args.judgment(ctx)?)?;
    reply_of(&recorded, format)
}

/// `review convert`.
pub(crate) fn convert(ctx: &Context, args: &ReviewConvertArgs, format: Format) -> Result<Reply> {
    let by = ctx.attribution(Some(&args.attributed_to))?;
    let done = lighthouse_session::convert(&ctx.session()?, &by, head(&ctx.root()?))?;
    Reply::data(format, &done, || converted_text(&done))
}

/// `review resolve`.
pub(crate) fn resolve(ctx: &Context, args: &ReviewResolveArgs, format: Format) -> Result<Reply> {
    let judgment = args.judgment(ctx)?;
    let session = judgment
        .suppress
        .is_some()
        .then(|| ctx.session())
        .transpose()?;
    let recorded = review::resolve_placed(&ctx.root()?, &ctx.user, session.as_ref(), &judgment)?;
    reply_of(&recorded, format)
}

fn converted_text(done: &Conversion) -> String {
    let mut out = String::new();
    for file in &done.converted {
        let _ = writeln!(
            out,
            "converted {}: {} directive(s)",
            file.file, file.directives
        );
    }
    for file in &done.kept {
        let _ = writeln!(
            out,
            "kept {}: {} finding(s) stay external: {}",
            file.file, file.findings, file.reason
        );
    }
    let _ = writeln!(
        out,
        "suppressed {:+}, allowed {:+}; {} suppression record(s) left the log; {} decision(s) attributed to the acceptor",
        done.suppressed, done.allowed, done.retired, done.reattributed
    );
    out
}

/// What recording a judgment says: the record, and what the user should know.
fn reply_of(recorded: &Recorded, format: Format) -> Result<Reply> {
    let mut notices = Vec::new();
    if let Some(e) = &recorded.catalog_error {
        notices.push(format!(
            "the catalog cannot be read ({e}); rule and catalog versions are not recorded"
        ));
    }
    notices.extend(recorded.notices.iter().map(|w| format!("warning: {w}")));
    let reply = Reply::data(format, recorded, || resolved_text(recorded))?;
    Ok(reply.with_notices(&notices))
}

fn resolved_text(recorded: &Recorded) -> String {
    let record = &recorded.record;
    let suppressed = match (&recorded.suppression, record.suppressions.first()) {
        (_, Some(s)) if s.spec.status == SuppressionStatus::UnderReview => format!(
            " and a proposed suppression ({}) that hides nothing until another reviewer runs `lighthouse review accept`",
            s.spec.justification
        ),
        (_, Some(s)) => format!(
            " and an {} suppression ({})",
            s.spec.kind, s.spec.justification
        ),
        (Some(placed), None) => format!(
            " and an inSource suppression (the directive at {}:{})",
            placed.file.as_deref().unwrap_or_default(),
            placed.line.unwrap_or_default()
        ),
        (None, None) => String::new(),
    };
    let mut out = format!(
        "recorded {}{suppressed} for {} {}\n",
        record.spec.judgment,
        Fingerprint::prefix(&record.spec.fingerprint),
        record.spec.rule
    );
    if let Some(refused) = recorded
        .suppression
        .as_ref()
        .and_then(|p| p.refused.as_deref())
    {
        let _ = writeln!(out, "not written in the code: {refused}");
    }
    match recorded.standing {
        Some(Standing::Suppressed) => out.push_str(
            "later checks keep this finding out of the report while its rule and evidence stay as they are; `lighthouse review list --status suppressed` lists it\n",
        ),
        Some(Standing::Unsuppressible) => out.push_str(
            "this is an error: the judgment is recorded but the finding stays reported; fix the code or suppress it in the code\n",
        ),
        _ => {}
    }
    out
}

/// A remembered finding as a compact entry: where the finding is in its life
/// (`state` unless open, the latest `judgment`) and its `seen` time, which
/// `review resolve` takes, ride along as evidence.
fn entry(f: &FindingRecord) -> Entry {
    let mut attributes = Map::new();
    attributes.insert("seen".to_owned(), json!(f.last_seen));
    let state = f.state.to_string();
    if state != "open" {
        attributes.insert("state".to_owned(), json!(state));
    }
    if let Some(judgment) = f.judgment {
        attributes.insert("judgment".to_owned(), json!(judgment));
    }
    match f.standing {
        Some(Standing::Allowed) => {
            let kind = f
                .allowance
                .as_ref()
                .map_or(SuppressionKind::InSource, |a| a.kind);
            attributes.insert("kind".to_owned(), json!(kind));
        }
        Some(Standing::Suppressed) => {
            attributes.insert("kind".to_owned(), json!(SuppressionKind::External));
        }
        _ => {}
    }
    Entry {
        rule: f.rule.clone(),
        severity: f.severity,
        authored: f.authored_severity,
        review: f.needs_review(),
        path: f.path.clone(),
        line: f.line(),
        col: f.col(),
        message: f.message.clone(),
        symbol: f.symbol.clone(),
        evidence: f.evidence.clone(),
        attributes,
        note: None,
        fingerprint: f.fingerprint.clone(),
        subject: Some(f.attributes.clone()),
    }
}

/// One line per finding: fingerprint, rule, severity, location, state,
/// latest review and message, tab-separated.
fn row(finding: &FindingRecord, fingerprint: &str) -> String {
    format!(
        "{}\t{}\t{}\t{}:{}\t{}\t{}\t{}",
        fingerprint,
        finding.rule,
        finding.severity,
        finding.path,
        finding.line(),
        finding.state,
        review_text(finding),
        finding.message
    )
}

/// The judgment that stands and, when it no longer applies, why.
fn review_text(finding: &FindingRecord) -> String {
    if let Some(allowance) = &finding.allowance {
        return format!("allowed:{}", allowance.justification);
    }
    let Some(judgment) = finding.judgment else {
        return "-".to_owned();
    };
    if let Some(proposal) = &finding.proposal {
        return format!(
            "fail (suppression proposed by {}: {})",
            review::who(&proposal.by),
            proposal.justification
        );
    }
    let base = match &finding.justification {
        Some(justification) => format!("{judgment}:{justification}"),
        None => judgment.to_string(),
    };
    match finding.standing {
        Some(Standing::RuleChanged) => format!("{base} (expired: rule changed)"),
        Some(Standing::EvidenceChanged) => format!("{base} (expired: evidence changed)"),
        Some(Standing::Unsuppressible) => format!("{base} (error: not suppressed)"),
        _ if finding.narrowing => format!("{base} (narrow the rule)"),
        _ => base,
    }
}

fn detail(shown: &Shown) -> String {
    let finding = &shown.finding;
    let mut out = String::new();
    let mut field = |label: &str, value: String| {
        let _ = writeln!(out, "{label:<13}{value}");
    };
    field("fingerprint:", finding.fingerprint.clone());
    let authored = finding.authored_severity;
    field(
        "rule:",
        format!("{} ({}, {authored})", finding.rule, finding.severity),
    );
    field("location:", format!("{}:{}", finding.path, finding.line()));
    if let Some(symbol) = &finding.symbol {
        field("owner:", symbol.clone());
    }
    field("state:", finding.state.to_string());
    field("first seen:", finding.first_seen.clone());
    field("last seen:", finding.last_seen.clone());
    if let Some(resolved) = &finding.resolved_at {
        field(
            "resolved:",
            format!("{resolved} (reopened {} time(s))", finding.reopened),
        );
    }
    if let Some(inactive) = &finding.inactive_at {
        field("inactive:", format!("{inactive} (its rule is not enabled)"));
    }
    field("message:", finding.message.clone());
    if let Some(evidence) = finding.evidence.as_object().filter(|e| !e.is_empty()) {
        let pairs: Vec<String> = evidence.iter().map(|(k, v)| format!("{k}={v}")).collect();
        field("evidence:", pairs.join(" "));
    }
    if let Some(allowance) = &finding.allowance {
        field(
            "allowed:",
            format!(
                "{}; delete the directive to report the finding again",
                directive(allowance)
            ),
        );
    } else if finding.judgment.is_some() {
        field("judgment:", review_text(finding));
    }
    why_text(shown, &mut field);
    if let Some(brief) = &shown.brief {
        let _ = write!(out, "\nbrief:\n{brief}");
    }
    out
}

/// The directive that allows a finding: its kind, where it is, and why.
fn directive(allowance: &Allowance) -> String {
    let at = allowance.file.as_deref().map_or_else(
        || "the code".to_owned(),
        |file| format!("{file}:{}", allowance.line.unwrap_or_default()),
    );
    format!(
        "{} directive at {at}: {}",
        allowance.kind, allowance.justification
    )
}

/// The lines of a finding shown in full that say why it is as it is.
fn why_text(shown: &Shown, field: &mut impl FnMut(&str, String)) {
    if let Some(steps) = &shown.precedence {
        let chain: Vec<String> = steps.iter().map(Step::to_string).collect();
        field("precedence:", chain.join(" -> "));
    }
    for hiding in shown.suppressions.iter().flatten() {
        let who = hiding.by.id.as_deref().unwrap_or("-");
        let said = hiding.reason.as_deref().unwrap_or("-");
        let allowed = shown.finding.allowance.as_ref();
        let kept = allowed.map_or_else(
            || hiding.suppression.as_deref().unwrap_or("-").to_owned(),
            directive,
        );
        let suppression = match hiding.suppression_status {
            Some(SuppressionStatus::UnderReview) => "suppression proposed",
            Some(SuppressionStatus::Rejected) => "suppression rejected",
            Some(SuppressionStatus::Accepted) | None => "suppression",
        };
        field(
            "judged:",
            format!(
                "{} by {who} at {}: {said} ({suppression}: {kept})",
                hiding.judgment, hiding.at
            ),
        );
        field(
            "standing:",
            format!("{}: {}", hiding.standing.as_str(), hiding.note),
        );
    }
    if let Some(p) = &shown.precedents {
        let counts = format!(
            "{} pass, {} fail, {} notApplicable, {} allowed",
            p.pass, p.fail, p.not_applicable, p.allowed
        );
        field(
            "precedents:",
            format!("{counts} on other findings of {}", shown.finding.rule),
        );
        for r in &p.recent {
            field(
                "",
                format!("{} {} {}: {}", r.fingerprint, r.judgment, r.path, r.reason),
            );
        }
    }
}

fn record_row(record: &JudgmentRecord, id: &str) -> String {
    let suppression = record.suppressions.first().map_or("-".to_owned(), |s| {
        format!("{}:{}", s.spec.kind, s.spec.justification)
    });
    format!(
        "{}\t{}\t{}\t{}\t{}:{}\t{}\t{}",
        id,
        record.spec.generated_at_time,
        record.spec.judgment,
        suppression,
        record.spec.was_attributed_to.kind,
        record.spec.was_attributed_to.id.as_deref().unwrap_or("-"),
        record.label(),
        record.spec.reason.as_deref().unwrap_or("")
    )
}
