//! A fix that reads nothing of its finding is made once per file and shown
//! once, whatever the findings of the file.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use lighthouse_engine::{Engine, FixPlan, FixReport, FixRun, cache};
use lighthouse_model::{
    Diagnostic, Fingerprint, LineIndex, Params, Position, Safety, Span,
    ucm::{EditOp, FixOutcome, Node, Owner, SymbolId, SymbolKind},
};
use lighthouse_plugin::{
    Checker, CheckerManifest, Comments, Context, Error as PluginError, FixRequest, Fixer,
    FixerManifest,
};
use lighthouse_spec::FixScope;
use tempfile::TempDir;

use crate::support::*;

const FINDINGS: usize = 100;

/// Replaces every `TODO` of its file with `with`, and counts how often it is
/// asked. It reads no finding.
struct Whole {
    manifest: FixerManifest,
    with: &'static str,
    safety: Safety,
    asked: Arc<AtomicUsize>,
}

impl Fixer for Whole {
    fn manifest(&self) -> &FixerManifest {
        &self.manifest
    }

    fn per_file(&self, _: &str) -> bool {
        true
    }

    fn fix(&self, request: &FixRequest) -> Result<FixOutcome, PluginError> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        let index = LineIndex::new(request.text);
        let ops = request
            .text
            .match_indices("TODO")
            .map(|(at, found)| EditOp::Replace {
                file: request.file.to_owned(),
                span: lighthouse_model::Span {
                    start: index.position(at),
                    end: index.position(at + found.len()),
                },
                text: self.with.to_owned(),
            })
            .collect();
        Ok(FixOutcome::Proposed {
            description: "settle the file".to_owned(),
            ops,
            safety: self.safety,
        })
    }
}

struct Fixture {
    dir: TempDir,
    _cache: TempDir,
    engine: Engine,
    asked: Arc<AtomicUsize>,
}

fn fixture(findings: usize, with: &'static str, safety: Safety) -> Fixture {
    let dir = project(&"TODO\n".repeat(findings));
    let cache_dir = tempfile::tempdir().unwrap();
    let asked = Arc::new(AtomicUsize::new(0));
    let whole = Whole {
        manifest: fixer("fake/whole"),
        with,
        safety,
        asked: Arc::clone(&asked),
    };
    let mut fixers = shared_fixers();
    fixers.push(Box::new(whole));
    let levels = "\"fake/todo\" = \"error\"\n\"fake/bad\" = \"error\"";
    let engine = engine_of(&dir, &[Double::new("fake", words(), fixers)], levels)
        .with_cache(cache_dir.path().to_path_buf(), cache::DEFAULT_LIMIT);
    Fixture {
        dir,
        _cache: cache_dir,
        engine,
        asked,
    }
}

fn whole(cap: Safety) -> FixPlan {
    plan("fake/whole", cap)
}

fn previews_of(report: &FixReport) -> usize {
    report
        .applied
        .iter()
        .filter(|a| a.preview.is_some())
        .count()
}

fn changes_of(report: &FixReport) -> usize {
    let changes: std::collections::BTreeSet<_> =
        report.applied.iter().map(|a| (a.round, &a.fix)).collect();
    changes.len()
}

#[test]
fn the_findings_of_a_file_are_answered_by_one_fix_and_one_preview() {
    let fixture = fixture(FINDINGS, "DONE", Safety::Safe);
    let run = FixRun {
        dry_run: true,
        ..FixRun::default()
    };

    let report = fixture.engine.fix(&whole(Safety::Safe), &run).unwrap();

    assert_eq!(fixture.asked.load(Ordering::Relaxed), 1);
    assert_eq!(report.applied.len(), FINDINGS, "{:?}", report.declined);
    assert_eq!(changes_of(&report), 1);
    assert_eq!(previews_of(&report), 1);
}

#[test]
fn any_fingerprint_of_a_withheld_fix_applies_it() {
    let fixture = fixture(FINDINGS, "DONE", Safety::Unsafe);
    let shown = fixture
        .engine
        .fix(&whole(Safety::Unsafe), &FixRun::default())
        .unwrap();
    assert_eq!(shown.previews.len(), 1, "{:?}", shown.declined);
    assert_eq!(shown.previews[0].batch.len(), FINDINGS);
    let other = shown.finished.diagnostics[FINDINGS / 2].fingerprint.clone();
    assert_ne!(other, shown.previews[0].preview.fingerprint);

    let applied = fixture
        .engine
        .fix(
            &whole(Safety::Unsafe),
            &FixRun {
                fingerprints: vec![other.as_str().to_owned()],
                unsafe_fixes: Some(true),
                ..FixRun::default()
            },
        )
        .unwrap();

    assert_eq!(applied.applied.len(), FINDINGS, "{:?}", applied.declined);
    assert_eq!(changes_of(&applied), 1);
    assert_eq!(text(&fixture.dir), "DONE\n".repeat(FINDINGS));
}

#[test]
fn a_named_finding_reports_every_finding_of_the_fix_of_its_file() {
    let fixture = fixture(FINDINGS, "DONE", Safety::Safe);
    let found = fixture
        .engine
        .fix(
            &whole(Safety::Safe),
            &FixRun {
                dry_run: true,
                ..FixRun::default()
            },
        )
        .unwrap();
    let named = found.applied[FINDINGS / 2].fingerprint.clone();
    let hidden = found.applied[1].fingerprint.clone();

    let applied = fixture
        .engine
        .fix(
            &whole(Safety::Safe),
            &FixRun {
                fingerprints: vec![named.as_str().to_owned()],
                skip: [hidden.clone()].into(),
                ..FixRun::default()
            },
        )
        .unwrap();

    assert_all_but(&applied, &hidden);
}

/// Every finding but `hidden` is reported fixed, by one change.
fn assert_all_but(report: &FixReport, hidden: &Fingerprint) {
    assert_eq!(report.applied.len(), FINDINGS - 1, "{:?}", report.declined);
    assert!(report.applied.iter().all(|a| a.fingerprint != *hidden));
    assert!(report.declined.is_empty(), "{:?}", report.declined);
    assert_eq!(changes_of(report), 1);
}

#[test]
fn a_fix_with_a_follow_up_is_still_shown_once() {
    let mut both = whole(Safety::Unsafe);
    // What the fix leaves behind, a safe fix of `fake/bad` clears.
    let follow = plan_of("fake/bad", "fake/to-done", Safety::Safe);
    both.insert("fake/bad", follow.get("fake/bad").unwrap().clone());
    let fixture = fixture(3, "BAD", Safety::Unsafe);
    let run = FixRun {
        rules: vec!["fake/todo".to_owned()],
        ..FixRun::default()
    };

    let report = fixture.engine.fix(&both, &run).unwrap();

    assert_eq!(report.previews.len(), 1, "{:?}", report.declined);
    assert_eq!(report.previews[0].batch.len(), 3);
    let hunks = &report.previews[0].preview.files[0].hunks;
    assert!(hunks.contains("+DONE") && !hunks.contains("BAD"), "{hunks}");
}

#[test]
fn a_fix_held_to_the_symbol_is_asked_for_each_finding() {
    let fixture = fixture(3, "DONE", Safety::Safe);
    let plan = whole(Safety::Safe).with_scope("fake/todo", FixScope::Symbol);

    fixture.engine.fix(&plan, &FixRun::default()).unwrap();

    assert_eq!(fixture.asked.load(Ordering::Relaxed), 3);
}

/// [`Word`] on `TODO`, each finding naming the function of its line.
struct OfFunction(Word);

impl Checker for OfFunction {
    fn manifest(&self) -> &CheckerManifest {
        self.0.manifest()
    }

    fn validate(&self, params: &Params) -> Result<(), PluginError> {
        self.0.validate(params)
    }

    fn check(&self, ctx: &Context, params: &Params) -> Result<Vec<Diagnostic>, PluginError> {
        let text = ctx.file.map_or("", |(_, text)| text.get());
        let mut found = self.0.check(ctx, params)?;
        for d in &mut found {
            let line = text.lines().nth(d.span.start.line as usize - 1);
            d.symbol = line
                .and_then(|l| l.strip_prefix("fn "))
                .and_then(|l| l.split_whitespace().next())
                .map(|name| function(name).as_str().to_owned());
        }
        Ok(found)
    }
}

fn function(name: &str) -> SymbolId {
    SymbolId::new("m", &[], name, SymbolKind::Function)
}

/// Settles the finding, and puts the functions of `b.toy` in the order of
/// their names.
struct Elsewhere(FixerManifest);

impl Fixer for Elsewhere {
    fn manifest(&self) -> &FixerManifest {
        &self.0
    }

    fn fix(&self, request: &FixRequest) -> Result<FixOutcome, PluginError> {
        Ok(FixOutcome::Proposed {
            description: "settle and order".to_owned(),
            ops: vec![
                EditOp::Replace {
                    file: request.file.to_owned(),
                    span: request.finding.unwrap().span,
                    text: "DONE".to_owned(),
                },
                EditOp::Reorder {
                    owner: Owner::File("b.toy".into()),
                    order: ["a", "b", "c"]
                        .map(|name| Node::Symbol(function(name)))
                        .to_vec(),
                },
            ],
            safety: Safety::Safe,
        })
    }
}

#[test]
fn a_reorder_of_another_file_leaves_what_is_hidden_there() {
    for scope in [FixScope::References, FixScope::Files] {
        reorders_around_the_hidden_one(scope);
    }
}

fn reorders_around_the_hidden_one(scope: FixScope) {
    let dir = project("fn t TODO\n");
    std::fs::write(dir.path().join("b.toy"), "fn c TODO\nfn b\nfn a\ncall t\n").unwrap();
    let checkers: Vec<Box<dyn Checker>> =
        vec![Box::new(OfFunction(Word::new("fake/todo", "TODO")))];
    let fixers: Vec<Box<dyn Fixer>> = vec![Box::new(Elsewhere(fixer("fake/elsewhere")))];
    let engine = engine_of(
        &dir,
        &[Double::new("fake", checkers, fixers)],
        "\"fake/todo\" = \"error\"",
    );
    let plan = plan("fake/elsewhere", Safety::Safe).with_scope("fake/todo", scope);
    let found = engine
        .fix(
            &plan,
            &FixRun {
                rules: vec!["fake/bad".to_owned()],
                ..FixRun::default()
            },
        )
        .unwrap();
    let of = |file: &str| {
        let diagnostics = &found.finished.diagnostics;
        let d = diagnostics.iter().find(|d| d.file.ends_with(file)).unwrap();
        d.fingerprint.clone()
    };

    let report = engine
        .fix(
            &plan,
            &FixRun {
                fingerprints: vec![of("a.toy").as_str().to_owned()],
                skip: [of("b.toy")].into(),
                ..FixRun::default()
            },
        )
        .unwrap();

    assert_eq!(report.applied.len(), 1, "{:?}", report.declined);
    assert_eq!(read(&dir, "b.toy"), "fn c TODO\nfn a\nfn b\ncall t\n");
}

/// Settles the finding it is asked for. While the hidden finding on `line` of
/// `b.toy` is there it ends it in passing, and afterwards it puts that file in
/// the order of its names.
struct InPassing {
    manifest: FixerManifest,
    line: u32,
}

impl Fixer for InPassing {
    fn manifest(&self) -> &FixerManifest {
        &self.manifest
    }

    fn fix(&self, request: &FixRequest) -> Result<FixOutcome, PluginError> {
        let mut ops = vec![EditOp::Replace {
            file: request.file.to_owned(),
            span: request.finding.unwrap().span,
            text: "DONE".to_owned(),
        }];
        // Two `TODO` in the file: the first round.
        ops.push(if request.text.matches("TODO").count() > 1 {
            EditOp::Replace {
                file: "b.toy".into(),
                span: span_on(self.line, "fn c ", "TODO"),
                text: "gone".to_owned(),
            }
        } else {
            EditOp::Reorder {
                owner: Owner::File("b.toy".into()),
                order: ["a", "b", "c"]
                    .map(|name| Node::Symbol(function(name)))
                    .to_vec(),
            }
        });
        Ok(FixOutcome::Proposed {
            description: "settle".to_owned(),
            ops,
            safety: Safety::Safe,
        })
    }
}

fn span_on(line: u32, before: &str, word: &str) -> Span {
    let at = |col: usize| Position {
        line,
        col: u32::try_from(col + 1).unwrap(),
    };
    Span {
        start: at(before.len()),
        end: at(before.len() + word.len()),
    }
}

/// Fixes `a.toy`, whose two rounds end the hidden finding of `c` in `b.toy`
/// and then order that file, and returns that file. `b` is its text, `line`
/// the one of `c`; a finding no directive of `b` allows is hidden by a
/// judgment.
fn ordered_after_the_hidden_finding_ended(b: &str, line: u32) -> String {
    let dir = project("fn x TODO\nfn y TODO\n");
    std::fs::write(dir.path().join("b.toy"), b).unwrap();
    let checkers: Vec<Box<dyn Checker>> =
        vec![Box::new(OfFunction(Word::new("fake/todo", "TODO")))];
    let in_passing = InPassing {
        manifest: fixer("fake/passing"),
        line,
    };
    let commented = toy().with_comments(Comments::line("//"));
    let double = Double::new("fake", checkers, vec![Box::new(in_passing)])
        .with_languages(vec![Box::new(Toy(commented))]);
    let engine = engine_of(&dir, &[double], "\"fake/todo\" = \"error\"");
    let plan = plan("fake/passing", Safety::Safe);
    let found = engine
        .fix(
            &plan,
            &FixRun {
                rules: vec!["fake/bad".to_owned()],
                ..FixRun::default()
            },
        )
        .unwrap();
    let diagnostics = &found.finished.diagnostics;
    let judged = diagnostics.iter().filter(|d| d.file.ends_with("b.toy"));

    let report = engine
        .fix(
            &plan,
            &FixRun {
                skip: judged.map(|d| d.fingerprint.clone()).collect(),
                ..FixRun::default()
            },
        )
        .unwrap();

    assert_eq!(report.applied.len(), 2, "{:?}", report.declined);
    read(&dir, "b.toy")
}

#[test]
fn what_a_judgment_hid_in_a_round_is_held_in_the_ones_after_it() {
    let b = "fn c TODO\nfn b\nfn a\ncall x\ncall y\n";

    let ordered = ordered_after_the_hidden_finding_ended(b, 1);

    assert_eq!(ordered, "fn c gone\nfn a\nfn b\ncall x\ncall y\n");
}

#[test]
fn what_a_directive_hid_in_a_round_is_held_in_the_ones_after_it() {
    let allowed = "// lighthouse:disable-next-line fake/todo -- kept first\n";
    let b = format!("{allowed}fn c TODO\nfn b\nfn a\ncall x\ncall y\n");

    let ordered = ordered_after_the_hidden_finding_ended(&b, 2);

    assert_eq!(
        ordered,
        format!("{allowed}fn c gone\nfn a\nfn b\ncall x\ncall y\n")
    );
}
