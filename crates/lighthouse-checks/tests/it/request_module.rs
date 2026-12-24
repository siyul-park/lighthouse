//! `request.module`: the module of the subject judged, read by cel checks
//! over synthetic projects.

use lighthouse_checks::Checks;
use lighthouse_spec::Catalog;
use serde_json::json;

use crate::{
    function_attributes::flagged,
    support::{Subject, World},
};

const EXAMPLES: &str = "  examples:
    - name: bad
      language: text
      kind: invalid
      files: [{ path: a.txt, body: x }]
      expect: [{ line: 1 }]
    - name: good
      language: text
      kind: valid
      files: [{ path: a.txt, body: x }]
";

/// The local rule that reports the subjects of `select` (a function, which
/// the rule's file scope covers, or a file) for which `condition` holds.
fn rule(select: &str, condition: &str) -> String {
    format!(
        "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/module\nspec:\n  title: Module\n  context: A check.\n  scope: {{ subject: file }}\n  requirement: A check MUST hold.\n  severity: warn\n  check:\n    type: cel\n    select: {select}\n    where: {}\n    message: \"{{{{ {} }}}}\"\n{EXAMPLES}",
        serde_json::to_string(condition).unwrap(),
        if select == "file" {
            "object.path"
        } else {
            "object.name"
        },
    )
}

fn catalog(text: String) -> Result<Catalog, String> {
    Catalog::from_local(
        [("module.yaml".to_owned(), text)].into(),
        &lighthouse_test_support::cel(),
    )
    .map_err(|e| e.to_string())
}

/// `crate` of two files and a child `crate/a`, and `lone` of one file; `crate`
/// imports `a/lib` and `crate/a` is a Rust-like inline module of the first
/// file.
fn project() -> World {
    let mut w = World::default();
    for (module, file) in [
        ("crate", "crate/lib.ucm"),
        ("crate", "crate/more.ucm"),
        ("crate/a", "crate/lib.ucm"),
        ("lone", "lone/l.ucm"),
    ] {
        w.module(module, Some(module), None);
        w.func(module, &format!("f_{}", w.symbols.len()), file);
    }
    w.import_in("crate/lib.ucm", "crate", "a/lib", Some(1));
    w
}

/// The files `condition` flags for the files of `w`, or why the run did not
/// finish.
fn files(w: &World, condition: &str) -> Result<Vec<String>, String> {
    let catalog = catalog(rule("file", condition))?;
    let checks = Checks::new(&lighthouse_test_support::composition(), "local", &catalog)
        .map_err(|e| e.to_string())?;
    let subject = Subject {
        plugin: &checks,
        id: "local",
    };
    let mut found: Vec<String> = w
        .try_diagnose_with(&catalog, &subject, "local/module", json!({}))?
        .into_iter()
        .map(|d| d.file.to_string_lossy().into_owned())
        .collect();
    found.sort();
    Ok(found)
}

fn sorted(mut names: Vec<String>) -> Vec<String> {
    names.sort();
    names
}

fn names(w: &World, select: &str, condition: &str) -> Vec<String> {
    w.names(
        &flagged(w, select, condition, &json!({}))
            .into_iter()
            .collect::<Vec<_>>(),
    )
}

#[test]
fn a_function_reads_the_module_its_id_names() {
    let w = project();
    assert_eq!(
        sorted(names(
            &w,
            "function",
            "request.module.path == object.module"
        )),
        ["f_0", "f_1", "f_2", "f_3"]
    );
    assert_eq!(
        sorted(names(&w, "function", "request.module.imports == ['a/lib']")),
        ["f_0", "f_1"],
        "the module of a function is its own, though the file holds another"
    );
}

#[test]
fn a_file_reads_the_module_of_its_first_symbol() {
    let w = project();
    assert_eq!(
        files(&w, "has(request.module) && request.module.path == 'crate'").unwrap(),
        ["crate/lib.ucm", "crate/more.ucm"]
    );
}

#[test]
fn a_file_of_no_module_has_none_and_an_unguarded_read_is_incomplete() {
    let mut w = project();
    w.import_in("bare/b.ucm", "bare", "crate", Some(1));
    assert_eq!(files(&w, "!has(request.module)").unwrap(), ["bare/b.ucm"]);
    let error = files(&w, "request.module.path == ''").unwrap_err();
    assert!(error.contains("No such key: module"), "{error}");
}

#[test]
fn a_field_no_module_has_is_a_load_error() {
    let error = catalog(rule("file", "request.module.nope == 1"))
        .and_then(|layer| {
            Catalog::overlay(lighthouse_test_support::bundled(), &layer)
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
        .unwrap_err();
    assert!(
        error.contains("reads `nope`, which no native or attribute defines for `module`"),
        "{error}"
    );
}

/// The findings of the rule over the world in `dir`, run warm over `cache`.
fn warm(
    w: &World,
    condition: &str,
    dir: &tempfile::TempDir,
    cache: &std::path::Path,
) -> Vec<String> {
    let catalog = catalog(rule("function", condition)).unwrap();
    let checks = Checks::new(&lighthouse_test_support::composition(), "local", &catalog).unwrap();
    let run = w.run_cached(
        &catalog,
        &[(
            &Subject {
                plugin: &checks,
                id: "local",
            },
            "local/module",
        )],
        dir,
        cache,
    );
    let mut found: Vec<String> = run.diagnostics.iter().map(|d| d.message.clone()).collect();
    found.sort();
    found
}

#[test]
fn a_new_import_in_another_file_of_the_module_changes_what_a_warm_run_reads() {
    let mut w = project();
    let (dir, cache) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let condition = "request.module.imports.exists(i, i == 'z/lib')";

    assert!(warm(&w, condition, &dir, cache.path()).is_empty());
    w.import_in("crate/more.ucm", "crate", "z/lib", Some(1));
    let again = warm(&w, condition, &dir, cache.path());

    assert_eq!(again, ["f_0", "f_1"]);
}

#[test]
fn an_edit_in_another_file_that_leaves_the_values_read_does_not_change_the_findings() {
    let mut w = project();
    let (dir, cache) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let condition = "request.module.imports.exists(i, i == 'a/lib')";

    let before = warm(&w, condition, &dir, cache.path());
    let symbol = w.func("crate", "extra", "crate/more.ucm");
    let after = warm(&w, condition, &dir, cache.path());

    assert_eq!(before, ["f_0", "f_1"]);
    assert_eq!(
        after,
        ["extra", "f_0", "f_1"].map(str::to_owned),
        "the new function is a subject, judged as the others are: {}",
        symbol.name
    );
}
