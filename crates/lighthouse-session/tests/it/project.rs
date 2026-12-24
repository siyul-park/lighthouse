//! Opening a project: the session, its registry and engine, and the files
//! around it.

use lighthouse_session::environment::User;
use std::fs;

use lighthouse_session::Session;

use crate::fixture::{canonical, in_dir, project, session, write};

#[test]
fn session_load() {
    let dir = project("error");
    let nested = dir.path().join("deep/er");
    fs::create_dir_all(&nested).unwrap();

    let found = in_dir(&nested, || Session::load(None, &User::default())).unwrap();
    assert_eq!(canonical(&found.root), canonical(dir.path()));
    assert!(found.catalog.rule("local/short").is_some());

    let empty = tempfile::tempdir().unwrap();
    let missing = in_dir(empty.path(), || Session::load(None, &User::default()))
        .err()
        .unwrap();
    assert!(
        missing.to_string().contains("no lighthouse.toml found"),
        "{missing}"
    );

    write(dir.path(), "other.toml", "not a project");
    let broken = in_dir(dir.path(), || {
        Session::load(Some(&dir.path().join("other.toml")), &User::default())
    });
    assert!(broken.is_err());
}

#[test]
fn session_load_or_default() {
    let empty = tempfile::tempdir().unwrap();
    let default = in_dir(empty.path(), || {
        Session::load_or_default(None, &User::default())
    })
    .unwrap();
    assert_eq!(canonical(&default.root), canonical(empty.path()));
    assert!(default.config.plugins().is_empty());
    assert!(default.catalog.rule("local/short").is_none());

    let dir = project("error");
    let own = in_dir(dir.path(), || {
        Session::load_or_default(None, &User::default())
    })
    .unwrap();
    assert!(own.catalog.rule("local/short").is_some());
}

#[test]
fn session_registry() {
    let dir = project("error");
    let (registry, registered) = session(dir.path()).registry().unwrap();
    assert!(registry.checker("local/short").is_some());
    assert!(registry.checker("core/max-lines").is_some());
    assert!(registered.incomplete.is_empty());
}

#[test]
fn session_registry_from_started_plugins() {
    let dir = project("error");
    let session = session(dir.path());
    let started = session.start_plugins(&Default::default()).unwrap();
    assert!(started.registered.incomplete.is_empty());

    // Registries made from one start are alike and need no process of their own.
    let first = session.registry_from(&started).unwrap();
    let second = session.registry_from(&started).unwrap();
    assert!(first.checker("local/short").is_some());
    assert_eq!(first.manifests(), second.manifests());
}

#[test]
fn session_engine_with() {
    let dir = project("error");
    let session = session(dir.path());
    let (registry, _) = session.registry().unwrap();
    let config = lighthouse_spec::Config::parse_inline(
        "plugins = [\"core\"]\n[rules]\n\"core/max-lines\" = \"warn\"\n",
    )
    .unwrap();
    let engine = session
        .engine_with(registry, config, &session.catalog, dir.path())
        .unwrap();
    assert!(engine.active("core/max-lines"));
    assert!(!engine.active("local/short"));
}

#[test]
fn session_engine() {
    let dir = project("error");
    let (engine, notices) = session(dir.path()).engine().unwrap();
    assert!(engine.active("local/short"));
    assert!(notices.is_empty(), "{notices:?}");

    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project(
            "[rules]\n\"local/short\" = \"error\"\n[sandbox]\nenabled = false\n",
        ),
    );
    let (engine, notices) = session(dir.path()).engine().unwrap();
    assert!(engine.active("local/short"));
    assert!(
        notices.iter().any(|n| n.contains("sandbox off")),
        "{notices:?}"
    );
}

#[test]
fn session_engine_kept() {
    let dir = project("error");
    let cache = dir.path().join(".lighthouse/cache");
    let (engine, notices, _) = session(dir.path()).engine_kept(Some(&cache)).unwrap();
    assert!(engine.active("local/short"));
    assert!(notices.is_empty(), "{notices:?}");
}

#[test]
fn session_in_process_registry() {
    let dir = project("error");
    let registry = session(dir.path()).in_process_registry().unwrap();
    assert!(registry.checker("local/short").is_some());
    assert!(registry.checker("no/such-rule").is_none());
}

#[test]
fn project_root() {
    let dir = project("error");
    let nested = dir.path().join("a/b");
    fs::create_dir_all(&nested).unwrap();
    let up = in_dir(&nested, || lighthouse_session::project_root(None)).unwrap();
    assert_eq!(canonical(&up), canonical(dir.path()));
    let named = in_dir(&nested, || {
        lighthouse_session::project_root(Some(&dir.path().join("lighthouse.toml")))
    })
    .unwrap();
    assert_eq!(canonical(&named), canonical(&nested));
}

#[test]
fn config_file() {
    let dir = project("error");
    assert_eq!(
        lighthouse_session::config_file(dir.path()),
        Some(dir.path().join("lighthouse.toml"))
    );
    assert_eq!(
        lighthouse_session::config_file(&dir.path().join(".lighthouse")),
        None
    );
}

#[test]
fn catalog_at() {
    let dir = project("error");
    let catalog = lighthouse_session::catalog_at(dir.path(), &User::default()).unwrap();
    assert!(catalog.rule("local/short").is_some());
    assert!(catalog.rule("core/max-lines").is_some());

    write(
        dir.path(),
        ".lighthouse/rules/broken.yaml",
        "kind: Rule\nmetadata: {}\n",
    );
    assert!(lighthouse_session::catalog_at(dir.path(), &User::default()).is_err());
}
