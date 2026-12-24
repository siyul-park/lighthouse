//! What the tests of the session share: a text project with one local
//! rule, a session over it that reads nothing of the user's own, and a git
//! repository around it.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
};

use lighthouse_model::{AgentKind, Attribution};
use lighthouse_session::{Session, environment::User};
use tempfile::TempDir;

/// The process's working directory is shared, so whoever changes or reads it
/// holds this.
static CWD: Mutex<()> = Mutex::new(());

/// A note must be short: a text file of more than two lines is a finding, and
/// the fix keeps its first two lines with a command.
const SHORT: &str = r#"apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: local/short
  uid: 3f2a9c1e-5b7d-4e8f-9a1b-2c3d4e5f6a7b
spec:
  title: Notes are short
  context: Notes are read at a glance.
  scope:
    subject: file
  requirement: A note MUST NOT run past two lines.
  severity: SEVERITY
  check:
    type: cel
    select: file
    where: "object.path.endsWith(\".txt\") && object.lines > 2"
    message: "{{ object.path }} is too long"
    evidence:
      path: object.path
  fix:
    safety: SAFETY
    type: command
    command: [sh, "-c", "head -n 2 \"$1\"", sh, "{{ request.file.path }}"]
    output: stdout
  examples:
    - name: long
      language: text
      kind: invalid
      files:
        - path: a.txt
          body: "a\nb\nc\n"
      expect: [{ line: 1 }]
      fixed:
        - path: a.txt
          body: "a\nb\n"
    - name: short
      language: text
      kind: valid
      files:
        - path: a.txt
          body: "a\nb\n"
"#;

/// The text of the file the rule fails.
pub(crate) const LONG: &str = "a\nb\nc\n";

/// Extra spec for a project whose programs run without the sandbox: a test
/// that runs a program needs it on a machine whose sandbox is unavailable.
pub(crate) const UNSANDBOXED: &str = "[sandbox]\nenabled = false\n";

/// Runs `f` with `dir` as the working directory of the process.
pub(crate) fn in_dir<T>(dir: &Path, f: impl FnOnce() -> T) -> T {
    let _held = CWD.lock().unwrap_or_else(|e| e.into_inner());
    let before = env::current_dir().unwrap();
    env::set_current_dir(dir).unwrap();
    let out = f();
    env::set_current_dir(before).unwrap();
    out
}

pub(crate) fn write(dir: &Path, name: &str, text: &str) {
    let path = dir.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

pub(crate) fn read(dir: &Path, name: &str) -> String {
    fs::read_to_string(dir.join(name)).unwrap()
}

/// A text project whose local rule `local/short` is authored at
/// `severity` and fails `a.txt` ([`LONG`]). Nothing else is in it.
pub(crate) fn project(severity: &str) -> TempDir {
    project_with(severity, "")
}

/// `project`, with `extra` lines of TOML at the end of the project's spec.
pub(crate) fn project_with(severity: &str, extra: &str) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project(&format!(
            "[rules]\n\"local/short\" = \"{severity}\"\n{extra}"
        )),
    );
    write(
        dir.path(),
        ".lighthouse/rules/short.yaml",
        &SHORT.replace("SEVERITY", severity).replace(
            "SAFETY",
            if severity == "error" {
                "safe"
            } else {
                "unsafe"
            },
        ),
    );
    write(dir.path(), "a.txt", LONG);
    dir
}

pub(crate) fn session(dir: &Path) -> Session {
    Session::load_in(dir, None, &User::default()).unwrap()
}

pub(crate) fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// `project`, committed in a git repository of its own.
pub(crate) fn repo(severity: &str) -> TempDir {
    let dir = project(severity);
    git(dir.path(), &["init", "-q", "-b", "main"]);
    git(dir.path(), &["config", "user.name", "Kim"]);
    git(dir.path(), &["config", "user.email", "kim@example.com"]);
    write(
        dir.path(),
        ".gitignore",
        ".lighthouse/*.db*\n.lighthouse/cache\n",
    );
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-q", "-m", "first"]);
    dir
}

pub(crate) fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap()
}

/// The person who judges.
pub(crate) fn kim() -> Attribution {
    Attribution::new(AgentKind::Person, Some("kim".to_owned()))
}
