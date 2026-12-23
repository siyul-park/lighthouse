//! What the tests of the command line share: the binary in a project, the
//! files of one, and what it printed.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Output,
};

use assert_cmd::Command;
use serde_json::Value;
use tempfile::TempDir;

/// The `Cargo.toml` of the crate `demo`.
pub(crate) const CARGO: &str =
    "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";

/// The user-level directories of a test, inside its project.
pub(crate) fn home(dir: &Path) -> [(&'static str, PathBuf); 3] {
    ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"]
        .map(|name| (name, dir.join(lighthouse_test_support::USER_DIRS)))
}

/// The binary in `dir`, with the user-level directories inside it and no
/// server: nothing leaks between tests, and no process outlives one. The
/// tests of `lighthouse serve` start their own, which end with them.
pub(crate) fn lighthouse(dir: impl AsRef<Path>) -> Command {
    let dir = dir.as_ref();
    let mut command = Command::cargo_bin("lighthouse").unwrap();
    command
        .current_dir(dir)
        .envs(home(dir))
        .env("LIGHTHOUSE_NO_SERVE", "1");
    command
}

/// What [`lighthouse`] run with `args` answers.
pub(crate) fn output(dir: impl AsRef<Path>, args: &[&str]) -> Output {
    lighthouse(dir).args(args).output().unwrap()
}

pub(crate) fn stdout(command: &mut Command) -> String {
    String::from_utf8(command.output().unwrap().stdout).unwrap()
}

/// The JSON document `out` printed.
pub(crate) fn json(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stderr)))
}

/// The JSON lines of `text`.
pub(crate) fn records(text: &str) -> Vec<Value> {
    text.lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// A project of `spec`, the `spec` of its `lighthouse.toml`, with `files`.
pub(crate) fn project(spec: &str, files: &[(&str, &str)]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let config = lighthouse_test_support::project(spec);
    write(&dir, "lighthouse.toml", &config);
    for (name, text) in files {
        write(&dir, name, text);
    }
    dir
}

/// Writes `text` to the file `name` of `dir`, making its directories.
pub(crate) fn write(dir: impl AsRef<Path>, name: impl AsRef<Path>, text: impl AsRef<[u8]>) {
    let path = dir.as_ref().join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

pub(crate) fn read(dir: impl AsRef<Path>, name: &str) -> String {
    fs::read_to_string(dir.as_ref().join(name)).unwrap()
}

/// `git` in `dir`, apart from the configuration of the user.
pub(crate) fn git(dir: impl AsRef<Path>, args: &[&str]) {
    let status = std::process::Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}
