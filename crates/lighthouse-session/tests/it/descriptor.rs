//! How the check and the fix of a decision run on this machine, for this
//! project.

use lighthouse_report::{Aim, CheckBy, FixBy};
use lighthouse_session::Fixing;

use crate::fixture::{UNSANDBOXED, project, project_with, session};

#[test]
fn fixing() {
    let dir = project_with("error", UNSANDBOXED);
    let session = session(dir.path());
    let fixing = Fixing::of(&session).unwrap();
    // The fix of a command decision runs without any trust step.
    let decision = session.catalog.decision("local/short").unwrap();
    let fix = fixing
        .describe(decision, Aim::Decision("local/short"))
        .unwrap()
        .fix
        .unwrap();
    assert!(fix.runs && fix.why.is_none());
}

#[test]
fn fixing_all() {
    let dir = project("error");
    let session = session(dir.path());
    let fixing = Fixing::of(&session).unwrap();
    let all = fixing.all(
        &session.catalog,
        ["local/short", "core/max-lines", "local/none"],
    );
    // A decision that is not in the catalog has no descriptor.
    assert!(all.keys().eq(["core/max-lines", "local/short"]));
    let short = &all["local/short"];
    assert_eq!(short.check.by, CheckBy::Cel);
    assert_eq!(short.fix.as_ref().unwrap().by, FixBy::Command);
}

#[test]
fn fixing_describe() {
    let dir = project_with("error", UNSANDBOXED);
    let session = session(dir.path());
    let fixing = Fixing::of(&session).unwrap();
    let decision = session.catalog.decision("local/short").unwrap();

    let whole = fixing
        .describe(decision, Aim::Decision("local/short"))
        .unwrap();
    assert_eq!(whole.check.by, CheckBy::Cel);
    assert!(whole.check.runs);
    let fix = whole.fix.unwrap();
    assert!(fix.runs && fix.why.is_none());
    assert!(!whole.brief, "a safe fix that runs needs no brief");

    // The application is aimed at what was asked for.
    let one = fixing
        .describe(decision, Aim::Findings(&["abcdef0123"]))
        .unwrap();
    assert_ne!(one.fix.unwrap().apply, fix.apply);

    // An `unsafe` fix asks for a brief.
    let warned = crate::fixture::session(project_with("warn", UNSANDBOXED).path());
    let fixing = Fixing::of(&warned).unwrap();
    let decision = warned.catalog.decision("local/short").unwrap();
    assert!(
        fixing
            .describe(decision, Aim::Decision("local/short"))
            .unwrap()
            .brief
    );
}
