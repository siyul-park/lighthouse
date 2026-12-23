//! `check`, and `fix`: analyze the project, apply the fixes the catalog names,
//! verified, and report.

use std::{collections::BTreeMap, env, time::Instant};

use lighthouse_model::exit;
use lighthouse_report::Format;
use lighthouse_session::{
    CheckRequest, Checked, FailOn, ModelOptions, Session,
    fix::{self, Fixed, Selection, Targets},
};

use crate::surface::{
    Result,
    args::{CheckArgs, FixArgs},
    commands::CheckCommand,
    reply::{self, CheckFormat, Context, Reply},
};

/// Checks the project, fixing first when asked, and reports. The exit code
/// says whether the findings fail the run. With `--fix` the report is that of
/// the project after the fix, and the fix run is told in its `notices`.
pub(crate) fn check(ctx: &Context, command: &CheckCommand) -> Result<Reply> {
    let started = Instant::now();
    let args = &command.args;
    if args.changed && args.diff.is_some() {
        return Err("`changed` and `diff` are alternatives".into());
    }
    let mut notices = Vec::new();
    let mut shown = BTreeMap::new();
    let mut properties = serde_json::Map::new();
    let mut fix_timings = Vec::new();
    // What the fix could not analyze, which the report after it says too.
    let mut parts = Vec::new();
    if command.fix {
        let selection = FixArgs {
            paths: args.paths.clone(),
            rule: args.rule.clone(),
            fingerprints: command.fingerprint.clone(),
            no_models: args.no_models,
            options: command.options.clone(),
        };
        let done = apply(ctx, &selection, !args.no_store, !args.no_cache)?;
        if command.process.timings {
            fix_timings = done.timings.lines(done.rounds);
        }
        notices = done.lines();
        shown = done.shown.clone();
        properties = done.properties();
        parts.clone_from(&done.parts);
        if command.options.dry_run && command.format == CheckFormat::Text {
            let mut reply = Reply::text(done.diff).with_notices(&notices);
            // No check follows to say that the run was incomplete.
            if !done.incomplete.is_empty() && !args.allow_incomplete {
                reply.code = exit::INCOMPLETE;
            }
            return Ok(reply);
        }
    }
    let mut checked = analyze(ctx, args)?;
    notices.append(&mut checked.notices);
    checked.notices = notices;
    checked.run.incomplete.append(&mut parts);
    checked.run.incomplete.sort();
    checked.run.incomplete.dedup();
    let reporting = Instant::now();
    let mut reply = match command.format {
        CheckFormat::Json => Reply::json(&checked.report(args.detail.into(), args.limit))?,
        CheckFormat::Sarif => {
            Reply::text(checked.sarif_with_fixes(args.limit, &shown, &properties))
        }
        CheckFormat::Text => Reply::text(checked.render(Format::Text, args.limit)),
    }
    .with_notices(&checked.notices);
    if command.process.timings {
        reply.notices.extend(fix_timings);
        reply.notices.extend(
            checked
                .run
                .timings
                .lines(reporting.elapsed(), started.elapsed()),
        );
    }
    reply.code = checked.run.exit_code(
        FailOn {
            strict: args.strict,
            max_warnings: args.max_warnings,
        },
        args.allow_incomplete,
    );
    Ok(reply)
}

/// The `fix` tool: fix, and say what happened.
pub(crate) fn fix(ctx: &Context, args: &FixArgs, format: reply::Format) -> Result<Reply> {
    let fixed = apply(ctx, args, true, true)?;
    let reply = Reply::data(format, &fixed, || fixed.diff.clone())?;
    Ok(reply.with_notices(&fixed.lines()))
}

/// Analyzes the project and keeps what the arguments report.
fn analyze(ctx: &Context, args: &CheckArgs) -> Result<Checked> {
    let request = |session: &Session| {
        Ok(CheckRequest {
            paths: ctx.paths(&session.root, &args.paths)?,
            changed: args.changed,
            diff: args.diff.clone(),
            rules: args.rule.clone(),
            store: !args.no_store,
            cache: !args.no_cache,
            models: ModelOptions {
                off: args.no_models,
                all: args.all_models,
                ..ModelOptions::default()
            },
            record_model_labels: args.record_model_labels,
            ..CheckRequest::default()
        })
    };
    match ctx.kept() {
        Some(mut warm) => warm.check((&env::current_dir()?, ctx.config.as_deref()), request),
        None => {
            let session = Session::load(ctx.config.as_deref(), &ctx.user)?;
            lighthouse_session::check(&session, &request(&session)?)
        }
    }
}

/// Fixes what `args` selects. `store` says whether the run is remembered and
/// `cache` whether the answers of models are kept.
fn apply(ctx: &Context, args: &FixArgs, store: bool, cache: bool) -> Result<Fixed> {
    if ctx.confined()
        && args.fingerprints.is_empty()
        && args.paths.is_empty()
        && args.rule.is_empty()
    {
        return Err(
            "name what to fix: `fingerprints` of findings, `paths`, or `rule`; a fix never defaults to the whole project"
                .into(),
        );
    }
    let session = Session::load(ctx.config.as_deref(), &ctx.user)?;
    let request = Selection {
        targets: Targets {
            paths: ctx.paths(&session.root, &args.paths)?,
            fingerprints: args.fingerprints.clone(),
            rules: args.rule.clone(),
        },
        dry_run: args.options.dry_run,
        unsafe_fixes: args.options.unsafe_permission(),
        fixer: args.options.fixer.clone(),
        store,
        models: ModelOptions {
            off: args.no_models,
            ..ModelOptions::default()
        },
        cache,
    };
    fix::run(&session, &request)
}
