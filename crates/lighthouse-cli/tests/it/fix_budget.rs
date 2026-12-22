//! The classification budget of a fix run: one for all of its checks, and a
//! finding that cannot be asked about again never looks fixed.

use std::{fs, path::Path};

use serde_json::{Value, json};
use tempfile::TempDir;

use crate::{
    cache_fixtures::write,
    mcp::Client,
    models::{UNSANDBOXED, project},
    models_plugin::lighthouse,
};

/// The one function a model decides about.
const DECIDED: &str = "pub fn maybe_bad() {}\n";

/// An agent that changes the body of the function and keeps its name, which
/// the model fails as before when it is asked.
const TOUCH: &str = "sed 's/maybe_bad() {}/maybe_bad() { let _x = 1; }/' src/lib.rs > src/lib.rs.new && mv src/lib.rs.new src/lib.rs\n";

const RENAME_PLAIN: &str =
    "sed 's/bad_one/fixed_one/' src/lib.rs > src/lib.rs.new && mv src/lib.rs.new src/lib.rs\n";

/// A project whose `local/naming-ban` findings a model may fix with `agent`,
/// over the classification provider `classifier` with `budget` requests.
fn budgeted(lib: &str, agent: &str, budget: usize, classifier: Option<&str>) -> (TempDir, TempDir) {
    let scripts = tempfile::tempdir().unwrap();
    write(scripts.path(), "agent.sh", agent);
    let fake = lighthouse_test_support::fake_model().join("fake-model");
    let fake = fake.to_str().unwrap();
    let command = match classifier {
        Some(script) => {
            write(scripts.path(), "classify.sh", &script.replace("FAKE", fake));
            format!("[\"sh\", {:?}]", scripts.path().join("classify.sh"))
        }
        None => format!("[{fake:?}, \"command\"]"),
    };
    let dir = project(&format!(
        "[models]\nclassification = \"fake/any\"\nagent = \"agent/m\"\nbudget = {budget}\n[models.providers.fake]\nprotocol = \"typesafe\"\ncommand = {command}\n[models.providers.agent]\ncommand = [\"sh\", {:?}]\n[fix]\nunsafe = true\nrules = [\"local/naming-ban\"]\n{UNSANDBOXED}",
        scripts.path().join("agent.sh")
    ));
    write(dir.path(), "src/lib.rs", lib);
    (dir, scripts)
}

fn fix(dir: &Path) -> Value {
    Client::start(dir)
        .tool("fix", json!({"rule": ["local/naming-ban"]}))
        .unwrap()
}

fn asked(dir: &Path) -> usize {
    fs::read_to_string(dir.join("calls")).map_or(0, |t| t.len())
}

fn lib(dir: &TempDir) -> String {
    fs::read_to_string(dir.path().join("src/lib.rs")).unwrap()
}

#[test]
fn a_fix_has_one_budget_and_declines_what_it_cannot_ask_about_again() {
    let (dir, _scripts) = budgeted(DECIDED, TOUCH, 1, None);

    let fixed = fix(dir.path());

    assert_eq!(asked(dir.path()), 1, "{fixed}");
    assert_eq!(lib(&dir), DECIDED, "{fixed}");
    assert!(fixed["applied"].as_array().unwrap().is_empty(), "{fixed}");
    let reason = fixed["declined"][0]["reason"].as_str().unwrap();
    assert!(reason.contains("the model budget was spent"), "{fixed}");
    // One request to classify and one run of the agent.
    assert_eq!(fixed["usage"]["calls"], 2, "{fixed}");
    assert_eq!(fixed["usage"]["agent"]["runs"], 1, "{fixed}");
    assert!(
        fixed["messages"]
            .to_string()
            .contains("the model budget (1) was spent: 1 subject(s)"),
        "{fixed}"
    );
}

#[test]
fn a_fix_declines_what_the_model_fails_to_answer_about_again() {
    let once = "if [ -f asked ]; then cat >/dev/null; exit 3; fi\ntouch asked\nexec FAKE command\n";
    let (dir, _scripts) = budgeted(DECIDED, TOUCH, 100, Some(once));

    let fixed = fix(dir.path());

    assert_eq!(lib(&dir), DECIDED, "{fixed}");
    let reason = fixed["declined"][0]["reason"].as_str().unwrap();
    assert!(reason.contains("a model failed"), "{fixed}");
    assert!(
        fixed["messages"]
            .to_string()
            .contains("model fake/any failed"),
        "{fixed}"
    );
}

#[test]
fn a_fix_that_changes_nothing_says_what_its_checks_spent() {
    let (dir, _scripts) = budgeted(DECIDED, "true\n", 1, None);

    let fixed = fix(dir.path());

    assert_eq!(fixed["usage"]["calls"], 2, "{fixed}");

    let (dir, _scripts) = budgeted("pub fn maybe_good() {}\n", "true\n", 1, None);

    let fixed = fix(dir.path());

    assert_eq!(fixed["usage"]["calls"], 1, "{fixed}");
    assert!(fixed["usage"]["agent"].is_null(), "{fixed}");
}

#[test]
fn a_fix_asks_once_about_a_subject_it_does_not_change() {
    let source = "pub fn bad_one() {}\npub fn maybe_bad() {}\n";
    let (dir, _scripts) = budgeted(source, RENAME_PLAIN, 100, None);

    let out = lighthouse(
        dir.path(),
        &[
            "check",
            "--fix",
            "--no-cache",
            "--no-store",
            "--rule",
            "local/naming-ban",
        ],
    );

    assert!(lib(&dir).contains("fixed_one"), "{out:?}");
    // Once by the fix, and once by the check that follows it, a run of its own.
    assert_eq!(asked(dir.path()), 2, "{out:?}");
}

#[test]
fn a_new_subject_that_cannot_be_asked_about_is_told() {
    let agent = format!("{RENAME_PLAIN}echo 'pub fn maybe_new() {{}}' >> src/lib.rs\n");
    let source = "pub fn bad_one() {}\npub fn maybe_good() {}\n";
    let (dir, _scripts) = budgeted(source, &agent, 1, None);

    let fixed = fix(dir.path());

    assert_eq!(fixed["applied"].as_array().unwrap().len(), 1, "{fixed}");
    assert!(
        fixed["messages"]
            .to_string()
            .contains("in the files the fix changed could not be asked about"),
        "{fixed}"
    );
}

#[test]
fn a_finding_that_cannot_be_asked_about_is_not_resolved_in_the_store() {
    let (dir, _scripts) = budgeted(DECIDED, "true\n", 1, None);
    let resolved = |dir: &Path| {
        let out = lighthouse(
            dir,
            &["review", "list", "--status", "resolved", "--format", "json"],
        );
        String::from_utf8(out.stdout).unwrap()
    };
    lighthouse(dir.path(), &["check", "--no-cache"]);
    let before = resolved(dir.path());
    let toml = dir.path().join("lighthouse.toml");
    let bound = fs::read_to_string(&toml).unwrap();
    let spent = bound.replace("\"budget\" = 1", "\"budget\" = 0");
    assert_ne!(spent, bound);
    fs::write(&toml, spent).unwrap();

    lighthouse(dir.path(), &["check", "--no-cache"]);

    assert_eq!(resolved(dir.path()), before);
}
