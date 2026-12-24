//! A fix of any kind is verified against the order a file loads in: a fix
//! that leaves code needing a name bound below it is rolled back.

use lighthouse_engine::{Engine, FixRun};
use lighthouse_model::Safety;

use crate::support::*;

/// A project of `text` with a plugin whose fixers write `load` lines, a use as
/// the file loads.
fn loads(text: &str) -> (tempfile::TempDir, Engine) {
    let dir = project(text);
    let loads = Double::new(
        "loads",
        Vec::new(),
        vec![
            Box::new(rewrite("loads/below", "load b", Safety::Safe, &[])),
            Box::new(rewrite("loads/above", "load a", Safety::Safe, &[])),
            Box::new(rewrite("loads/call", "call b", Safety::Safe, &[])),
        ],
    )
    .with_languages(Vec::new());
    let engine = engine_of(&dir, &[fake(), loads], r#""fake/todo" = "error""#);
    (dir, engine)
}

#[test]
fn a_fix_that_makes_code_load_a_name_bound_below_it_is_rolled_back() {
    let source = "fn a\nTODO\nfn b\n";
    let (dir, engine) = loads(source);

    let report = engine
        .fix(&plan("loads/below", Safety::Safe), &FixRun::default())
        .unwrap();

    assert_eq!(text(&dir), source);
    let reason = &report.declined[0].reason;
    assert!(
        reason.contains("load order") && reason.contains("`a`") && reason.contains("`b`"),
        "{reason}"
    );
}

#[test]
fn a_fix_that_makes_code_load_a_name_bound_above_it_is_kept() {
    let (dir, engine) = loads("fn a\nfn b\nTODO\n");

    engine
        .fix(&plan("loads/above", Safety::Safe), &FixRun::default())
        .unwrap();

    assert_eq!(text(&dir), "fn a\nfn b\nload a\n");
}

#[test]
fn a_fix_that_makes_code_call_a_name_bound_below_it_orders_nothing() {
    let (dir, engine) = loads("fn a\nTODO\nfn b\n");

    engine
        .fix(&plan("loads/call", Safety::Safe), &FixRun::default())
        .unwrap();

    assert_eq!(text(&dir), "fn a\ncall b\nfn b\n");
}

#[test]
fn a_need_the_file_already_broke_does_not_stop_an_unrelated_fix() {
    let (dir, engine) = loads("fn a\nload b\nTODO\nfn b\n");

    engine
        .fix(&plan("loads/above", Safety::Safe), &FixRun::default())
        .unwrap();

    assert_eq!(text(&dir), "fn a\nload b\nload a\nfn b\n");
}
