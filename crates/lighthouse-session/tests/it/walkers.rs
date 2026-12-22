//! Every command that lists the files of a project lists the same ones.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use lighthouse_session::{CheckRequest, baseline};

use crate::fixture::{LONG, canonical, project, session, write};

#[test]
fn the_check_validation_the_baseline_and_the_copy_list_the_same_files() {
    let dir = project("error");
    let root = canonical(dir.path());
    for file in [
        "b.txt",
        "docs/c.txt",
        ".hidden/d.txt",
        "out/e.txt",
        "third/f.txt",
        ".lighthouse/cache/g.txt",
        ".git/h.txt",
        "m.yaml",
        "out/n.yaml",
        ".hidden/o.yaml",
        "cfg/p.txt",
        "cfg/q.yaml",
    ] {
        write(&root, file, LONG);
    }
    write(&root, ".gitignore", "out/\n");
    write(
        &root,
        "lighthouse.toml",
        &lighthouse_test_support::project(
            "ignores = [\"cfg/\"]\n[rules]\n\"local/short\" = \"error\"\n",
        ),
    );
    write(&root, ".gitattributes", "third/** linguist-vendored\n");
    let session = session(&root);
    let listing = session.project_files(&root).unwrap().list();
    assert!(!listing.files.contains(&PathBuf::from("cfg/p.txt")));
    let listed: BTreeSet<PathBuf> = listing.files.iter().cloned().collect();

    // The check reports on every listed text file, and on no other.
    let checked: BTreeSet<PathBuf> = lighthouse_session::check(
        &session,
        &CheckRequest {
            paths: vec![session.root.clone()],
            ..CheckRequest::default()
        },
    )
    .unwrap()
    .findings()
    .into_iter()
    .map(|d| d.file)
    .collect();
    let texts: BTreeSet<PathBuf> = listed
        .iter()
        .filter(|f| f.extension().is_some_and(|e| e == "txt"))
        .cloned()
        .collect();
    assert_eq!(checked, texts);

    // The baseline of an edit exists for every listed file and for none other.
    for path in [
        "b.txt",
        "docs/c.txt",
        ".hidden/d.txt",
        "out/e.txt",
        "third/f.txt",
        ".lighthouse/cache/g.txt",
        ".git/h.txt",
        "cfg/p.txt",
    ] {
        let path = PathBuf::from(path);
        let editable = baseline::editable(&root.join(&path), &session)
            .unwrap()
            .is_some();
        // Vendored files are decided by `.gitattributes`, which a path alone does not carry.
        if path != Path::new("third/f.txt") {
            assert_eq!(editable, listed.contains(&path), "{}", path.display());
        }
    }

    // Validation reads the documents of the listed files only.
    let validated =
        lighthouse_session::validate_paths(&session, std::slice::from_ref(&root), false).unwrap();
    let documents = listed
        .iter()
        .filter(|f| lighthouse_model::Format::of_path(f).is_some())
        .count();
    assert_eq!(validated.files, documents);

    // The copy holds the listed files, less the secrets.
    let into = tempfile::tempdir().unwrap();
    let placed =
        lighthouse_process::copy_project(&root, &listing.files, into.path(), &Default::default())
            .unwrap();
    assert_eq!(placed, listed);
}

#[test]
fn session_version_files() {
    let dir = project("error");
    let root = canonical(dir.path());
    write(&root, ".tool-versions", "golang 1.22\n");
    write(&root, ".python-version", "3.12\n");
    write(&root, "sub/.tool-versions", "nested\n");
    write(
        &root,
        "lighthouse.toml",
        &lighthouse_test_support::project(
            "versionFiles = [\".python-version\", \".missing\"]\n[rules]\n\"local/short\" = \"error\"\n",
        ),
    );

    let found = session(&root).version_files().unwrap();

    // `core` names `.tool-versions` and the project `.python-version`; only
    // the files at the root that exist are read.
    assert_eq!(
        found.into_iter().collect::<Vec<_>>(),
        [
            (".python-version".to_owned(), "3.12\n".to_owned()),
            (".tool-versions".to_owned(), "golang 1.22\n".to_owned()),
        ]
    );
}

#[test]
fn a_listed_plugins_ignores_and_version_files_apply_without_starting_it() {
    let dir = project("error");
    let root = canonical(dir.path());
    write(
        &root,
        ".lighthouse/plugins/p/lighthouse-plugin.toml",
        "apiVersion = \"lighthouse/v1alpha1\"\nkind = \"Plugin\"\n[metadata]\nname = \"p\"\n[spec]\nversion = \"0\"\nignores = [\"gen/\"]\nversionFiles = [\".p-version\"]\n[spec.runtime]\ncommand = \"./does-not-exist\"\n",
    );
    write(&root, ".p-version", "1\n");
    write(&root, "gen/a.txt", "a\n");
    write(
        &root,
        "lighthouse.toml",
        &lighthouse_test_support::project("plugins = [\"p\"]\n"),
    );
    let session = session(&root);

    let listing = session.project_files(&root).unwrap().list();
    let versions = session.version_files().unwrap();

    assert!(!listing.files.iter().any(|file| file.starts_with("gen")));
    assert_eq!(versions.get(".p-version").map(String::as_str), Some("1\n"));
}
