//! The orchestrator's guarantees: verification in memory, a write at the end only,
//! trust, eligibility, containment and the stop conditions.

use std::{
    fs,
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};

use lighthouse_engine::{FixBinding, FixPlan, FixRun};
use lighthouse_model::ucm::{Requirement, Requirements};
use lighthouse_model::{
    Diagnostic, Params, Safety,
    ucm::{EditOp, FixOutcome},
};
use lighthouse_plugin::{
    Checker, CheckerManifest, Context, Error as PluginError, FixRequest, Fixer, FixerManifest,
};

use crate::support::*;

#[test]
fn a_dry_run_verifies_in_memory_and_leaves_the_disk_byte_identical() {
    let dir = project("fn a\nTODO here\n");
    let path = dir.path().join("a.toy");
    let before = fs::read(&path).unwrap();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let engine = engine(&dir, "");
    let run = FixRun {
        dry_run: true,
        ..FixRun::default()
    };

    let report = engine
        .fix(&plan("fake/to-done", Safety::Safe), &run)
        .unwrap();

    assert_eq!(report.changes[0].after, "fn a\nDONE here\n");
    assert!(
        report.finished.diagnostics.is_empty(),
        "verified on the overlay"
    );
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
    let leftovers: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
    assert_eq!(leftovers.len(), 1, "no temporary files");
}

#[test]
fn a_file_that_changed_since_it_was_read_is_skipped_and_its_fix_is_declined() {
    let dir = project("TODO\n");
    let path = dir.path().join("a.toy");
    // A fixer that edits the file behind the orchestrator's back while it
    // proposes, as an editor saving would.
    struct Meddle(FixerManifest, std::path::PathBuf);
    impl Fixer for Meddle {
        fn manifest(&self) -> &FixerManifest {
            &self.0
        }
        fn fix(&self, request: &FixRequest) -> Result<FixOutcome, PluginError> {
            fs::write(&self.1, "TODO\n// edited elsewhere\n").unwrap();
            Ok(FixOutcome::Proposed {
                description: "meddle".to_owned(),
                ops: vec![EditOp::Replace {
                    file: request.file.to_owned(),
                    span: request.finding.unwrap().span,
                    text: "DONE".to_owned(),
                }],
                safety: Safety::Safe,
            })
        }
    }
    let engine = engine_of(
        &dir,
        &[Double::new(
            "meddle",
            vec![Box::new(Word::new("meddle/todo", "TODO"))],
            vec![Box::new(Meddle(fixer("meddle/meddle"), path.clone()))],
        )],
        r#""meddle/todo" = "error""#,
    );
    let plan = plan_of("meddle/todo", "meddle/meddle", Safety::Safe);

    let report = engine.fix(&plan, &FixRun::default()).unwrap();

    assert_eq!(
        text(&dir),
        "TODO\n// edited elsewhere\n",
        "the other edit survives"
    );
    assert!(report.applied.is_empty());
    assert!(report.changes.is_empty());
    assert!(
        report.declined[0].reason.contains("changed concurrently"),
        "{:?}",
        report.declined
    );
}

#[test]
fn a_fix_not_written_for_a_change_to_its_file_is_declined_at_its_finding() {
    let dir = project("\nTODO\n");
    fs::write(dir.path().join("b.toy"), "TODO\n").unwrap();
    let path = dir.path().join("a.toy");
    // Edits `a.toy` behind the run's back once its fix stands in the texts of
    // the run: while the second round proposes, for the finding of `b.toy`
    // that the first round left.
    struct Late(FixerManifest, std::path::PathBuf, AtomicUsize);
    impl Fixer for Late {
        fn manifest(&self) -> &FixerManifest {
            &self.0
        }
        fn fix(&self, request: &FixRequest) -> Result<FixOutcome, PluginError> {
            let other = request.file != Path::new("a.toy");
            if other && self.2.fetch_add(1, Ordering::SeqCst) > 0 {
                fs::write(&self.1, "\nTODO\n// edited elsewhere\n").unwrap();
                return Ok(FixOutcome::declined("enough"));
            }
            Ok(FixOutcome::Proposed {
                description: "late".to_owned(),
                ops: vec![EditOp::Replace {
                    file: request.file.to_owned(),
                    span: request.finding.unwrap().span,
                    text: if other { "x TODO" } else { "DONE" }.to_owned(),
                }],
                safety: Safety::Safe,
            })
        }
    }
    let engine = engine_of(
        &dir,
        &[Double::new(
            "late",
            vec![Box::new(Word::new("late/todo", "TODO"))],
            vec![Box::new(Late(
                fixer("late/late"),
                path.clone(),
                AtomicUsize::new(0),
            ))],
        )],
        r#""late/todo" = "error""#,
    );
    let plan = plan_of("late/todo", "late/late", Safety::Safe);

    let report = engine.fix(&plan, &FixRun::default()).unwrap();

    let declined = report
        .declined
        .iter()
        .find(|d| d.file == Path::new("a.toy"))
        .expect("the fix of a.toy is declined");
    assert!(declined.reason.contains("not written"), "{declined:?}");
    assert_eq!(declined.line, 2, "at its finding");
}

#[test]
fn a_named_fixer_needs_the_rules_or_fingerprints_it_is_for() {
    let dir = project("TODO\n");
    let engine = engine(&dir, "");
    let run = FixRun {
        fixer: Some("fake/to-done".to_owned()),
        ..FixRun::default()
    };

    let error = engine.fix(&FixPlan::default(), &run).unwrap_err();

    assert!(
        error
            .to_string()
            .contains("needs the rules or fingerprints"),
        "{error}"
    );
}

#[test]
fn an_unsafe_fix_is_asked_for_once_while_the_code_stands() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    struct Counting(FixerManifest);
    impl Fixer for Counting {
        fn manifest(&self) -> &FixerManifest {
            &self.0
        }
        fn fix(&self, _: &FixRequest) -> Result<FixOutcome, PluginError> {
            ASKED.fetch_add(1, Ordering::SeqCst);
            Ok(FixOutcome::declined("asked"))
        }
    }
    let dir = project("TODO\n");
    let engine = engine_of(
        &dir,
        &[Double::new(
            "count",
            vec![Box::new(Word::new("count/todo", "TODO"))],
            vec![Box::new(Counting(fixer("count/count")))],
        )],
        r#""count/todo" = "error""#,
    );
    let plan = plan_of("count/todo", "count/count", Safety::Unsafe);

    engine.fix(&plan, &FixRun::default()).unwrap();
    assert_eq!(
        ASKED.load(Ordering::SeqCst),
        1,
        "an unsafe fix is asked for, to be previewed"
    );

    let run = FixRun {
        unsafe_fixes: Some(true),
        ..FixRun::default()
    };
    engine.fix(&plan, &run).unwrap();
    assert_eq!(
        ASKED.load(Ordering::SeqCst),
        1,
        "the fix of the same finding over the same code is not asked for again"
    );
}

#[test]
fn a_change_to_one_file_asks_for_the_fixes_of_that_file_alone_and_an_undo_asks_for_none() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    struct Counting(FixerManifest);
    impl Fixer for Counting {
        fn manifest(&self) -> &FixerManifest {
            &self.0
        }
        fn fix(&self, request: &FixRequest) -> Result<FixOutcome, PluginError> {
            ASKED.fetch_add(1, Ordering::SeqCst);
            Ok(FixOutcome::declined(request.text.len().to_string()))
        }
    }
    let dir = project("TODO\n");
    let other = dir.path().join("b.toy");
    fs::write(&other, "TODO\n").unwrap();
    let engine = engine_of(
        &dir,
        &[Double::new(
            "count",
            vec![Box::new(Word::new("count/todo", "TODO"))],
            vec![Box::new(Counting(fixer("count/count")))],
        )],
        r#""count/todo" = "error""#,
    );
    let plan = plan_of("count/todo", "count/count", Safety::Safe);
    let asked = || ASKED.load(Ordering::SeqCst);

    engine.fix(&plan, &FixRun::default()).unwrap();
    assert_eq!(asked(), 2, "one fix for each file");

    fs::write(&other, "TODO\nand more\n").unwrap();
    engine.fix(&plan, &FixRun::default()).unwrap();
    assert_eq!(
        asked(),
        3,
        "the file that changed is asked again, not the other"
    );

    fs::write(&other, "TODO\n").unwrap();
    engine.fix(&plan, &FixRun::default()).unwrap();
    assert_eq!(asked(), 3, "the text is as it was: nothing is asked");
}

#[test]
fn a_proposal_whose_edits_overlap_each_other_is_declined() {
    struct Twice(FixerManifest);
    impl Fixer for Twice {
        fn manifest(&self) -> &FixerManifest {
            &self.0
        }
        fn fix(&self, request: &FixRequest) -> Result<FixOutcome, PluginError> {
            let edit = |text: &str| EditOp::Replace {
                file: request.file.to_owned(),
                span: request.finding.unwrap().span,
                text: text.to_owned(),
            };
            Ok(FixOutcome::Proposed {
                description: "twice".to_owned(),
                ops: vec![edit("A"), edit("B")],
                safety: Safety::Safe,
            })
        }
    }
    let dir = project("TODO\n");
    let engine = engine_of(
        &dir,
        &[Double::new(
            "twin",
            vec![Box::new(Word::new("twin/todo", "TODO"))],
            vec![Box::new(Twice(fixer("twin/twin")))],
        )],
        r#""twin/todo" = "error""#,
    );
    let plan = plan_of("twin/todo", "twin/twin", Safety::Safe);

    let report = engine.fix(&plan, &FixRun::default()).unwrap();

    assert_eq!(text(&dir), "TODO\n");
    assert!(
        report.declined[0].reason.contains("overlap each other"),
        "{:?}",
        report.declined
    );
}

#[test]
fn fixes_that_undo_each_other_stop_the_run_and_name_their_rules() {
    // One rule flags TODO and BAD alike and its fixer turns each into the
    // other: no round makes anything worse, and the texts repeat.
    struct Either(CheckerManifest);
    impl Checker for Either {
        fn manifest(&self) -> &CheckerManifest {
            &self.0
        }
        fn validate(&self, _: &Params) -> Result<(), PluginError> {
            Ok(())
        }
        fn check(&self, ctx: &Context, params: &Params) -> Result<Vec<Diagnostic>, PluginError> {
            let mut found = Word::new("flip/any", "TODO").check(ctx, params)?;
            found.extend(Word::new("flip/any", "BAD").check(ctx, params)?);
            Ok(found)
        }
    }
    struct Flip(FixerManifest);
    impl Fixer for Flip {
        fn manifest(&self) -> &FixerManifest {
            &self.0
        }
        fn fix(&self, request: &FixRequest) -> Result<FixOutcome, PluginError> {
            let to = if request.text.contains("TODO") {
                "BAD"
            } else {
                "TODO"
            };
            Ok(FixOutcome::Proposed {
                description: format!("flip to {to}"),
                ops: vec![EditOp::Replace {
                    file: request.file.to_owned(),
                    span: request.finding.unwrap().span,
                    text: to.to_owned(),
                }],
                safety: Safety::Safe,
            })
        }
    }
    let dir = project("TODO\n");
    let engine = engine_of(
        &dir,
        &[Double::new(
            "flip",
            vec![Box::new(Either(
                Word::new("flip/any", "TODO").manifest().clone(),
            ))],
            vec![Box::new(Flip(fixer("flip/any")))],
        )],
        r#""flip/any" = "warn""#,
    );
    let plan = plan_of("flip/any", "flip/any", Safety::Safe);

    let report = engine.fix(&plan, &FixRun::default()).unwrap();

    assert!(
        report.rounds < lighthouse_engine::MAX_ROUNDS,
        "{}",
        report.rounds
    );
    let note = report
        .notices
        .iter()
        .find(|n| n.contains("undo each other"))
        .expect("a note");
    assert!(note.contains("flip/any"), "{note}");
}

#[test]
fn a_fix_that_adds_a_warning_is_rolled_back_like_one_that_adds_an_error() {
    // `fake/to-warn` turns TODO into WARN, flagged by a warn-level rule.
    let dir = project("TODO\n");
    let engine = engine_of(
        &dir,
        &[Double::new(
            "warned",
            vec![
                Box::new(Word::new("warned/todo", "TODO")),
                Box::new(Word::new("warned/warn", "WARN")),
            ],
            vec![Box::new(rewrite("warned/todo", "WARN", Safety::Safe, &[]))],
        )],
        "\"warned/todo\" = \"error\"\n\"warned/warn\" = \"warn\"",
    );
    let plan = plan_of("warned/todo", "warned/todo", Safety::Safe);

    let report = engine.fix(&plan, &FixRun::default()).unwrap();

    assert_eq!(text(&dir), "TODO\n");
    assert!(
        report.declined[0].reason.contains("warned/warn"),
        "{:?}",
        report.declined
    );
}

#[cfg(unix)]
#[test]
fn a_written_file_keeps_its_mode() {
    use std::os::unix::fs::PermissionsExt;
    let dir = project("TODO\n");
    let path = dir.path().join("a.toy");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o751)).unwrap();
    let engine = engine(&dir, "");

    engine
        .fix(&plan("fake/to-done", Safety::Safe), &FixRun::default())
        .unwrap();

    assert_eq!(text(&dir), "DONE\n");
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o751
    );
}

#[test]
fn a_fix_cannot_reach_outside_the_project_or_into_a_symlink() {
    struct Reach(FixerManifest, &'static str);
    impl Fixer for Reach {
        fn manifest(&self) -> &FixerManifest {
            &self.0
        }
        fn fix(&self, request: &FixRequest) -> Result<FixOutcome, PluginError> {
            Ok(FixOutcome::Proposed {
                description: "reach".to_owned(),
                ops: vec![EditOp::Replace {
                    file: self.1.into(),
                    span: request.finding.unwrap().span,
                    text: "pwned".to_owned(),
                }],
                safety: Safety::Safe,
            })
        }
    }
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("victim.toy"), "TODO\n").unwrap();
    let dir = project("TODO\n");
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.path(), dir.path().join("out")).unwrap();
    let targets: &[(&'static str, &str)] = &[
        ("../victim.toy", "not a relative, normalized"),
        ("/etc/hosts", "not a relative, normalized"),
        ("missing.toy", "not a file of the project"),
        #[cfg(unix)]
        ("out/victim.toy", "not a file of the project"),
    ];
    for (target, why) in targets {
        let plugin = Double::new(
            "reach",
            vec![Box::new(Word::new("reach/todo", "TODO"))],
            vec![Box::new(Reach(fixer("reach/reach"), target))],
        );
        let engine = engine_of(&dir, &[plugin], r#""reach/todo" = "error""#);
        let plan = plan_of("reach/todo", "reach/reach", Safety::Safe);

        let report = engine.fix(&plan, &FixRun::default()).unwrap();

        let reason = &report.declined[0].reason;
        assert!(reason.contains(why), "{target}: {reason}");
        assert_eq!(text(&dir), "TODO\n");
        assert_eq!(
            fs::read_to_string(outside.path().join("victim.toy")).unwrap(),
            "TODO\n"
        );
    }
}

#[test]
fn a_fix_is_declined_for_review_exactly_when_what_it_needs_is_not_here() {
    let cases = [
        (Requirements::default(), true),
        (
            Requirements::default().with(Requirement::Program("sh".to_owned())),
            true,
        ),
        (
            Requirements::default().with(Requirement::Model(lighthouse_model::Task::Agent)),
            false,
        ),
    ];
    for (requirements, runs) in cases {
        let dir = project("TODO\n");
        let engine = engine(&dir, "");
        let mut fixes = plan("fake/to-done", Safety::Safe);
        fixes.insert(
            "fake/todo",
            FixBinding {
                requirements: requirements.clone(),
                ..fixes.get("fake/todo").unwrap().clone()
            },
        );

        let report = engine.fix(&fixes, &FixRun::default()).unwrap();

        let left = report
            .declined
            .iter()
            .any(|declined| declined.reason.contains("left for review"));
        assert_eq!(left, !runs, "{requirements:?}");
    }
}
