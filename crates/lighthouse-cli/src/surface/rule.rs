//! `rule list|show|create|update|test|eval`.

use std::{
    env,
    fmt::{Display, Write},
    fs,
    io::{Read, stdin},
    path::Path,
};

use lighthouse_model::Attribution;
use lighthouse_report::{Aim, CheckInfo, Descriptor, FixInfo};
use lighthouse_session::{
    Authored, CheckRequest, Checked, Fixing, RuleRow, RuleTest, Session, TestTimings, active_rules,
    ask::{self, Answer, Delta, WhatIf},
    consistency::{self, Refused, RuleCheck, Target},
    create_rule, explain,
    model::{self, EvalReport, EvalRequest, Side},
    replace_rule,
    review::{self, Suppressions},
    rule_rows,
    signal::{self, Support},
    test_rules,
};
use schemars::JsonSchema;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::surface::{
    Result,
    args::{
        Detail, RuleAskArgs, RuleEvalArgs, RuleListArgs, RuleShowArgs, RuleSignalsArgs,
        RuleTestArgs, SignalDismissArgs,
    },
    list::{Page, omitted_line, page},
    reply::{Context, Format, Reply},
};
use lighthouse_model::exit;

/// The `RuleList` kind: the rules with a rule, or every one.
#[derive(Debug, Serialize, JsonSchema)]
pub(super) struct RuleList {
    rules: Vec<RuleItem>,
    /// How many rules `limit` left out.
    omitted: usize,
}

/// One rule of a listing.
#[derive(Debug, Serialize, JsonSchema)]
pub(super) struct RuleItem {
    #[serde(flatten)]
    row: RuleRow,
    /// Whether this project's configuration enables it.
    enabled: bool,
    /// How its check runs here; absent for a rule without one.
    #[serde(skip_serializing_if = "Option::is_none")]
    check: Option<CheckInfo>,
    /// How its fix runs here; absent for a rule without one.
    #[serde(skip_serializing_if = "Option::is_none")]
    fix: Option<FixInfo>,
}

/// The `RuleShow` kind.
#[derive(Debug, Serialize, JsonSchema)]
pub(super) struct RuleShow {
    id: String,
    /// Context, requirement, examples and status.
    markdown: String,
    /// How its check and fix run here; absent for a rule without a check.
    #[serde(flatten)]
    descriptor: Option<Descriptor>,
    /// The signals a proposal derives from; absent for a rule that names
    /// none.
    #[serde(skip_serializing_if = "Option::is_none")]
    support: Option<Support>,
    /// What keeps findings of the rule out of reports; absent before a check
    /// recorded anything.
    #[serde(skip_serializing_if = "Option::is_none")]
    suppressions: Option<Suppressions>,
}

/// The `RuleTest` kind: the examples of the checked rules, run.
#[derive(Debug, Serialize, JsonSchema)]
pub(super) struct RuleTested {
    /// False when any example fails.
    ok: bool,
    #[serde(flatten)]
    ran: RuleTest,
    /// Where the time went; present only with `timings`.
    #[serde(skip_serializing_if = "Option::is_none")]
    timings: Option<TestTimings>,
}

/// `rule list`.
pub(crate) fn list(ctx: &Context, args: &RuleListArgs, format: Format) -> Result<Reply> {
    let session = ctx.session()?;
    let registry = session.in_process_registry()?;
    let enabled = active_rules(&session)?;
    let fixing = Fixing::of(&session)?;
    let rows = rule_rows(&session, &registry, args.all);
    let Page { items, omitted } = page(rows, args.limit);
    let rules: Vec<RuleItem> = items
        .into_iter()
        .map(|row| {
            let descriptor = session
                .catalog
                .rule(&row.id)
                .and_then(|rule| fixing.describe(rule, Aim::Rule(&row.id)));
            RuleItem {
                enabled: enabled.contains(&row.id),
                check: descriptor.as_ref().map(|d| d.check),
                fix: descriptor.and_then(|d| d.fix),
                row,
            }
        })
        .collect();
    let list = RuleList { rules, omitted };
    Reply::data(format, &list, || {
        let mut out = String::new();
        for RuleItem { row, .. } in &list.rules {
            let _ = if args.all {
                writeln!(
                    out,
                    "{}\t{}\t{}\t{}\t{}",
                    row.id,
                    row.status,
                    row.severity,
                    row.decidability
                        .as_ref()
                        .map_or("-", |t| t.decidability.as_str()),
                    row.title
                )
            } else {
                writeln!(out, "{}\t{}\t{}", row.id, row.severity, row.title)
            };
        }
        out.push_str(&omitted_line(omitted));
        if args.all {
            out.push_str(&decidability_line(&list.rules));
        }
        out
    })
}

/// `rule show`.
pub(crate) fn show(ctx: &Context, args: &RuleShowArgs, format: Format) -> Result<Reply> {
    let session = ctx.session()?;
    let registry = session.in_process_registry()?;
    let mut markdown = explain(&session.catalog, &registry, &args.id)?;
    let descriptor = match session.catalog.rule(&args.id) {
        Some(rule) => Fixing::of(&session)?.describe(rule, Aim::Rule(&args.id)),
        None => None,
    };
    if let Some(descriptor) = &descriptor {
        let _ = writeln!(
            markdown,
            "check: {} ({})\n{}",
            descriptor.check.by,
            if descriptor.check.runs {
                "runs"
            } else {
                "does not run here"
            },
            descriptor.line("<fingerprint>", false)
        );
    }
    let support = match session.catalog.rule(&args.id) {
        Some(rule) => signal::support(&session, rule)?,
        None => None,
    };
    if let Some(support) = &support {
        let _ = writeln!(markdown, "support: {}", support.line());
    }
    let suppressions = review::suppressions(&session.root, &args.id)?;
    if let Some(s) = &suppressions {
        let _ = writeln!(
            markdown,
            "suppressions: {} inSource, {} external",
            s.in_source, s.external
        );
    }
    let shown = RuleShow {
        id: args.id.clone(),
        markdown: markdown.clone(),
        descriptor,
        support,
        suppressions,
    };
    Reply::data(format, &shown, || markdown)
}

/// `rule create`: `document` is YAML or JSON text.
pub(crate) fn create(ctx: &Context, document: &str, format: Format) -> Result<Reply> {
    write(ctx, document, format, create_rule)
}

/// A document `create` or `update` refused for the contradictions it makes
/// is a finding of the check, with its exit code: the reply of the command.
/// Any other failure is as it was.
pub(crate) fn refusal(
    error: Box<dyn std::error::Error + Send + Sync>,
    format: Format,
) -> Result<Reply> {
    let refused = error.downcast::<Refused>()?;
    let reply = Reply::data(format, &refused.check, || format!("{refused}\n"))?;
    Ok(reply.with_code(exit::FOUND))
}

/// `rule signals`.
pub(crate) fn signals(ctx: &Context, args: &RuleSignalsArgs, format: Format) -> Result<Reply> {
    let report = signal::report(&ctx.session()?, args.all, args.limit)?;
    Reply::data(format, &report, || {
        let mut out = String::new();
        for s in &report.signals {
            let _ = writeln!(
                out,
                "{}\t{}\t{}\t{}\t{}",
                s.id,
                s.class,
                s.status.name(),
                if s.rule.is_empty() { "-" } else { &s.rule },
                s.excerpt
            );
        }
        out.push_str(&omitted_line(report.omitted));
        let counts = &report.counts;
        let _ = writeln!(
            out,
            "{} signal(s): {}; {} abstained; by status: {}",
            counts.total,
            tally(&counts.by_class),
            counts.abstained,
            tally(&counts.by_status)
        );
        if !counts.by_rule.is_empty() {
            let _ = writeln!(out, "by rule: {}", tally(&counts.by_rule));
        }
        for (name, rate) in [
            ("capture", report.measures.capture),
            ("duplicate", report.measures.duplicate),
            ("ratification", report.measures.ratification),
        ] {
            if let Some(rate) = rate {
                let _ = writeln!(out, "{name}: {rate}");
            }
        }
        out
    })
}

/// `rule signal dismiss`.
pub(crate) fn dismiss(ctx: &Context, args: &SignalDismissArgs, format: Format) -> Result<Reply> {
    let by = ctx.attribution(args.attributed.attributed_to.as_deref())?;
    let dismissed = signal::dismiss(&ctx.session()?, &args.id, &args.reason, &by)?;
    Reply::data(format, &dismissed, || {
        format!("dismissed signal {}\n", dismissed.id)
    })
}

/// `rule update`: `document` is YAML or JSON text.
pub(crate) fn update(ctx: &Context, document: &str, format: Format) -> Result<Reply> {
    write(ctx, document, format, replace_rule)
}

/// The text of the document a command line names: a file, or `-` for stdin.
pub(crate) fn read_document(source: &str) -> Result<String> {
    if source == "-" {
        let mut text = String::new();
        stdin().read_to_string(&mut text)?;
        return Ok(text);
    }
    fs::read_to_string(source).map_err(|e| format!("{source}: {e}").into())
}

/// `rule ask`: `args.edit` is the text of the diff.
pub(crate) fn ask(ctx: &Context, args: &RuleAskArgs, format: Format) -> Result<Reply> {
    let session = ctx.session()?;
    let question = WhatIf {
        edit: &args.edit,
        paths: &ctx.paths(&session.root, &args.paths)?,
        // The text names every finding; the detail is the JSON's.
        detail: match format {
            Format::Text => lighthouse_report::Detail::Full,
            Format::Json => args.detail.into(),
        },
    };
    let mut check = |request: CheckRequest| -> lighthouse_session::Result<Checked> {
        match ctx.kept() {
            Some(mut warm) => warm.check((&env::current_dir()?, ctx.config.as_deref()), |_| {
                Ok(request)
            }),
            None => lighthouse_session::check(&session, &request),
        }
    };
    let answer = ask::what_if(&session, &question, &mut check)?;
    let code = answer.code();
    Ok(Reply::data(format, &answer, || answered(&answer))?.with_code(code))
}

/// What `rule check` checks: a document from a file or stdin (`-`), or a
/// rule of the catalog by its id. A name that is both is refused.
pub(crate) fn target(ctx: &Context, source: &str) -> Result<Target> {
    if source == "-" {
        return document(&read_document(source)?);
    }
    let file = Path::new(source).is_file();
    let known = ctx.session()?.catalog.rule(source).is_some();
    match (file, known) {
        (true, true) => Err(format!(
            "`{source}` is both a file and a rule of the catalog: rename the file, or write `./{source}`"
        )
        .into()),
        (true, false) => document(&read_document(source)?),
        (false, true) => Ok(Target::Id(source.to_owned())),
        (false, false) => {
            Err(format!("`{source}` is neither a file nor a rule of the catalog").into())
        }
    }
}

/// The document of `text`, YAML or JSON.
pub(crate) fn document(text: &str) -> Result<Target> {
    parsed(text).map(Target::Document)
}

/// `rule check`.
pub(crate) fn check(
    ctx: &Context,
    target: Target,
    detail: Detail,
    format: Format,
) -> Result<Reply> {
    let checked = consistency::check_rule(&ctx.session()?, target, detail.into())?;
    let code = checked.code();
    Ok(Reply::data(format, &checked, || checked_text(&checked))?.with_code(code))
}

/// `rule test`.
pub(crate) fn test(ctx: &Context, args: &RuleTestArgs, format: Format) -> Result<Reply> {
    let session = ctx.session()?;
    let ran = test_rules(&session, &args.rule, args.language.as_deref(), args.jobs)?;
    let report = RuleTested {
        ok: ran.failures.is_empty(),
        timings: args.timings.then(|| ran.timings.clone()),
        ran,
    };
    let code = if report.ok { exit::OK } else { exit::FOUND };
    let reply = Reply::data(format, &report, || {
        let mut out = String::new();
        for failure in &report.ran.failures {
            let _ = writeln!(out, "FAIL {failure}");
        }
        for skipped in &report.ran.skipped {
            let _ = writeln!(out, "SKIP {skipped}");
        }
        for review in &report.ran.review {
            let _ = writeln!(out, "REVIEW {review}");
        }
        for line in &report.ran.not_applicable {
            let _ = writeln!(out, "N/A {line}");
        }
        for conflict in &report.ran.conflicts {
            let _ = writeln!(out, "CONFLICT {conflict}");
        }
        for incomplete in &report.ran.incomplete {
            let _ = writeln!(out, "INCOMPLETE {incomplete}");
        }
        let _ = writeln!(
            out,
            "rule test: {} rule(s) in {} language(s), {} run(s), {} failure(s), {} skipped, {} review, {} not applicable, {} conflict(s)",
            report.ran.rules,
            report.ran.languages,
            report.ran.runs,
            report.ran.failures.len(),
            report.ran.skipped.len(),
            report.ran.review.len(),
            report.ran.not_applicable.len(),
            report.ran.conflicts.len()
        );
        out
    })?;
    let mut reply = reply.with_code(code);
    if let (Some(timings), Format::Text) = (&report.timings, format) {
        reply.notices.extend(timings.lines());
    }
    Ok(reply)
}

/// `rule eval`.
pub(crate) fn eval(ctx: &Context, args: &RuleEvalArgs, format: Format) -> Result<Reply> {
    let report = model::eval(&EvalRequest {
        rule: args.id.clone(),
        labelling: args.labels.resolve(ctx, Some(&args.id))?,
        candidate: args.check.clone(),
        model: args.model.clone(),
        audit: args.audit,
    })?;
    Reply::data(format, &report, || eval_text(&report))
}

/// A line for each rate by its name, `-` for one that was not measured.
pub(super) fn rate_lines<R: Display>(out: &mut String, rates: &[(&str, Option<R>)]) {
    for (name, rate) in rates {
        let _ = writeln!(
            out,
            "  {name}: {}",
            rate.as_ref().map_or("-".to_owned(), ToString::to_string)
        );
    }
}

/// The lines of a check, worst first.
fn checked_text(checked: &RuleCheck) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{}: {:?} ({:?} basis); decidability {} ({})",
        checked.rule,
        checked.verdict,
        checked.basis,
        checked.decidability,
        checked.decidability_reason
    );
    for c in &checked.contradicts {
        let _ = writeln!(out, "{}", c.told());
        for arrangement in c.witness["arrangements"].as_array().into_iter().flatten() {
            let _ = writeln!(out, "  {} <- {}", arrangement["order"], arrangement["by"]);
        }
    }
    for likely in &checked.likely_implied_by {
        let _ = writeln!(
            out,
            "likely implied by {} [{}]: {}% of {} subjects (empirical)",
            likely.by, likely.language, likely.cofire, likely.subjects
        );
    }
    for i in &checked.conflicts {
        let how = if i.found.introduced {
            "its fix introduces"
        } else {
            "it also breaks"
        };
        let _ = writeln!(
            out,
            "conflicts [{}] example {}: {how} {} at {} ({})",
            i.language,
            i.found.example,
            i.found.with,
            i.found.places.join(", "),
            i.found.message
        );
    }
    for line in &checked.incomplete {
        let _ = writeln!(out, "incomplete: {line}");
    }
    for scope in &checked.bounded {
        let _ = writeln!(
            out,
            "bounded [{}]: no other contradiction among shapes of up to {} declarations (alphabet {}, renderer {})",
            scope.language, scope.declarations, scope.alphabet, scope.renderer
        );
    }
    if !checked.independent_of.is_empty() {
        let _ = writeln!(out, "independent of: {}", checked.independent_of.join(", "));
    }
    for rule in &checked.undecided {
        let _ = writeln!(
            out,
            "undecided: {rule} bears on it and no formal analysis decides it"
        );
    }
    out
}

/// How many of the listed rules have each decidability.
fn decidability_line(items: &[RuleItem]) -> String {
    let count = |wanted: &str| {
        let found = items
            .iter()
            .filter(|i| {
                i.row
                    .decidability
                    .as_ref()
                    .is_some_and(|c| c.decidability.as_str() == wanted)
            })
            .count();
        format!("{wanted} {found}")
    };
    format!(
        "decidability: {}, {}, {}\n",
        count("formal"),
        count("order"),
        count("undecided")
    )
}

/// The answer as text: the verdict, then a line for each finding the edit
/// adds or removes.
fn answered(answer: &Answer) -> String {
    let mut out = format!("{}\n", answer.verdict);
    for (label, delta) in [("fired", &answer.fired), ("cleared", &answer.cleared)] {
        let Delta::Full(items) = delta else { continue };
        for item in items {
            let fix = item.fix.as_ref().map_or(String::new(), |fix| {
                format!(" (fix: {}, {})", fix.safety, fix.by)
            });
            let _ = writeln!(
                out,
                "{label} {}:{}:{}: {} {}: {}{fix}",
                item.path, item.line, item.col, item.severity, item.rule, item.message
            );
        }
    }
    let _ = writeln!(out, "unchanged: {}", answer.unchanged);
    if !answer.undecided.is_empty() {
        let _ = writeln!(
            out,
            "undecided: {} enabled rule(s) a model decides",
            answer.undecided.len()
        );
    }
    for part in &answer.incomplete {
        let path = part
            .path
            .as_ref()
            .map_or("-".to_owned(), |p| p.display().to_string());
        let _ = writeln!(out, "incomplete: {path}: {}", part.reason);
    }
    out
}

fn tally(counts: &std::collections::BTreeMap<String, usize>) -> String {
    if counts.is_empty() {
        return "-".to_owned();
    }
    counts
        .iter()
        .map(|(name, n)| format!("{name} {n}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Writes a rule with `make` once its document parses.
fn write(
    ctx: &Context,
    text: &str,
    format: Format,
    make: fn(&Session, Value, &Attribution) -> Result<Authored>,
) -> Result<Reply> {
    let document: Value = parsed(text)?;
    let done = make(
        &Session::load(ctx.config.as_deref(), &ctx.user)?,
        document,
        &ctx.attribution(None)?,
    )?;
    let verb = if done.created { "created" } else { "updated" };
    Reply::data(format, &done, || {
        let review: String = done
            .test
            .review
            .iter()
            .map(|line| format!("review: {line}\n"))
            .collect();
        format!(
            "{verb} {} at {}\n{}\n{review}",
            done.id,
            done.path.display(),
            done.note
        )
    })
}

/// What `text`, YAML or JSON, says.
fn parsed<T: DeserializeOwned>(text: &str) -> Result<T> {
    serde_norway::from_str(text)
        .map_err(|e| format!("the document is not valid YAML or JSON: {e}").into())
}

fn eval_text(report: &EvalReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{}: {} labelled subject(s); target precision {}{}",
        report.rule,
        report.labelled,
        report.policy.precision,
        report
            .policy
            .recall
            .map_or_else(String::new, |r| format!(", recall {r}"))
    );
    side(&mut out, "current", &report.current);
    if let Some(candidate) = &report.candidate {
        side(&mut out, "candidate", candidate);
    }
    if let Some(rate) = &report.agreement {
        let _ = writeln!(
            out,
            "agreement of the candidate with the current check: {rate}"
        );
    }
    if let Some(meets) = report.meets_policy {
        let _ = writeln!(
            out,
            "verdict: {} the policy (precision {}) by the point estimate",
            if meets { "meets" } else { "does not meet" },
            report.policy.precision
        );
    }
    if let Some(proposal) = &report.proposal {
        let _ = writeln!(
            out,
            "proposal: detach {}: {}; run lighthouse model detach {}",
            proposal.model, proposal.reason, report.rule
        );
    }
    if let Some(path) = &report.audit {
        let _ = writeln!(
            out,
            "audit: label the rows of {} (verdict TP or FP)",
            path.display()
        );
    }
    out
}

fn side(out: &mut String, label: &str, side: &Side) {
    let m = &side.metrics;
    let _ = writeln!(out, "{label} ({}):", side.check);
    if let Some(layer) = &side.layer {
        let _ = writeln!(
            out,
            "  layer 1: {} ({} cross-fitted{})",
            layer.model,
            layer.cross_fitted,
            if layer.refits.is_empty() {
                String::new()
            } else {
                format!(", refits {}", layer.refits.join(", "))
            }
        );
    }
    rate_lines(
        out,
        &[
            ("precision", m.precision),
            ("FPR", m.fpr),
            ("recall", m.recall),
            ("FNR", m.fnr),
            ("selector precision", m.selector_precision),
            ("coverage", m.coverage),
        ],
    );
    let score = |value: Option<f64>| value.map_or_else(|| "-".to_owned(), |v| format!("{v:.3}"));
    let _ = writeln!(
        out,
        "  Brier: {}, ECE: {}, AUROC: {} (answered {} of {} labelled)",
        score(m.brier),
        score(m.ece),
        score(m.auroc),
        m.answered,
        m.labelled
    );
    let _ = writeln!(
        out,
        "  decided by a model: {}, left to review: {}, questions asked: {} (cost {})",
        side.usage.model_decided, side.usage.reviews, side.usage.usage.calls, side.usage.usage.cost
    );
    for notice in &side.notices {
        let _ = writeln!(out, "  note: {notice}");
    }
}
