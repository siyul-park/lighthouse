//! What an incomplete analysis refuses: only the fixes that edit a file it
//! covers, or that rest on a rule which read one.

use std::{fs, path::Path};

use lighthouse_engine::{FixReport, FixRun};
use lighthouse_model::Safety;
use lighthouse_plugin::{Checker, CheckerManifest};
use tempfile::TempDir;

use crate::support::*;

/// What the `fake/todo` rule reads of the model besides its file.
#[derive(Clone, Copy)]
enum Reads {
    Nothing,
    /// The symbols of this file.
    File(&'static str),
    /// The symbols of the project.
    Project,
}

/// The fake plugin with the `fake/todo` rule as a node of the graph.
fn reading(reads: Reads) -> Double {
    let mut manifest: CheckerManifest = Word::new("fake/todo", "TODO").manifest().clone();
    manifest.digest = Some("0".to_owned());
    Double::new(
        "fake",
        vec![Box::new(Declared(manifest, reads))],
        shared_fixers(),
    )
}

/// `Word` with a manifest of its own, which reads what `Reads` says.
struct Declared(CheckerManifest, Reads);

impl Checker for Declared {
    fn manifest(&self) -> &CheckerManifest {
        &self.0
    }

    fn validate(&self, params: &lighthouse_model::Params) -> Result<(), lighthouse_plugin::Error> {
        Word::new("fake/todo", "TODO").validate(params)
    }

    fn check(
        &self,
        ctx: &lighthouse_plugin::Context,
        params: &lighthouse_model::Params,
    ) -> Result<Vec<lighthouse_model::Diagnostic>, lighthouse_plugin::Error> {
        match self.1 {
            Reads::Nothing => {}
            Reads::File(path) => {
                ctx.model.symbols_in(Path::new(path)).for_each(drop);
            }
            Reads::Project => ctx.model.symbols().for_each(drop),
        }
        Word::new("fake/todo", "TODO").check(ctx, params)
    }
}

fn fixed(reads: Reads, files: &[(&str, &str)]) -> (TempDir, FixReport) {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in files {
        fs::write(dir.path().join(name), text).unwrap();
    }
    let engine = engine_of(&dir, &[reading(reads)], r#""fake/todo" = "error""#);
    let report = engine
        .fix(&plan("fake/to-done", Safety::Safe), &FixRun::default())
        .unwrap();
    (dir, report)
}

fn read(dir: &TempDir, name: &str) -> String {
    fs::read_to_string(dir.path().join(name)).unwrap()
}

#[test]
fn a_gap_in_one_file_refuses_only_the_fix_that_edits_it() {
    let (dir, report) = fixed(
        Reads::Nothing,
        &[("a.toy", "TODO\n"), ("b.toy", "BROKEN\nTODO\n")],
    );

    assert_eq!(read(&dir, "a.toy"), "DONE\n");
    assert_eq!(read(&dir, "b.toy"), "BROKEN\nTODO\n");
    assert_eq!(report.applied.len(), 1);
    assert_eq!(report.declined.len(), 1);
    assert_eq!(report.declined[0].file.to_string_lossy(), "b.toy");
    assert!(
        report.declined[0].reason.contains("incomplete"),
        "{:?}",
        report.declined
    );
    assert!(report.declined[0].reason.contains("b.toy: cannot parse"));
}

#[test]
fn a_gap_of_the_provider_covers_the_files_of_that_provider() {
    let (dir, report) = fixed(
        Reads::Nothing,
        &[("a.toy", "TODO\nPARTIAL\n"), ("b.toy", "TODO\n")],
    );

    assert_eq!(read(&dir, "a.toy"), "TODO\nPARTIAL\n");
    assert_eq!(read(&dir, "b.toy"), "TODO\n");
    assert!(report.applied.is_empty());
    assert_eq!(report.declined.len(), 2);
    assert!(
        report.declined[0]
            .reason
            .contains("toy: the provider stopped")
    );
}

#[test]
fn a_rule_that_reads_the_project_is_refused_by_any_gap() {
    let (dir, report) = fixed(
        Reads::Project,
        &[("a.toy", "TODO\n"), ("b.toy", "BROKEN\n")],
    );

    assert_eq!(read(&dir, "a.toy"), "TODO\n");
    assert!(report.applied.is_empty());
    assert_eq!(report.declined.len(), 1);
}

#[test]
fn a_rule_that_reads_a_file_is_refused_only_by_a_gap_in_it() {
    let files = [
        ("a.toy", "TODO\n"),
        ("b.toy", "BROKEN\n"),
        ("c.toy", "fn c\n"),
    ];
    let (dir, report) = fixed(Reads::File("b.toy"), &files);
    let (other, applied) = fixed(Reads::File("c.toy"), &files);

    assert_eq!(read(&dir, "a.toy"), "TODO\n");
    assert!(report.declined[0].reason.contains("b.toy: cannot parse"));
    assert_eq!(read(&other, "a.toy"), "DONE\n", "{:?}", applied.declined);
    assert!(applied.declined.is_empty(), "{:?}", applied.declined);
}
