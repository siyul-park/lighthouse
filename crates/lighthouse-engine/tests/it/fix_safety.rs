//! The orchestrator's guarantees: verification in memory, a write at the end only,
//! trust, eligibility, containment and the stop conditions.

use std::fs;

use lighthouse_engine::{Engine, FixBinding, FixPlan, FixRun, FixedBy};
use lighthouse_model::ucm::{Requirement, Requirements};
use lighthouse_model::{
    Diagnostic, Options, Safety,
    ucm::{EditOp, FixOutcome},
};
use lighthouse_plugin::{
    Context, Error as PluginError, FixRequest, FixRule, Fixer, FixerManifest, LanguageProvider,
    Plugin, PluginManifest, Registry, Rule, RuleManifest,
};
use lighthouse_spec::Config;
use lighthouse_spec::Server;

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
                    file: request.finding.file.clone(),
                    span: request.finding.span,
                    text: "DONE".to_owned(),
                }],
                safety: Safety::Safe,
            })
        }
    }
    struct Meddling(PluginManifest, FixerManifest, std::path::PathBuf);
    impl Plugin for Meddling {
        fn manifest(&self) -> &PluginManifest {
            &self.0
        }
        fn languages(&self) -> Vec<Box<dyn LanguageProvider>> {
            vec![Box::new(Toy(toy()))]
        }
        fn rules(&self) -> Vec<Box<dyn Rule>> {
            vec![Box::new(Word::new("meddle/todo", "TODO"))]
        }
        fn fixers(&self) -> Vec<Box<dyn Fixer>> {
            vec![Box::new(Meddle(self.1.clone(), self.2.clone()))]
        }
    }
    let mut registry = Registry::default();
    registry
        .register(&Meddling(
            PluginManifest {
                id: "meddle".to_owned(),
                version: "0".to_owned(),
            },
            FixerManifest {
                id: "meddle/meddle".to_owned(),
                requires: Vec::new(),
            },
            path.clone(),
        ))
        .unwrap();
    let config =
        Config::parse_inline("plugins = [\"meddle\"]\n[rules]\n\"meddle/todo\" = \"error\"\n")
            .unwrap();
    let engine = Engine::new(
        registry,
        config,
        lighthouse_test_support::bundled(),
        dir.path(),
    )
    .unwrap();
    let mut plan = FixPlan::default();
    plan.insert(
        "meddle/todo",
        FixBinding {
            fixer: FixedBy::Fixer("meddle/meddle".to_owned()),
            cap: Safety::Safe,
            languages: Vec::new(),
            rule: FixRule {
                id: "meddle/todo".to_owned(),
                requirement: String::new(),
                context: String::new(),
            },
            requirements: Requirements::default(),
            server: Server::Fixer,
        },
    );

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
    struct Counted(PluginManifest, FixerManifest);
    impl Plugin for Counted {
        fn manifest(&self) -> &PluginManifest {
            &self.0
        }
        fn languages(&self) -> Vec<Box<dyn LanguageProvider>> {
            vec![Box::new(Toy(toy()))]
        }
        fn rules(&self) -> Vec<Box<dyn Rule>> {
            vec![Box::new(Word::new("count/todo", "TODO"))]
        }
        fn fixers(&self) -> Vec<Box<dyn Fixer>> {
            vec![Box::new(Counting(self.1.clone()))]
        }
    }
    let dir = project("TODO\n");
    let mut registry = Registry::default();
    registry
        .register(&Counted(
            PluginManifest {
                id: "count".to_owned(),
                version: "0".to_owned(),
            },
            FixerManifest {
                id: "count/count".to_owned(),
                requires: Vec::new(),
            },
        ))
        .unwrap();
    let config =
        Config::parse_inline("plugins = [\"count\"]\n[rules]\n\"count/todo\" = \"error\"\n")
            .unwrap();
    let engine = Engine::new(
        registry,
        config,
        lighthouse_test_support::bundled(),
        dir.path(),
    )
    .unwrap();
    let mut plan = FixPlan::default();
    plan.insert(
        "count/todo",
        FixBinding {
            fixer: FixedBy::Fixer("count/count".to_owned()),
            cap: Safety::Unsafe,
            languages: Vec::new(),
            rule: FixRule {
                id: "count/todo".to_owned(),
                requirement: String::new(),
                context: String::new(),
            },
            requirements: Requirements::default(),
            server: Server::Fixer,
        },
    );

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
    struct Counted(PluginManifest, FixerManifest);
    impl Plugin for Counted {
        fn manifest(&self) -> &PluginManifest {
            &self.0
        }
        fn languages(&self) -> Vec<Box<dyn LanguageProvider>> {
            vec![Box::new(Toy(toy()))]
        }
        fn rules(&self) -> Vec<Box<dyn Rule>> {
            vec![Box::new(Word::new("count/todo", "TODO"))]
        }
        fn fixers(&self) -> Vec<Box<dyn Fixer>> {
            vec![Box::new(Counting(self.1.clone()))]
        }
    }
    let dir = project("TODO\n");
    let other = dir.path().join("b.toy");
    fs::write(&other, "TODO\n").unwrap();
    let mut registry = Registry::default();
    registry
        .register(&Counted(
            PluginManifest {
                id: "count".to_owned(),
                version: "0".to_owned(),
            },
            FixerManifest {
                id: "count/count".to_owned(),
                requires: Vec::new(),
            },
        ))
        .unwrap();
    let config =
        Config::parse_inline("plugins = [\"count\"]\n[rules]\n\"count/todo\" = \"error\"\n")
            .unwrap();
    let engine = Engine::new(
        registry,
        config,
        lighthouse_test_support::bundled(),
        dir.path(),
    )
    .unwrap();
    let mut plan = FixPlan::default();
    plan.insert(
        "count/todo",
        FixBinding {
            fixer: FixedBy::Fixer("count/count".to_owned()),
            cap: Safety::Safe,
            languages: Vec::new(),
            rule: FixRule {
                id: "count/todo".to_owned(),
                requirement: String::new(),
                context: String::new(),
            },
            requirements: Requirements::default(),
            server: Server::Fixer,
        },
    );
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
fn an_unsupported_fix_declines_its_findings_with_its_reason() {
    let dir = project("TODO\n");
    let engine = engine(&dir, "");
    let mut unsupported = plan("fake/to-done", Safety::Safe);
    unsupported.insert(
        "fake/todo",
        FixBinding {
            requirements: Requirements::default().with(Requirement::Unserved),
            server: Server::None,
            ..unsupported.get("fake/todo").unwrap().clone()
        },
    );

    let report = engine.fix(&unsupported, &FixRun::default()).unwrap();

    assert_eq!(text(&dir), "TODO\n");
    assert!(
        report.declined[0].reason.contains("provider unavailable"),
        "{}",
        report.declined[0].reason
    );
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
                file: request.finding.file.clone(),
                span: request.finding.span,
                text: text.to_owned(),
            };
            Ok(FixOutcome::Proposed {
                description: "twice".to_owned(),
                ops: vec![edit("A"), edit("B")],
                safety: Safety::Safe,
            })
        }
    }
    struct Twin(PluginManifest, FixerManifest);
    impl Plugin for Twin {
        fn manifest(&self) -> &PluginManifest {
            &self.0
        }
        fn languages(&self) -> Vec<Box<dyn LanguageProvider>> {
            vec![Box::new(Toy(toy()))]
        }
        fn rules(&self) -> Vec<Box<dyn Rule>> {
            vec![Box::new(Word::new("twin/todo", "TODO"))]
        }
        fn fixers(&self) -> Vec<Box<dyn Fixer>> {
            vec![Box::new(Twice(self.1.clone()))]
        }
    }
    let dir = project("TODO\n");
    let mut registry = Registry::default();
    registry
        .register(&Twin(
            PluginManifest {
                id: "twin".to_owned(),
                version: "0".to_owned(),
            },
            FixerManifest {
                id: "twin/twin".to_owned(),
                requires: Vec::new(),
            },
        ))
        .unwrap();
    let config =
        Config::parse_inline("plugins = [\"twin\"]\n[rules]\n\"twin/todo\" = \"error\"\n").unwrap();
    let engine = Engine::new(
        registry,
        config,
        lighthouse_test_support::bundled(),
        dir.path(),
    )
    .unwrap();
    let mut plan = FixPlan::default();
    plan.insert(
        "twin/todo",
        FixBinding {
            fixer: FixedBy::Fixer("twin/twin".to_owned()),
            cap: Safety::Safe,
            languages: Vec::new(),
            rule: FixRule {
                id: "twin/todo".to_owned(),
                requirement: String::new(),
                context: String::new(),
            },
            requirements: Requirements::default(),
            server: Server::Fixer,
        },
    );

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
    struct Either(RuleManifest);
    impl Rule for Either {
        fn manifest(&self) -> &RuleManifest {
            &self.0
        }
        fn validate(&self, _: &Options) -> Result<(), PluginError> {
            Ok(())
        }
        fn check(&self, ctx: &Context, options: &Options) -> Result<Vec<Diagnostic>, PluginError> {
            let mut found = Word::new("flip/any", "TODO").check(ctx, options)?;
            found.extend(Word::new("flip/any", "BAD").check(ctx, options)?);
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
                    file: request.finding.file.clone(),
                    span: request.finding.span,
                    text: to.to_owned(),
                }],
                safety: Safety::Safe,
            })
        }
    }
    struct Flipping(PluginManifest);
    impl Plugin for Flipping {
        fn manifest(&self) -> &PluginManifest {
            &self.0
        }
        fn languages(&self) -> Vec<Box<dyn LanguageProvider>> {
            vec![Box::new(Toy(toy()))]
        }
        fn rules(&self) -> Vec<Box<dyn Rule>> {
            vec![Box::new(Either(
                Word::new("flip/any", "TODO").manifest().clone(),
            ))]
        }
        fn fixers(&self) -> Vec<Box<dyn Fixer>> {
            vec![Box::new(Flip(FixerManifest {
                id: "flip/any".to_owned(),
                requires: Vec::new(),
            }))]
        }
    }
    let dir = project("TODO\n");
    let mut registry = Registry::default();
    registry
        .register(&Flipping(PluginManifest {
            id: "flip".to_owned(),
            version: "0".to_owned(),
        }))
        .unwrap();
    let config =
        Config::parse_inline("plugins = [\"flip\"]\n[rules]\n\"flip/any\" = \"warn\"\n").unwrap();
    let engine = Engine::new(
        registry,
        config,
        lighthouse_test_support::bundled(),
        dir.path(),
    )
    .unwrap();
    let mut plan = FixPlan::default();
    plan.insert(
        "flip/any",
        FixBinding {
            fixer: FixedBy::Fixer("flip/any".to_owned()),
            cap: Safety::Safe,
            languages: Vec::new(),
            rule: FixRule {
                id: "flip/any".to_owned(),
                requirement: String::new(),
                context: String::new(),
            },
            requirements: Requirements::default(),
            server: Server::Fixer,
        },
    );

    let report = engine.fix(&plan, &FixRun::default()).unwrap();

    assert!(
        report.rounds < lighthouse_engine::MAX_ROUNDS,
        "{}",
        report.rounds
    );
    let note = report
        .notes
        .iter()
        .find(|n| n.contains("undo each other"))
        .expect("a note");
    assert!(note.contains("flip/any"), "{note}");
}

#[test]
fn a_fix_that_adds_a_warning_is_rolled_back_like_one_that_adds_an_error() {
    // `fake/to-warn` turns TODO into WARN, flagged by a warn-level rule.
    struct Warned(PluginManifest);
    impl Plugin for Warned {
        fn manifest(&self) -> &PluginManifest {
            &self.0
        }
        fn languages(&self) -> Vec<Box<dyn LanguageProvider>> {
            vec![Box::new(Toy(toy()))]
        }
        fn rules(&self) -> Vec<Box<dyn Rule>> {
            vec![
                Box::new(Word::new("warned/todo", "TODO")),
                Box::new(Word::new("warned/warn", "WARN")),
            ]
        }
        fn fixers(&self) -> Vec<Box<dyn Fixer>> {
            vec![Box::new(rewrite("warned/todo", "WARN", Safety::Safe, &[]))]
        }
    }
    let dir = project("TODO\n");
    let mut registry = Registry::default();
    registry
        .register(&Warned(PluginManifest {
            id: "warned".to_owned(),
            version: "0".to_owned(),
        }))
        .unwrap();
    let config = Config::parse_inline(
        "plugins = [\"warned\"]\n[rules]\n\"warned/todo\" = \"error\"\n\"warned/warn\" = \"warn\"\n",
    )
    .unwrap();
    let engine = Engine::new(
        registry,
        config,
        lighthouse_test_support::bundled(),
        dir.path(),
    )
    .unwrap();
    let mut plan = FixPlan::default();
    plan.insert(
        "warned/todo",
        FixBinding {
            fixer: FixedBy::Fixer("warned/todo".to_owned()),
            cap: Safety::Safe,
            languages: Vec::new(),
            rule: FixRule {
                id: "warned/todo".to_owned(),
                requirement: String::new(),
                context: String::new(),
            },
            requirements: Requirements::default(),
            server: Server::Fixer,
        },
    );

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
                    span: request.finding.span,
                    text: "pwned".to_owned(),
                }],
                safety: Safety::Safe,
            })
        }
    }
    struct Reaching(PluginManifest, &'static str);
    impl Plugin for Reaching {
        fn manifest(&self) -> &PluginManifest {
            &self.0
        }
        fn languages(&self) -> Vec<Box<dyn LanguageProvider>> {
            vec![Box::new(Toy(toy()))]
        }
        fn rules(&self) -> Vec<Box<dyn Rule>> {
            vec![Box::new(Word::new("reach/todo", "TODO"))]
        }
        fn fixers(&self) -> Vec<Box<dyn Fixer>> {
            vec![Box::new(Reach(
                FixerManifest {
                    id: "reach/reach".to_owned(),
                    requires: Vec::new(),
                },
                self.1,
            ))]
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
        let mut registry = Registry::default();
        registry
            .register(&Reaching(
                PluginManifest {
                    id: "reach".to_owned(),
                    version: "0".to_owned(),
                },
                target,
            ))
            .unwrap();
        let config =
            Config::parse_inline("plugins = [\"reach\"]\n[rules]\n\"reach/todo\" = \"error\"\n")
                .unwrap();
        let engine = Engine::new(
            registry,
            config,
            lighthouse_test_support::bundled(),
            dir.path(),
        )
        .unwrap();
        let mut plan = FixPlan::default();
        plan.insert(
            "reach/todo",
            FixBinding {
                fixer: FixedBy::Fixer("reach/reach".to_owned()),
                cap: Safety::Safe,
                languages: Vec::new(),
                rule: FixRule {
                    id: "reach/todo".to_owned(),
                    requirement: String::new(),
                    context: String::new(),
                },
                requirements: Requirements::default(),
                server: Server::Fixer,
            },
        );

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
        (Requirements::default().with(Requirement::Unserved), false),
        (
            Requirements::default().with(Requirement::Model(lighthouse_model::Task::Agent)),
            false,
        ),
        (
            Requirements::default()
                .with(Requirement::Program("sh".to_owned()))
                .with(Requirement::Unserved),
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
