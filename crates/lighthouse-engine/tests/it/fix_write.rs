//! Writing a verified fix: whole, or not at all.

use std::fs;

use lighthouse_engine::{Engine, FixPlan, FixRun};
use lighthouse_model::{
    Safety,
    ucm::{EditOp, FixOutcome},
};
use lighthouse_plugin::{Error as PluginError, FixRequest, Fixer, FixerManifest};
use lighthouse_spec::FixScope;

use crate::support::*;

/// A fixer that rewrites TODO in `a.toy` and also appends a line to `b.toy`:
/// one fix over two files.
struct Both(FixerManifest);

impl Fixer for Both {
    fn manifest(&self) -> &FixerManifest {
        &self.0
    }

    fn fix(&self, request: &FixRequest) -> Result<FixOutcome, PluginError> {
        let end = |text: &str| {
            let lines = u32::try_from(text.lines().count()).unwrap() + 1;
            let at = lighthouse_model::Position {
                line: lines,
                col: 1,
            };
            lighthouse_model::Span { start: at, end: at }
        };
        let b = fs::read_to_string(request.workspace.root.join("b.toy")).unwrap();
        // As an editor saving would, while the fix is made.
        if request.workspace.root.join(".meddle").exists() && !b.contains("saved elsewhere") {
            fs::write(
                request.workspace.root.join("b.toy"),
                format!("{b}// saved elsewhere\n"),
            )
            .unwrap();
        }
        Ok(FixOutcome::Proposed {
            description: "both".to_owned(),
            ops: vec![
                EditOp::Replace {
                    file: request.file.to_owned(),
                    span: request.finding.unwrap().span,
                    text: "DONE".to_owned(),
                },
                EditOp::Replace {
                    file: "b.toy".into(),
                    span: end(&b),
                    text: "// fixed together\n".to_owned(),
                },
            ],
            safety: Safety::Safe,
        })
    }
}

fn pair(dir: &tempfile::TempDir, extra: &str) -> (Engine, FixPlan) {
    let plugin = Double::new(
        "pair",
        vec![Box::new(Word::new("pair/todo", "TODO"))],
        vec![Box::new(Both(fixer("pair/both")))],
    );
    let engine = engine_of(
        dir,
        &[plugin],
        &format!("\"pair/todo\" = \"error\"\n{extra}"),
    );
    let plan = plan_of("pair/todo", "pair/both", Safety::Safe);
    (engine, plan.with_scope("pair/todo", FixScope::Files))
}

fn two_files() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.toy"), "TODO\n").unwrap();
    fs::write(dir.path().join("b.toy"), "fn b\n").unwrap();
    dir
}

#[test]
fn a_fix_over_two_files_is_written_whole() {
    let dir = two_files();
    let (engine, plan) = pair(&dir, "");

    let report = engine.fix(&plan, &FixRun::default()).unwrap();

    assert_eq!(
        fs::read_to_string(dir.path().join("a.toy")).unwrap(),
        "DONE\n"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("b.toy")).unwrap(),
        "fn b\n// fixed together\n"
    );
    assert_eq!(report.applied.len(), 1);
}

#[test]
fn when_one_file_of_a_fix_changed_concurrently_neither_is_written() {
    let dir = two_files();
    let b = dir.path().join("b.toy");
    fs::write(dir.path().join(".meddle"), "").unwrap();
    let (engine, plan) = pair(&dir, "");

    let report = engine.fix(&plan, &FixRun::default()).unwrap();

    assert_eq!(
        fs::read_to_string(dir.path().join("a.toy")).unwrap(),
        "TODO\n",
        "a is untouched"
    );
    assert_eq!(
        fs::read_to_string(&b).unwrap(),
        "fn b\n// saved elsewhere\n"
    );
    assert!(report.applied.is_empty() && report.changes.is_empty());
    assert!(
        report.declined[0].reason.contains("changed concurrently"),
        "{:?}",
        report.declined
    );
}

#[cfg(unix)]
#[test]
fn a_write_that_fails_midway_puts_the_written_files_back() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.toy"), "TODO\n").unwrap();
    fs::create_dir(dir.path().join("sub")).unwrap();
    fs::write(dir.path().join("sub/b.toy"), "fn b\n").unwrap();
    // `sub` cannot take the temporary file an atomic write needs.
    fs::set_permissions(dir.path().join("sub"), fs::Permissions::from_mode(0o555)).unwrap();
    let probe = dir.path().join("sub/probe");
    if fs::write(&probe, "x").is_ok() {
        // Running as a user the mode does not bind (root): nothing to test.
        fs::set_permissions(dir.path().join("sub"), fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }
    struct Sub(FixerManifest);
    impl Fixer for Sub {
        fn manifest(&self) -> &FixerManifest {
            &self.0
        }
        fn fix(&self, request: &FixRequest) -> Result<FixOutcome, PluginError> {
            let at = lighthouse_model::Position { line: 2, col: 1 };
            Ok(FixOutcome::Proposed {
                description: "sub".to_owned(),
                ops: vec![
                    EditOp::Replace {
                        file: request.file.to_owned(),
                        span: request.finding.unwrap().span,
                        text: "DONE".to_owned(),
                    },
                    EditOp::Replace {
                        file: "sub/b.toy".into(),
                        span: lighthouse_model::Span { start: at, end: at },
                        text: "// x\n".to_owned(),
                    },
                ],
                safety: Safety::Safe,
            })
        }
    }
    let plugin = Double::new(
        "nested",
        vec![Box::new(Word::new("nested/todo", "TODO"))],
        vec![Box::new(Sub(fixer("nested/todo")))],
    );
    let engine = engine_of(&dir, &[plugin], r#""nested/todo" = "error""#);
    let plan = plan_of("nested/todo", "nested/todo", Safety::Safe);

    let plan = plan.with_scope("nested/todo", FixScope::Files);

    let report = engine.fix(&plan, &FixRun::default()).unwrap();

    fs::set_permissions(dir.path().join("sub"), fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        fs::read_to_string(dir.path().join("a.toy")).unwrap(),
        "TODO\n",
        "a was put back"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("sub/b.toy")).unwrap(),
        "fn b\n"
    );
    assert!(report.applied.is_empty() && report.changes.is_empty());
    assert!(
        report.declined[0].reason.contains("not written"),
        "{:?}",
        report.declined
    );
}

#[test]
fn a_file_whose_provider_does_not_analyze_overlays_is_not_fixed() {
    let dir = two_files();
    let plugin = Double::new(
        "plain",
        vec![Box::new(Word::new("plain/todo", "TODO"))],
        vec![Box::new(Both(fixer("plain/todo")))],
    )
    .with_languages(vec![Box::new(Toy(
        lighthouse_plugin::LanguageManifest::new("toy", vec!["**/*.toy".to_owned()]),
    ))]);
    let engine = engine_of(&dir, &[plugin], r#""plain/todo" = "error""#);
    let plan = plan_of("plain/todo", "plain/todo", Safety::Safe);

    let report = engine.fix(&plan, &FixRun::default()).unwrap();

    assert_eq!(
        fs::read_to_string(dir.path().join("a.toy")).unwrap(),
        "TODO\n"
    );
    assert!(
        report.declined[0]
            .reason
            .contains("does not analyze overlays"),
        "{:?}",
        report.declined
    );
}
