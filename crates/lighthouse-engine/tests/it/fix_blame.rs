//! Whom a finding that turns up in a file the round did not change is charged
//! to: the changed files its rule read, the whole project or a file of it.

use std::{fs, path::Path};

use lighthouse_engine::{FixBinding, FixReport, FixRun, FixedBy};
use lighthouse_model::ucm::Requirements;
use lighthouse_model::{
    Diagnostic, Fingerprint, LineIndex, Params, Safety, Severity, Span,
    ucm::{EditOp, FixOutcome},
};
use lighthouse_plugin::{
    Checker, CheckerManifest, Context, Error as PluginError, FixRequest, FixRule, Fixer,
    FixerManifest,
};

use crate::support::*;

/// What a rule reads of the model to know whether `fn z` is declared.
#[derive(Clone, Copy)]
enum Reads {
    /// The symbols of `a.toy`.
    File,
    /// The symbols of the project.
    Project,
    /// The symbols of the project, asking after `fn y` in place of `fn z`.
    Other,
}

impl Reads {
    fn declared(self, ctx: &Context) -> bool {
        match self {
            Self::File => ctx
                .model
                .symbols_in(Path::new("a.toy"))
                .any(|symbol| symbol.name == "z"),
            Self::Project => ctx.model.symbols().any(|symbol| symbol.name == "z"),
            Self::Other => ctx.model.symbols().any(|symbol| symbol.name == "y"),
        }
    }
}

/// Reports an error in `ghost.toy` for as long as `fn z` is declared: a finding
/// that appears in a file nobody edited, at the `BOO` it holds if it does.
struct Ghost {
    manifest: CheckerManifest,
    reads: Reads,
}

impl Ghost {
    fn new(reads: Reads) -> Self {
        let mut manifest = Word::new("fake/ghost", "GHOST").manifest().clone();
        manifest.digest = Some("0".to_owned());
        Self { manifest, reads }
    }
}

impl Checker for Ghost {
    fn manifest(&self) -> &CheckerManifest {
        &self.manifest
    }

    fn validate(&self, _: &Params) -> Result<(), PluginError> {
        Ok(())
    }

    fn check(&self, ctx: &Context, _: &Params) -> Result<Vec<Diagnostic>, PluginError> {
        let (file, text) = ctx
            .file
            .ok_or_else(|| PluginError::Failed("no file".into()))?;
        let declared = self.reads.declared(ctx);
        if file.path != Path::new("ghost.toy") || !declared || !text.get().contains("BOO") {
            return Ok(Vec::new());
        }
        let index = LineIndex::new(text.get());
        let at = text.get().find("BOO").unwrap_or_default();
        let len = 3;
        Ok(vec![Diagnostic::new(
            "fake/ghost",
            Severity::Error,
            "z is declared".to_owned(),
            &file.path,
            Span {
                start: index.position(at),
                end: index.position(at + len),
            },
            Fingerprint::new("fake/ghost", "ghost.toy", ""),
        )])
    }
}

/// Cannot judge `ghost.toy` for as long as `fn z` is declared: an incomplete part that
/// appears in a file nobody edited.
struct Murk {
    manifest: CheckerManifest,
    reads: Reads,
}

impl Checker for Murk {
    fn manifest(&self) -> &CheckerManifest {
        &self.manifest
    }

    fn validate(&self, _: &Params) -> Result<(), PluginError> {
        Ok(())
    }

    fn check(&self, ctx: &Context, _: &Params) -> Result<Vec<Diagnostic>, PluginError> {
        let (file, _) = ctx
            .file
            .ok_or_else(|| PluginError::Failed("no file".into()))?;
        let declared = self.reads.declared(ctx);
        if file.path == Path::new("ghost.toy") && declared {
            return Err(PluginError::Incomplete("the file is murky".to_owned()));
        }
        Ok(Vec::new())
    }
}

/// Declares `z` in `a.toy` and `y` in the other files, so that what a file
/// declares is its own.
struct Declaring(FixerManifest);

impl Fixer for Declaring {
    fn manifest(&self) -> &FixerManifest {
        &self.0
    }

    fn fix(&self, request: &FixRequest) -> Result<FixOutcome, PluginError> {
        let declared = if request.file == Path::new("a.toy") {
            "fn z"
        } else {
            "fn y"
        };
        Ok(FixOutcome::Proposed {
            description: "declare".to_owned(),
            ops: vec![EditOp::Replace {
                file: request.file.to_owned(),
                span: request.finding.unwrap().span,
                text: declared.to_owned(),
            }],
            safety: Safety::Safe,
        })
    }
}

/// The toy plugin with the rule above, and a fix that declares `z`; with `murky`,
/// the rule leaves an incomplete part in `ghost.toy` instead of a finding.
fn ghost_plugin(murky: bool, reads: Reads) -> Double {
    let ghost: Box<dyn Checker> = if murky {
        let mut manifest = Word::new("fake/ghost", "GHOST").manifest().clone();
        manifest.digest = Some("0".to_owned());
        Box::new(Murk { manifest, reads })
    } else {
        Box::new(Ghost::new(reads))
    };
    let mut rules = words();
    rules.push(ghost);
    Double::new(
        "fake",
        rules,
        vec![
            Box::new(rewrite("fake/declare", "fn z", Safety::Safe, &[])),
            Box::new(rewrite("fake/declare-bad", "fn z BAD", Safety::Safe, &[])),
            Box::new(rewrite("fake/exorcise", "", Safety::Safe, &[])),
            Box::new(Declaring(fixer("fake/declare-own"))),
        ],
    )
}

/// Fixes the `TODO` of `a.toy` with `fixer`, which declares `z`; `ghost.toy` is
/// where the finding appears, and `calls` tells whether its function calls
/// `z`. With `repair`, the finding in `ghost.toy` has a fix.
fn haunted_by(fixer: &str, ghost: &str, repair: bool) -> (tempfile::TempDir, FixReport) {
    ghosted(fixer, ghost, (repair, false))
}

/// The same; `murky` says the ghost is an incomplete part and not a finding.
fn ghosted(
    fixer: &str,
    ghost: &str,
    (repair, murky): (bool, bool),
) -> (tempfile::TempDir, FixReport) {
    haunting(fixer, ghost, (repair, murky), (Reads::File, &[]))
}

/// The same, over what `reads` of the model the rule reads and the files
/// `also`, which hold a `TODO` that the fixer replaces too.
fn haunting(
    fixer: &str,
    ghost: &str,
    (repair, murky): (bool, bool),
    (reads, also): (Reads, &[&str]),
) -> (tempfile::TempDir, FixReport) {
    let dir = project("fn a\nTODO\n");
    fs::write(dir.path().join("ghost.toy"), ghost).unwrap();
    for name in also {
        fs::write(dir.path().join(name), "fn b\nTODO\n").unwrap();
    }
    let levels = "\"fake/todo\" = \"error\"\n\"fake/bad\" = \"error\"\n\"fake/ghost\" = \"error\"";
    let engine = engine_of(&dir, &[ghost_plugin(murky, reads)], levels);
    let mut plan = plan(fixer, Safety::Safe);
    if repair {
        plan.insert(
            "fake/ghost",
            FixBinding {
                fixer: FixedBy::Fixer("fake/exorcise".to_owned()),
                cap: Safety::Safe,
                languages: Vec::new(),
                rule: FixRule {
                    id: "fake/ghost".to_owned(),
                    requirement: String::new(),
                    context: String::new(),
                },
                requirements: Requirements::default(),
                by: "cel",
            },
        );
    }
    let report = engine.fix(&plan, &FixRun::default()).unwrap();
    (dir, report)
}

fn haunted(calls: bool) -> (tempfile::TempDir, FixReport) {
    let ghost = if calls {
        "fn g\ncall z\nBOO\n"
    } else {
        "fn g\nBOO\n"
    };
    haunted_by("fake/declare", ghost, false)
}

/// Whether the fix of `a.toy` stands.
fn is_kept(dir: &tempfile::TempDir) -> bool {
    text(dir) == "fn a\nfn z\n"
}

#[test]
fn a_finding_that_turns_up_in_an_unchanged_file_charges_the_changed_file_its_rule_read() {
    let (dir, report) = haunted(false);

    assert!(!is_kept(&dir));
    assert!(
        report.notices[0].contains("fake/ghost in ghost.toy"),
        "{:?}",
        report.notices
    );
}

#[test]
fn a_finding_is_charged_to_the_changed_files_its_rule_read_and_to_no_other() {
    let (dir, report) = haunting(
        "fake/declare-own",
        "fn g\nBOO\n",
        (false, false),
        (Reads::File, &["b.toy"]),
    );

    assert!(!is_kept(&dir), "{:?}", report.notices);
    assert_eq!(read(&dir, "b.toy"), "fn b\nfn y\n", "{:?}", report.notices);
}

#[test]
fn a_finding_of_a_rule_that_reads_the_project_is_charged_to_all_the_changed_files() {
    let (dir, report) = haunting(
        "fake/declare-own",
        "fn g\nBOO\n",
        (false, false),
        (Reads::Project, &["b.toy"]),
    );

    assert!(!is_kept(&dir), "{:?}", report.notices);
    assert_eq!(read(&dir, "b.toy"), "fn b\nTODO\n", "{:?}", report.notices);
}

#[test]
fn of_the_files_a_rule_read_those_that_reach_the_finding_are_charged_first() {
    let (dir, report) = haunting(
        "fake/declare-own",
        "fn g\ncall z\nBOO\n",
        (false, false),
        (Reads::Project, &["b.toy"]),
    );

    assert!(!is_kept(&dir), "{:?}", report.notices);
    assert_eq!(read(&dir, "b.toy"), "fn b\nfn y\n", "{:?}", report.notices);
}

#[test]
fn a_finding_the_nearest_file_did_not_cause_is_charged_to_the_rest_next() {
    let (dir, report) = haunting(
        "fake/declare-own",
        "fn g\ncall z\nBOO\n",
        (false, false),
        (Reads::Other, &["b.toy"]),
    );

    assert_eq!(read(&dir, "b.toy"), "fn b\nTODO\n", "{:?}", report.notices);
    let finished = &report.finished.diagnostics;
    assert!(
        finished.iter().all(|d| d.rule_id != "fake/ghost"),
        "{finished:?}"
    );
}

/// Replaces the `TODO` with a declaration of `z` that `fake/bad` reports, and
/// declines where the model holds a `z` the text does not.
struct Indexed(FixerManifest);

impl Fixer for Indexed {
    fn manifest(&self) -> &FixerManifest {
        &self.0
    }

    fn fix(&self, request: &FixRequest) -> Result<FixOutcome, PluginError> {
        let stale = request.project.symbols().any(|symbol| symbol.name == "z");
        if stale && !request.text.contains("fn z") {
            return Ok(FixOutcome::Declined {
                reason: "asked over the index of an undone text".to_owned(),
            });
        }
        Ok(FixOutcome::Proposed {
            description: "declare".to_owned(),
            ops: vec![EditOp::Replace {
                file: request.file.to_owned(),
                span: request.finding.unwrap().span,
                text: "fn z BAD".to_owned(),
            }],
            safety: Safety::Safe,
        })
    }
}

#[test]
fn a_round_undone_whole_leaves_the_reason_it_was_undone_for() {
    let dir = project("fn a\nTODO\n");
    let plugin = Double::new(
        "fake",
        words(),
        vec![Box::new(Indexed(fixer("fake/indexed")))],
    );
    let levels = "\"fake/todo\" = \"error\"\n\"fake/bad\" = \"error\"";
    let engine = engine_of(&dir, &[plugin], levels);

    let report = engine
        .fix(&plan("fake/indexed", Safety::Safe), &FixRun::default())
        .unwrap();

    assert_eq!(text(&dir), "fn a\nTODO\n");
    let reason = &report.declined[0].reason;
    assert!(
        reason.starts_with("rolled back: it introduced a finding of"),
        "{reason}"
    );
}

#[test]
fn a_gap_that_turns_up_in_an_unchanged_file_charges_only_the_files_that_reach_it() {
    let far = ghosted("fake/declare", "fn g\nBOO\n", (false, true));
    let near = ghosted("fake/declare", "fn g\ncall z\nBOO\n", (false, true));

    assert!(is_kept(&far.0), "{:?}", far.1.notices);
    assert!(!is_kept(&near.0));
    assert!(near.1.notices[0].contains("murky"), "{:?}", near.1.notices);
}

#[test]
fn a_dependent_that_a_fix_breaks_is_repaired_by_the_safe_fix_of_its_own_finding() {
    let (dir, report) = haunted_by("fake/declare", "fn g\nBOO\n", true);

    assert!(is_kept(&dir), "{:?}", report.notices);
    assert_eq!(read(&dir, "ghost.toy"), "fn g\n\n");
    assert!(report.notices.is_empty(), "{:?}", report.notices);
    let repair = report.applied.iter().find(|a| a.rule_id == "fake/ghost");
    assert!(repair.is_some_and(|a| a.follow_up), "{:?}", report.applied);
    // The first check, the change, and the safe fix that followed it.
    assert_eq!(checks_per_round(&report), [(1, 3)]);
}

#[test]
fn the_repair_of_a_dependent_is_undone_with_the_change_that_called_for_it() {
    let (dir, report) = haunted_by("fake/declare-bad", "fn g\nBOO\n", true);

    assert_eq!(text(&dir), "fn a\nTODO\n", "{:?}", report.notices);
    assert_eq!(read(&dir, "ghost.toy"), "fn g\nBOO\n");
    assert!(report.applied.is_empty(), "{:?}", report.applied);
    // The change and its follow-up are rolled back to the state the round began
    // from, which is checked again for the index to follow.
    assert_eq!(checks_per_round(&report), [(1, 4)]);
}

/// Replaces the `TODO` with `DONE`, but with `BAD` in `b.toy`.
struct Selective(FixerManifest);

impl Fixer for Selective {
    fn manifest(&self) -> &FixerManifest {
        &self.0
    }

    fn fix(&self, request: &FixRequest) -> Result<FixOutcome, PluginError> {
        let broken = request.file == Path::new("b.toy");
        Ok(FixOutcome::Proposed {
            description: "replace".to_owned(),
            ops: vec![EditOp::Replace {
                file: request.file.to_owned(),
                span: request.finding.unwrap().span,
                text: if broken { "BAD" } else { "DONE" }.to_owned(),
            }],
            safety: Safety::Safe,
        })
    }
}

#[test]
fn of_unrelated_sources_only_the_one_whose_fix_broke_its_own_file_is_rolled_back() {
    let dir = project("fn a\nTODO\n");
    for file in ["b.toy", "c.toy"] {
        fs::write(dir.path().join(file), "fn x\nTODO\n").unwrap();
    }
    let unrelated = Double::new(
        "fake",
        words(),
        vec![Box::new(Selective(fixer("fake/selective")))],
    );
    let levels = "\"fake/todo\" = \"error\"\n\"fake/bad\" = \"error\"";
    let engine = engine_of(&dir, &[unrelated], levels);

    let report = engine
        .fix(&plan("fake/selective", Safety::Safe), &FixRun::default())
        .unwrap();

    assert_eq!(read(&dir, "a.toy"), "fn a\nDONE\n", "{:?}", report.notices);
    assert_eq!(read(&dir, "b.toy"), "fn x\nTODO\n");
    assert_eq!(read(&dir, "c.toy"), "fn x\nDONE\n");
    assert!(
        report
            .notices
            .iter()
            .all(|note| note.starts_with("rolled back b.toy")),
        "{:?}",
        report.notices
    );
}
