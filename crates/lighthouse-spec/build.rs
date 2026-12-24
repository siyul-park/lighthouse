//! Writes the catalogs of the bundled plugins to `OUT_DIR` for `include_dir!`:
//! each YAML document as the JSON it reads as, which a start reads many times
//! faster, and every other file as it is.

use std::{env, fs, path::Path};

use serde::Deserialize;
use serde_json::Value;

fn main() {
    let out = env::var("OUT_DIR").expect("cargo sets OUT_DIR");
    let written = Path::new(&out).join("rules");
    // What an earlier build wrote of a file that is gone goes with it.
    if written.exists() {
        fs::remove_dir_all(&written).expect("the earlier catalog is removed");
    }
    for plugin in ["core", "design", "testing"] {
        let source = format!("../../plugins/{plugin}/rules");
        println!("cargo:rerun-if-changed={source}");
        write(Path::new(&source), &written.join(plugin), false);
    }
}

/// Writes the directory `from` to `to`; nothing under `testdata` is a document.
fn write(from: &Path, to: &Path, testdata: bool) {
    fs::create_dir_all(to).expect("a directory for the catalog");
    for entry in fs::read_dir(from).expect("a catalog directory") {
        let entry = entry.expect("a catalog entry");
        let (path, name) = (entry.path(), entry.file_name());
        if path.is_dir() {
            write(&path, &to.join(&name), testdata || name == "testdata");
            continue;
        }
        let document = !testdata && path.extension().is_some_and(|e| e == "yaml");
        let written = if document {
            fs::write(to.join(name), json(&path))
        } else {
            fs::copy(&path, to.join(name)).map(|_| ())
        };
        written.expect("the catalog file is written");
    }
}

/// The documents of the YAML file at `path` as one JSON list.
fn json(path: &Path) -> String {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let documents: Result<Vec<Value>, _> = serde_norway::Deserializer::from_str(&text)
        .map(Value::deserialize)
        .collect();
    let mut documents = documents.unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    documents.retain(|document| !document.is_null());
    serde_json::to_string(&documents).expect("a JSON value serializes")
}
