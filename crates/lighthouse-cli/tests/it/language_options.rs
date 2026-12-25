//! A message about a setting names it as `lighthouse.toml` accepts it.

use crate::support::{lighthouse, write};
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// A language, its plugin and a source file of it.
type Language = (&'static str, fn() -> PathBuf, (&'static str, &'static str));

/// What `check` says of the project `spec` with the file `source`.
fn said(spec: &str, source: (&str, &str)) -> String {
    let dir: TempDir = tempfile::tempdir().unwrap();
    write(
        &dir,
        "lighthouse.toml",
        lighthouse_test_support::project(spec),
    );
    write(&dir, source.0, source.1);
    let out = lighthouse(dir.path())
        .args(["check", "--no-store"])
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap() + &String::from_utf8(out.stderr).unwrap()
}

#[test]
fn an_unknown_language_option_is_named_with_its_table() {
    let languages: [Language; 4] = [
        (
            "go",
            lighthouse_test_support::lang_go,
            ("a.go", "package a\n"),
        ),
        ("rust", lighthouse_test_support::lang_rust, ("a.rs", "")),
        (
            "typescript",
            lighthouse_test_support::lang_typescript,
            ("a.ts", ""),
        ),
        ("python", lighthouse_test_support::lang_python, ("a.py", "")),
    ];
    for (language, plugin, source) in languages {
        let plugin: &Path = &plugin();
        let said = said(
            &format!(
                "plugins = [{{ id = \"lang-{language}\", path = {plugin:?} }}]\n[languages.{language}]\nbogus = 1\n"
            ),
            source,
        );
        assert!(
            said.contains(&format!("[spec.languages.{language}]")),
            "{language}: {said}"
        );
    }
}

#[test]
fn an_unknown_model_is_answered_with_the_table_that_declares_providers() {
    let said = said("[models]\nclassification = \"nobody/x\"\n", ("a.txt", ""));
    assert!(said.contains("[spec.models.providers.<name>]"), "{said}");
}

#[test]
fn the_rust_plugin_brings_no_pack() {
    let plugin = lighthouse_test_support::lang_rust();
    let said = said(
        &format!(
            "plugins = [{{ id = \"lang-rust\", path = {plugin:?} }}]\nextends = [\"rust/recommended\"]\n"
        ),
        ("a.rs", ""),
    );
    assert!(
        said.contains("`rust/recommended`: no plugin that was found has a pack `rust`"),
        "{said}"
    );
    assert!(!said.contains("add it to `plugins`"), "{said}");
}
