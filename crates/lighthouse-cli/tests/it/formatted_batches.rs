//! `core/formatted` starts one formatter for the files of a run, and none when
//! nothing changed: a stand-in `goimports` logs each run it is given.

use crate::support::{lighthouse, write};
use lighthouse_test_support::entry;
use lighthouse_test_support::executable;
use std::{
    env, fs,
    path::{Path, PathBuf},
};

/// Lists the files that hold the word UNFORMATTED, as `goimports -l` lists those
/// it would change, and logs the arguments of each run.
const GOIMPORTS: &str = "#!/bin/sh\necho \"$*\" >> \"LOG\"\nfor f in \"$@\"; do\n  case $f in -*) continue ;; esac\n  grep -q UNFORMATTED \"$f\" && echo \"$f\"\ndone\nexit 0\n";

/// A project, and, beside it, the stand-in and its log: the project's files
/// are what a run is keyed on, and the log is not one of them.
struct Project {
    dir: tempfile::TempDir,
    tools: tempfile::TempDir,
    log: PathBuf,
}

fn project() -> Project {
    let config = format!(
        "plugins = [{}]\n[sandbox]\nenabled = false\n[rules]\n\"core/formatted\" = \"error\"\n",
        entry(&lighthouse_test_support::lang_go()),
    );
    let dir = crate::support::project(
        &config,
        &[
            ("go.mod", "module demo\n\ngo 1.22\n"),
            ("a.go", "package demo\n\n// A is a.\nfunc A() {}\n"),
            ("b.go", "package demo\n\n// B is b.\nfunc B() {}\n"),
            (
                "c.go",
                "package demo\n\n// C is c. UNFORMATTED\nfunc C() {}\n",
            ),
        ],
    );
    let tools = tempfile::tempdir().unwrap();
    let log = tools.path().join("goimports.log");
    executable(
        &tools.path().join("goimports"),
        GOIMPORTS.replace("LOG", log.to_str().unwrap()),
    );
    Project { dir, tools, log }
}

fn check(project: &Project) -> String {
    check_with(project, &[])
}

fn check_with(project: &Project, args: &[&str]) -> String {
    let dir = project.dir.path();
    let path = env::join_paths(
        [project.tools.path().to_owned()]
            .into_iter()
            .chain(env::split_paths(&env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let out = lighthouse(dir)
        .env("PATH", path)
        // The parts of a batch are half as many as the threads, so fixed here.
        .env("RAYON_NUM_THREADS", "4")
        .args(["check", "--no-store", "--format", "json", "--rule"])
        .arg("core/formatted")
        .args(args)
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap()
}

/// The runs of the stand-in that were given files.
fn runs(log: &Path) -> Vec<String> {
    fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter(|line| line.contains(".go"))
        .map(str::to_owned)
        .collect()
}

#[test]
fn one_run_formats_every_file_and_a_run_without_changes_starts_none() {
    let project = project();

    let first = check(&project);
    let after_first = runs(&project.log);
    assert_eq!(after_first.len(), 1, "{after_first:?}");
    for file in ["a.go", "b.go", "c.go"] {
        assert!(after_first[0].contains(file), "{after_first:?}");
    }
    assert!(
        first.contains("c.go") && !first.contains("\"a.go\""),
        "{first}"
    );

    assert_eq!(check(&project), first);
    assert_eq!(
        runs(&project.log),
        after_first,
        "a warm run started a formatter"
    );

    write(
        project.dir.path(),
        "a.go",
        "package demo\n\n// A is a, changed.\nfunc A() {}\n",
    );
    assert_eq!(check(&project), first);
    let after_edit = runs(&project.log);
    assert_eq!(
        after_edit.len(),
        2,
        "one run for the unit of the changed file"
    );
    for file in ["a.go", "b.go", "c.go"] {
        assert!(
            after_edit[1].contains(file),
            "the files of the unit are formatted together: {after_edit:?}"
        );
    }
}

#[test]
fn a_large_batch_is_formatted_in_parts_side_by_side() {
    let project = project();
    let dir = project.dir.path();
    for at in 0..157 {
        write(
            dir,
            format!("f{at:03}.go"),
            format!("package demo\n\n// F{at} is a.\nfunc F{at}() {{}}\n"),
        );
    }
    let found = check(&project);

    let started = runs(&project.log);
    assert_eq!(started.len(), 2, "{started:?}");
    assert!(
        found.contains("c.go") && !found.contains("\"f000.go\""),
        "{found}"
    );
}

#[test]
fn the_findings_of_a_command_equal_a_fresh_run_after_an_edit_and_its_undo() {
    let project = project();
    let dir = project.dir.path();
    let clean = "package demo\n\n// A is a.\nfunc A() {}\n";
    let marked = "package demo\n\n// A is a. UNFORMATTED\nfunc A() {}\n";

    for text in [clean, marked, clean, marked] {
        write(dir, "a.go", text);
        let fresh = check_with(&project, &["--no-cache"]);
        assert_eq!(check(&project), fresh, "after writing {text:?}");
        assert_eq!(check(&project), fresh, "again after writing {text:?}");
    }
}

/// A YAML file whose only code is Go: a region of it is analyzed as Go, but
/// a program reads the file, which is YAML.
#[test]
fn a_host_file_is_not_handed_to_the_formatter_of_its_regions() {
    let project = project();
    let dir = project.dir.path();
    let config = format!(
        "plugins = [{}, {}]\nextends = [\"design/recommended\"]\ninjections = [{{ id = \"code\", files = [\"code.yaml\"], select = \"$.documents[0]['code']\", language = \"go\" }}]\n[sandbox]\nenabled = false\n[rules]\n\"core/formatted\" = \"error\"\n",
        entry(&lighthouse_test_support::lang_go()),
        entry(&lighthouse_test_support::lang_yaml()),
    );
    write(
        dir,
        "lighthouse.toml",
        lighthouse_test_support::project(&config),
    );
    write(
        dir,
        "code.yaml",
        "code: |\n  package p\n\n  // UNFORMATTED\n",
    );

    let found = check(&project);

    let started = fs::read_to_string(&project.log).unwrap();
    assert!(started.contains("c.go"), "{started}");
    assert!(!started.contains("code.yaml"), "{started}");
    assert!(!found.contains("code.yaml"), "{found}");
}
