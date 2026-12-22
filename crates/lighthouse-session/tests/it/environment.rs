//! The layers of the configuration: the user's file and the repository-local
//! one over the project's.

use lighthouse_session::environment::{self, User};

use crate::fixture::{canonical, project, repo, session, write};

#[test]
fn a_user_is_read_below_their_xdg_directories() {
    let user = User::of(|name| (name == "HOME").then(|| "/home/ada".into()));

    assert_eq!(
        user.file,
        Some("/home/ada/.config/lighthouse/config.toml".into())
    );
    assert_eq!(
        user.plugins,
        Some("/home/ada/.local/share/lighthouse/plugins".into())
    );
    assert_eq!(User::of(|_| None), User::default());
}

#[test]
fn current() {
    assert_eq!(User::current(), User::of(|name| std::env::var_os(name)));
}

#[test]
fn a_user_file_sets_what_the_project_does_not() {
    let dir = project("error");
    let home = tempfile::tempdir().unwrap();
    write(home.path(), "config.toml", "[fix]\nunsafe = true\n");
    let user = User {
        file: Some(home.path().join("config.toml")),
        ..User::default()
    };
    let session = lighthouse_session::Session::load_in(dir.path(), None, &user).unwrap();

    let settings = environment::settings(&session, false);

    assert!(
        settings
            .iter()
            .any(|s| s.key == "fix.unsafe" && s.value == true)
    );
}

#[test]
fn local_file() {
    let dir = project("error");
    assert_eq!(
        environment::local_file(dir.path()),
        dir.path().join(".lighthouse/local.toml")
    );
}

#[test]
fn settings() {
    let dir = project("error");
    write(
        dir.path(),
        ".lighthouse/local.toml",
        "[fix]\nunsafe = true\n",
    );
    let session = session(dir.path());

    let plain = environment::settings(&session, false);
    let rule = plain
        .iter()
        .find(|s| s.key == "fix.unsafe")
        .unwrap_or_else(|| panic!("{plain:?}"));
    // The setting is the local file's.
    assert_eq!(rule.value, true);
    assert_eq!(rule.origin, None);

    let origin = environment::settings(&session, true);
    let rule = origin.iter().find(|s| s.key == "fix.unsafe").unwrap();
    assert_eq!(rule.origin.as_deref(), Some(".lighthouse/local.toml"));
    // What no file sets is the bundled default.
    assert!(
        origin
            .iter()
            .any(|s| s.origin.as_deref() == Some("bundled"))
    );
}

#[test]
fn a_committed_local_file_is_refused() {
    let dir = repo("error");
    write(
        dir.path(),
        ".lighthouse/local.toml",
        "[fix]\nunsafe = true\n",
    );
    super::fixture::git(dir.path(), &["add", "-f", ".lighthouse/local.toml"]);
    let refused = lighthouse_session::Session::find_in(&canonical(dir.path()), &User::default())
        .err()
        .unwrap();
    assert!(
        refused
            .to_string()
            .contains("personal settings are committed")
    );
}
