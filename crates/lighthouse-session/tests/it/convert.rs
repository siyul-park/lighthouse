//! The one-time conversion of external suppressions to directives.

use lighthouse_model::{AgentKind, Attribution, Judgment};
use lighthouse_session::environment::User;
use lighthouse_session::review::{self, NewJudgment};

use crate::fixture::{project, session};

fn kim() -> Attribution {
    Attribution::new(AgentKind::Person, Some("kim".to_owned()))
}

#[test]
fn convert() {
    let dir = project("warn");
    let fingerprint = crate::review::remember_one(dir.path());
    let suppression = NewJudgment {
        fingerprint,
        judgment: Judgment::Fail,
        reason: None,
        suppress: Some("kept".to_owned()),
        proposed: false,
        attribution: kim(),
        commit: None,
        expect_seen: None,
        lighthouse_version: "test".to_owned(),
    };
    review::resolve_placed(
        dir.path(),
        &User::default(),
        Some(&session(dir.path())),
        &suppression,
    )
    .unwrap();

    let done = lighthouse_session::convert(&session(dir.path()), &kim(), None).unwrap();

    assert!(done.converted.is_empty(), "{done:?}");
    assert_eq!(done.kept.len(), 1);
    assert_eq!(done.kept[0].file, "a.txt");
    assert!(
        done.kept[0].reason.contains("no comment syntax"),
        "{:?}",
        done.kept
    );
    assert_eq!((done.suppressed, done.allowed, done.retired), (0, 0, 0));
}
