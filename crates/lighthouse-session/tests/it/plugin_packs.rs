//! A pack comes from the plugin that provides it: `extends` enables it, the
//! plugin is listed once and only when it is external, and a plugin the
//! project brings is loaded together with its catalog.

use lighthouse_session::environment::User;
use std::path::Path;

use lighthouse_session::Session;
use tempfile::TempDir;

use crate::fixture::{session, write};

const MANIFEST: &str = "apiVersion = \"lighthouse/v1alpha1\"\nkind = \"Plugin\"\n[metadata]\nname = \"lang-x\"\n[spec]\nversion = \"1\"\ncatalog = \"rules\"\n[spec.runtime]\ncommand = \"./run\"\n";

const PACK: &str = "apiVersion: lighthouse/v1alpha1\nkind: Pack\nmetadata:\n  name: x\nspec:\n  title: X\n  intro: x\n  sections:\n    - name: s\n      title: S\n      intro: x\n      rules: [a]\n";

const RULE: &str = "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: x/a\nspec:\n  title: A\n  context: i\n  scope: { subject: file }\n  requirement: A MUST b.\n  severity: warn\n  check:\n    type: cel\n    select: file\n    where: \"false\"\n    message: m\n    evidence:\n      path: object.path\n  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{ path: a.txt, body: \"a\\n\" }]\n      expect: [{ line: 1 }]\n    - name: good\n      language: text\n      kind: valid\n      files: [{ path: a.txt, body: \"a\\n\" }]\n";

/// A project that lists `lang-x`, a plugin of its own with the pack `x`.
fn with_pack(spec: &str) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project(spec),
    );
    plugin(dir.path(), "plugins/lang-x");
    dir
}

/// Writes the plugin `lang-x` with its pack into `at`, a directory of the
/// project at `root`.
fn plugin(root: &Path, at: &str) {
    write(root, &format!("{at}/lighthouse-plugin.toml"), MANIFEST);
    write(root, &format!("{at}/rules/x/pack.yaml"), PACK);
    write(root, &format!("{at}/rules/x/s/a.yaml"), RULE);
}

/// Where a project keeps a plugin that is found by its id.
const INSTALLED: &str = ".lighthouse/plugins/lang-x";

const LISTED: &str =
    "plugins = [{ id = \"lang-x\", path = \"plugins/lang-x\" }]\nextends = [\"x/recommended\"]\n";

fn load(dir: &Path) -> lighthouse_session::Result<Session> {
    Session::load(dir, None, &User::default())
}

#[test]
fn a_listed_plugin_ships_its_packs_to_the_project() {
    let dir = with_pack(LISTED);

    let session = session(dir.path());

    assert!(session.catalog.rule("x/a").is_some());
    assert!(session.catalog.projects().get("x/recommended").is_some());
    assert!(
        lighthouse_session::active_rules(&session)
            .unwrap()
            .contains("x/a")
    );
}

#[test]
fn a_project_loads_the_listed_plugin_and_its_catalog() {
    let dir = with_pack(LISTED);

    let session = session(dir.path());

    assert!(session.catalog.rule("x/a").is_some());
    assert!(
        lighthouse_session::active_rules(&session)
            .unwrap()
            .contains("x/a")
    );
}

#[test]
fn a_pack_whose_plugin_is_not_listed_names_the_plugin_to_list() {
    let dir = with_pack("extends = [\"x/recommended\"]\n");
    plugin(dir.path(), INSTALLED);
    let session = session(dir.path());

    let error = lighthouse_session::active_rules(&session)
        .unwrap_err()
        .to_string();

    assert!(
        error.contains("`x/recommended`: pack `x` comes from plugin `lang-x`; add it to `plugins`"),
        "{error}"
    );
}

#[test]
fn a_bundled_plugin_is_not_listed() {
    for id in ["core", "design", "testing", "lang-cel", "local"] {
        let dir = with_pack(&format!("plugins = [\"{id}\"]\n"));

        let error = load(dir.path()).err().unwrap();

        assert!(error.to_string().contains(&format!("`{id}`")), "{error}");
        assert!(
            error.to_string().contains("remove it from `plugins`"),
            "{error}"
        );
    }
}

#[test]
fn spec_validate_reports_a_bundled_plugin_and_a_pack_without_its_plugin() {
    let dir = with_pack(LISTED);
    let bundled = dir.path().join("bundled.toml");
    let missing = dir.path().join("missing.toml");
    write(
        dir.path(),
        "bundled.toml",
        &lighthouse_test_support::project("plugins = [\"core\"]\n"),
    );
    write(
        dir.path(),
        "missing.toml",
        &lighthouse_test_support::project("extends = [\"x/recommended\"]\n"),
    );
    plugin(dir.path(), INSTALLED);
    let session = session(dir.path());

    let found = lighthouse_session::validate_paths(&session, &[bundled, missing], false).unwrap();

    let messages: Vec<&str> = found.problems.iter().map(|p| p.message.as_str()).collect();
    assert!(
        messages
            .iter()
            .any(|m| m.contains("plugin `core` is bundled: remove it from `plugins`")),
        "{messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("pack `x` comes from plugin `lang-x`; add it to `plugins`")),
        "{messages:?}"
    );
}

#[test]
fn the_docs_cover_the_packs_of_the_plugins_of_the_repository() {
    let dir = with_pack(LISTED);

    let docs = lighthouse_session::pack_docs(dir.path()).unwrap();

    assert!(docs.contains_key("rules/x/a.md"), "{:?}", docs.keys());
    assert!(docs.contains_key("rules/core/max-lines.md"));
}

#[test]
fn a_plugin_is_added_to_the_listed_ones_of_a_project_file() {
    let none = lighthouse_test_support::project("extends = [\"core/recommended\"]\n");
    let some = lighthouse_test_support::project("plugins = [\"a\"]\n");

    let added = lighthouse_test_support::listing(&none, "{ id = \"b\", path = \"p\" }");
    let appended = lighthouse_test_support::listing(&some, "\"b\"");

    assert!(
        added.contains("\"id\" = \"b\"") && added.contains("core/recommended"),
        "{added}"
    );
    assert!(
        appended.contains("\"a\"") && appended.contains("\"b\""),
        "{appended}"
    );
}

const NATIVE_MANIFEST: &str = "apiVersion = \"lighthouse/v1alpha1\"\nkind = \"Plugin\"\n[metadata]\nname = \"lang-x\"\n[spec]\nversion = \"1\"\ncatalog = \"rules\"\n[spec.provides]\nlanguages = [\"x\"]\n[spec.runtime]\ncommand = \"./run\"\n[[spec.attributes]]\nsubject = \"file\"\nfield = \"marker_count\"\ndescription = \"how many markers the file holds\"\nschema = { type = \"integer\" }\nkind = \"observation\"\ncitation = \"the fixture plugin\"\n";

fn reading(rule: &str, name: &str, field: &str) -> String {
    rule.replace("name: x/a", name).replace(
        "where: \"false\"",
        &format!("where: \"object.{field} > 0\""),
    )
}

#[test]
fn a_native_of_a_listed_plugin_is_read_by_its_own_pack_and_by_the_local_rules() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project(LISTED),
    );
    write(
        dir.path(),
        "plugins/lang-x/lighthouse-plugin.toml",
        NATIVE_MANIFEST,
    );
    write(dir.path(), "plugins/lang-x/rules/x/pack.yaml", PACK);
    write(
        dir.path(),
        "plugins/lang-x/rules/x/s/a.yaml",
        &reading(RULE, "name: x/a", "marker_count"),
    );
    write(
        dir.path(),
        ".lighthouse/rules/c.yaml",
        &reading(RULE, "name: local/c", "marker_count"),
    );

    let session = session(dir.path());

    assert!(session.catalog.rule("x/a").is_some());
    assert!(session.catalog.rule("local/c").is_some());
}

#[test]
fn a_native_of_a_plugin_that_is_not_listed_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project(""),
    );
    write(
        dir.path(),
        ".lighthouse/rules/c.yaml",
        &reading(RULE, "name: local/c", "marker_count"),
    );

    let error = load(dir.path()).err().unwrap();

    assert!(error.to_string().contains("marker_count"), "{error}");
}

#[test]
fn a_native_two_plugins_declare_with_different_schemas_names_both() {
    let dir = tempfile::tempdir().unwrap();
    let other = NATIVE_MANIFEST
        .replace("lang-x", "lang-y")
        .replace("{ type = \\\"integer\\\" }", "{ type = \"string\" }")
        .replace(
            "schema = { type = \"integer\" }",
            "schema = { type = \"string\" }",
        );
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project(
            "plugins = [{ id = \"lang-x\", path = \"plugins/lang-x\" }, { id = \"lang-y\", path = \"plugins/lang-y\" }]\n",
        ),
    );
    write(
        dir.path(),
        "plugins/lang-x/lighthouse-plugin.toml",
        NATIVE_MANIFEST,
    );
    write(dir.path(), "plugins/lang-y/lighthouse-plugin.toml", &other);

    let error = load(dir.path()).err().unwrap();

    let message = error.to_string();
    assert!(
        message.contains("lang-x")
            && message.contains("lang-y")
            && message.contains("marker_count"),
        "{message}"
    );
}

#[test]
fn a_local_rule_reads_a_native_of_a_plugin_that_a_local_project_lists() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project("extends = [\"shared\"]\n"),
    );
    write(
        dir.path(),
        ".lighthouse/rules/shared.yaml",
        "apiVersion: lighthouse/v1alpha1\nkind: Project\nmetadata: {name: shared}\nspec:\n  plugins: [{id: lang-x, path: plugins/lang-x}]\n",
    );
    write(
        dir.path(),
        "plugins/lang-x/lighthouse-plugin.toml",
        NATIVE_MANIFEST,
    );
    write(dir.path(), "plugins/lang-x/rules/x/pack.yaml", PACK);
    write(
        dir.path(),
        "plugins/lang-x/rules/x/s/a.yaml",
        &reading(RULE, "name: x/a", "marker_count"),
    );
    write(
        dir.path(),
        ".lighthouse/rules/c.yaml",
        &reading(RULE, "name: local/c", "marker_count"),
    );

    let session = session(dir.path());

    assert!(session.catalog.rule("local/c").is_some());
}

#[test]
fn spec_validate_sees_the_plugins_a_project_it_extends_lists() {
    let dir = with_pack("");
    write(
        dir.path(),
        ".lighthouse/rules/shared.yaml",
        "apiVersion: lighthouse/v1alpha1\nkind: Project\nmetadata: {name: shared}\nspec:\n  plugins: [{id: lang-x, path: plugins/lang-x}]\n",
    );
    write(
        dir.path(),
        "other.toml",
        &lighthouse_test_support::project("extends = [\"shared\"]\n[rules]\n\"x/a\" = \"warn\"\n"),
    );
    let session = session(dir.path());

    let found =
        lighthouse_session::validate_paths(&session, &[dir.path().join("other.toml")], false)
            .unwrap();

    assert!(found.problems.is_empty(), "{:?}", found.problems);
}

/// The problems of validating a project file of `spec` in the project at `dir`.
fn problems_of(dir: &Path, spec: &str) -> Vec<String> {
    write(dir, "other.toml", &lighthouse_test_support::project(spec));
    lighthouse_session::validate_paths(&session(dir), &[dir.join("other.toml")], false)
        .unwrap()
        .problems
        .into_iter()
        .map(|problem| problem.message)
        .collect()
}

#[test]
fn spec_validate_reads_the_natives_of_a_plugin_the_project_does_not_list() {
    let dir = with_pack("");
    write(
        dir.path(),
        "plugins/lang-x/lighthouse-plugin.toml",
        NATIVE_MANIFEST,
    );
    write(
        dir.path(),
        "plugins/lang-x/rules/x/s/a.yaml",
        &reading(RULE, "name: x/a", "marker_count"),
    );

    let problems = problems_of(
        dir.path(),
        "plugins = [{ id = \"lang-x\", path = \"plugins/lang-x\" }]\nextends = [\"x/recommended\"]\n",
    );

    assert!(problems.is_empty(), "{problems:?}");
}

#[test]
fn spec_validate_of_a_file_without_a_plugin_is_not_broken_by_local_rules_over_it() {
    let dir = with_pack(LISTED);
    write(
        dir.path(),
        ".lighthouse/rules/over.yaml",
        "apiVersion: lighthouse/v1alpha1\nkind: Project\nmetadata: {name: over}\nspec:\n  extends: [x/recommended]\n",
    );

    let problems = problems_of(dir.path(), "extends = [\"core/recommended\"]\n");

    assert!(problems.is_empty(), "{problems:?}");
}
