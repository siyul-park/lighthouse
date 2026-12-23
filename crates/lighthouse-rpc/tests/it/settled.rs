//! The comments and extents of the model, per language: the case
//! `tests/conformance/settled/<language>` is a project of comments that are
//! hard to join, attach or bound, and the golden holds what the language's
//! provider gives the host through the adapter. Regenerate with
//! `UPDATE_GOLDEN=1 cargo test -p lighthouse-rpc --test it settled` and read
//! the diff.

use std::{fs, path::Path};

use crate::support::model::{case, claimed, connect, golden, index};
use lighthouse_model::{Span, ucm::File};
use lighthouse_plugin::{Source, Workspace};
use serde_json::{Map, Value, json};

/// The span as `line:col-line:col`, which a diff shows on one line.
fn at(span: Span) -> String {
    let (start, end) = (span.start, span.end);
    format!("{}:{}-{}:{}", start.line, start.col, end.line, end.col)
}

/// Per file of the case, the comments and the extent of each symbol.
fn modelled(case: &Path, plugin: &Path) -> Value {
    let root = case.join("project").canonicalize().unwrap();
    let provider = connect(plugin, &root);
    let paths = claimed(&root, &*provider);
    let files: Vec<File> = paths
        .iter()
        .map(|path| File {
            path: path.into(),
            lang: provider.manifest().id.clone(),
            ..File::default()
        })
        .collect();
    let texts: Vec<String> = paths
        .iter()
        .map(|path| fs::read_to_string(root.join(path)).unwrap())
        .collect();
    let sources: Vec<Source<'_>> = files
        .iter()
        .zip(&texts)
        .map(|(file, text)| Source {
            file,
            text,
            regions: &[],
        })
        .collect();
    let mut indexed = index(&*provider, &Workspace::new(&root), ".", &sources, &paths);
    let unit = indexed.units.remove(0);
    indexed.notices.extend(unit.notices);
    indexed.incomplete.extend(unit.incomplete);
    let mut found: Map<String, Value> = Map::new();
    for fragment in &unit.fragments {
        for file in &fragment.files {
            let comments: Vec<Value> = fragment
                .comments
                .iter()
                .filter(|comment| comment.file == file.path)
                .map(|comment| {
                    json!({
                        "span": at(comment.span),
                        "text": comment.text,
                        "attached_to": comment.attached_to,
                    })
                })
                .collect();
            let extents: Vec<Value> = fragment
                .symbols
                .iter()
                .filter(|symbol| symbol.file == file.path)
                .map(|symbol| {
                    let extent = fragment
                        .places
                        .iter()
                        .find(|place| place.symbol == symbol.id)
                        .and_then(|place| place.extent);
                    json!([symbol.id, extent.map(at)])
                })
                .collect();
            found.insert(
                file.path.to_string_lossy().into_owned(),
                json!({ "comments": comments, "extents": extents }),
            );
        }
    }
    json!({
        "files": found,
        "notices": indexed.notices,
        "incomplete": indexed.incomplete,
    })
}

fn settled(language: &str, plugin: &Path) {
    let case = case("settled", language);
    golden(&case, &modelled(&case, plugin));
}

#[test]
fn go_comments_keep_their_model() {
    if let Some(plugin) = lighthouse_test_support::lang_go() {
        let case = case("settled", "go");
        let found = modelled(&case, &plugin);
        // Without one, the go command leaves out the file that imports C.
        assert!(
            found["files"]["cgo/c.go"].is_object(),
            "cgo needs a working C compiler (`go env CC`): {found:#}"
        );
        golden(&case, &found);
    }
}

#[test]
fn rust_comments_keep_their_model() {
    settled("rust", &lighthouse_test_support::lang_rust());
}

#[test]
fn typescript_comments_keep_their_model() {
    if let Some(plugin) = lighthouse_test_support::lang_typescript() {
        settled("typescript", &plugin);
    }
}

#[test]
fn python_comments_keep_their_model() {
    if let Some(plugin) = lighthouse_test_support::lang_python() {
        settled("python", &plugin);
    }
}

#[test]
fn comments_of_data_and_prose_keep_their_model() {
    let case = case("settled", "host");
    let found: Map<String, Value> = [
        ("yaml", lighthouse_test_support::lang_yaml()),
        ("toml", lighthouse_test_support::lang_toml()),
        ("markdown", lighthouse_test_support::lang_markdown()),
    ]
    .into_iter()
    .map(|(language, plugin)| (language.to_owned(), modelled(&case, &plugin)))
    .collect();
    golden(&case, &found.into());
}
