//! A project kept loaded between requests: it answers as a cold load does,
//! and sees what changed on disk between them.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use lighthouse_engine::ModelOptions;
use lighthouse_report::Format;
use lighthouse_session::environment::User;
use lighthouse_session::fix::Selection;
use lighthouse_session::{CheckRequest, Session, Warm};

use crate::fixture::{LONG, UNSANDBOXED, project, project_with, read, session, write};

/// The request every test makes: the whole project, remembered nowhere.
fn request(session: &Session) -> CheckRequest {
    CheckRequest {
        paths: vec![session.root.clone()],
        store: false,
        cache: true,
        ..CheckRequest::default()
    }
}

#[test]
fn warm_new() {
    let warm = Warm::new(User::default());

    assert!(format!("{warm:?}").contains("loaded: false"));
}

#[test]
fn warm_session() {
    let dir = project("error");
    let mut warm = Warm::new(User::default());
    let at = (dir.path(), None);

    let first = warm.session(at, true).unwrap();
    assert!(first.catalog.rule("local/short").is_some());
    assert!(
        warm.session(at, true)
            .unwrap()
            .catalog
            .rule("local/short")
            .is_some()
    );

    let edited = project("error");
    write(edited.path(), ".lighthouse/rules/short.yaml", "not a rule");
    assert!(warm.session((edited.path(), None), true).is_err());

    let empty = tempfile::tempdir().unwrap();
    let none = warm.session((empty.path(), None), true).err().unwrap();
    assert!(
        none.to_string().contains("no lighthouse.toml found"),
        "{none}"
    );
    assert!(warm.session((empty.path(), None), false).is_ok());
}

#[test]
fn warm_check() {
    let dir = project("error");
    let mut warm = Warm::new(User::default());
    let at = (dir.path(), None);
    let cold = |dir: &std::path::Path| {
        let session = session(dir);
        lighthouse_session::check(&session, &request(&session))
            .unwrap()
            .render(Format::Text, None)
    };
    let served = |warm: &mut Warm| {
        warm.check(at, |session| Ok(request(session)))
            .unwrap()
            .render(Format::Text, None)
    };

    for _ in 0..2 {
        assert_eq!(served(&mut warm), cold(dir.path()));
    }
    write(dir.path(), "a.txt", "a\n");
    let clean = served(&mut warm);
    assert_eq!(clean, cold(dir.path()));
    assert!(!clean.contains("local/short"), "{clean}");

    write(dir.path(), "a.txt", LONG);
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project("[rules]\n\"local/short\" = \"warn\"\n"),
    );
    let warned = served(&mut warm);
    assert_eq!(warned, cold(dir.path()));
    assert!(warned.contains("warn local/short"), "{warned}");

    let off = warm
        .check(at, |session| {
            Ok(CheckRequest {
                models: ModelOptions {
                    off: true,
                    ..ModelOptions::default()
                },
                ..request(session)
            })
        })
        .unwrap();
    assert_eq!(off.render(Format::Text, None), warned);
    let uncached = warm
        .check(at, |session| {
            Ok(CheckRequest {
                cache: false,
                ..request(session)
            })
        })
        .unwrap();
    assert_eq!(uncached.render(Format::Text, None), warned);
}

#[test]
fn a_change_to_a_plugin_listed_by_path_loads_the_project_again() {
    let dir = project("error");
    loads_again_at(dir.path(), dir.path());
}

#[cfg(unix)]
#[test]
fn a_plugin_program_is_read_from_a_project_given_by_a_relative_path() {
    let dir = project("error");
    // Up from the working directory of the tests to the root, then down.
    let up: PathBuf = std::env::current_dir()
        .unwrap()
        .components()
        .skip(1)
        .map(|_| "..")
        .collect();
    let relative = up.join(dir.path().strip_prefix("/").unwrap());

    loads_again_at(dir.path(), &relative);
}

/// A build that cannot be identified is not known to be the one that was
/// loaded, whatever stayed as it was.
#[cfg(unix)]
#[test]
fn a_plugin_that_cannot_be_identified_is_loaded_again_each_time() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let dir = project("error");
    listed_plugin(dir.path());
    write(dir.path(), "tool/closed/module.py", "a");
    let closed = dir.path().join("tool/closed");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
    // The mode does not close it to every user.
    if fs::read_dir(&closed).is_ok() {
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }
    let mut warm = Warm::new(User::default());
    let mut catalog = || warm.session((dir.path(), None), true).unwrap().catalog;

    let (first, second) = (catalog(), catalog());

    fs::set_permissions(&closed, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(!Arc::ptr_eq(&first, &second));
    let identified = catalog();
    assert!(Arc::ptr_eq(&identified, &catalog()));
}

/// No content of a file reads as its absence.
#[test]
fn a_program_file_that_says_absent_is_seen_to_go() {
    let dir = project("error");
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project("[fix]\nverify = [[\"true\", \"list.txt\"]]\n"),
    );
    write(dir.path(), "list.txt", "absent");
    let mut warm = Warm::new(User::default());
    let mut catalog = || warm.session((dir.path(), None), true).unwrap().catalog;
    let loaded = catalog();
    assert!(Arc::ptr_eq(&loaded, &catalog()), "nothing changed");

    std::fs::remove_file(dir.path().join("list.txt")).unwrap();

    assert!(!Arc::ptr_eq(&loaded, &catalog()));
}

/// Writes a plugin listed by `path` into the project at `dir`; answers its
/// manifest and its pack.
fn listed_plugin(dir: &Path) -> (&'static str, &'static str) {
    let manifest = "apiVersion = \"lighthouse/v1alpha1\"\nkind = \"Plugin\"\n[metadata]\nname = \"p\"\n[spec]\nversion = \"0\"\ncatalog = \"rules\"\n[spec.runtime]\ncommand = \"./run\"\n";
    let pack = "apiVersion: lighthouse/v1alpha1\nkind: Pack\nmetadata: {name: p}\nspec: {title: P, intro: none, sections: []}\n";
    write(dir, "tool/lighthouse-plugin.toml", manifest);
    write(dir, "tool/rules/p/pack.yaml", pack);
    write(dir, "tool/run", "a");
    write(dir, "tool/module.py", "a");
    write(
        dir,
        "lighthouse.toml",
        &lighthouse_test_support::project("plugins = [{ id = \"p\", path = \"tool\" }]\n"),
    );
    (manifest, pack)
}

/// Writes a plugin listed by `path` into the project at `dir`, opened as
/// `at`: a change to each of its files loads the project again.
fn loads_again_at(dir: &Path, at: &Path) {
    let (manifest, pack) = listed_plugin(dir);
    let mut warm = Warm::new(User::default());
    let mut catalog = || warm.session((at, None), true).unwrap().catalog;

    let mut loaded = catalog();
    assert!(Arc::ptr_eq(&loaded, &catalog()), "nothing changed");

    for (file, text) in [
        ("tool/run", "b".to_owned()),
        // A launcher runs other files of the plugin's directory.
        ("tool/module.py", "bb".to_owned()),
        (
            "tool/lighthouse-plugin.toml",
            manifest.replace("\"0\"", "\"1\""),
        ),
        (
            "tool/rules/p/pack.yaml",
            pack.replace("title: P", "title: Q"),
        ),
    ] {
        // The program keeps its size and time: only reading it tells.
        if file == "tool/run" {
            rewrite(&dir.join(file), &text);
        } else {
            write(dir, file, &text);
        }
        let again = catalog();

        assert!(!Arc::ptr_eq(&loaded, &again), "{file}");
        loaded = again;
    }
}

/// Writes `text` over `file` and keeps its modification time, so that only
/// reading it tells a change of the same size.
fn rewrite(file: &Path, text: &str) {
    let modified = std::fs::metadata(file).unwrap().modified().unwrap();
    std::fs::write(file, text).unwrap();
    let file = std::fs::File::options().write(true).open(file).unwrap();
    file.set_modified(modified).unwrap();
}

#[test]
fn warm_fix() {
    let dir = project_with("error", UNSANDBOXED);
    let mut warm = Warm::new(User::default());
    let at = (dir.path(), None);
    let found = |warm: &mut Warm| {
        let checked = warm.check(at, |session| Ok(request(session))).unwrap();
        checked.run.diagnostics.len()
    };
    assert_eq!(found(&mut warm), 1);

    let fixed = warm
        .fix(at, |_| {
            Ok(Selection {
                unsafe_fixes: Some(true),
                cache: true,
                ..Selection::default()
            })
        })
        .unwrap();

    assert_eq!(fixed.applied.len(), 1, "{:?}", fixed.lines());
    assert_eq!(read(dir.path(), "a.txt"), "a\nb\n");
    assert_eq!(found(&mut warm), 0);
}

#[test]
fn overlays_stand_in_for_files_for_one_request_only() {
    let dir = project("error");
    let mut warm = Warm::new(User::default());
    let at = (dir.path(), None);
    let plain = |warm: &mut Warm| {
        warm.check(at, |session| Ok(request(session)))
            .unwrap()
            .render(Format::Text, None)
    };
    let before = plain(&mut warm);
    assert!(before.contains("a.txt"), "{before}");

    let overlaid = |warm: &mut Warm, texts: &[(&str, &str)]| {
        let overlays = texts
            .iter()
            .map(|(path, text)| (std::path::PathBuf::from(path), (*text).to_owned()))
            .collect();
        warm.check(at, |session| {
            Ok(CheckRequest {
                overlays,
                ..request(session)
            })
        })
        .unwrap()
    };
    assert!(
        overlaid(&mut warm, &[("a.txt", "a\n")])
            .run
            .diagnostics
            .is_empty()
    );
    assert_eq!(
        plain(&mut warm),
        before,
        "an overlay is gone after its request"
    );
    let created = overlaid(&mut warm, &[("b.txt", LONG)]);
    assert_eq!(created.run.diagnostics.len(), 2);
    assert_eq!(plain(&mut warm), before);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        LONG
    );
    assert!(!dir.path().join("b.txt").exists());
}

#[test]
fn an_overlaid_request_that_remembers_or_narrows_to_changes_is_refused() {
    let dir = project("error");
    let mut warm = Warm::new(User::default());
    let at = (dir.path(), None);
    let overlays = || [(std::path::PathBuf::from("a.txt"), "a\n".to_owned())].into();
    let remembered = warm.check(at, |session| {
        Ok(CheckRequest {
            overlays: overlays(),
            store: true,
            ..request(session)
        })
    });
    assert!(
        remembered
            .err()
            .unwrap()
            .to_string()
            .contains("never remembered")
    );
    let narrowed = warm.check(at, |session| {
        Ok(CheckRequest {
            overlays: overlays(),
            changed: true,
            ..request(session)
        })
    });
    assert!(narrowed.err().unwrap().to_string().contains("alternatives"));
}
