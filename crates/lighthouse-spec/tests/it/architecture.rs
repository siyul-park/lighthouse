//! Only the modules that build or deserialize a block, and the ones that
//! execute it, match on the kind of a check or a fix: everything else asks the
//! block ([`lighthouse_spec::CheckBlock`], [`lighthouse_spec::FixBlock`]).

use std::{fs, path::Path};

/// The source files of `crates/*/src` that may name a kind, and why.
const ALLOWED: [(&str, &str); 5] = [
    (
        "lighthouse-spec/src/block.rs",
        "the one match of each enum onto its block",
    ),
    (
        "lighthouse-spec/src/check.rs",
        "the kinds, and how a check is read",
    ),
    (
        "lighthouse-spec/src/fix.rs",
        "the kinds, and how a fix is read",
    ),
    (
        "lighthouse-checks/src/command/arms.rs",
        "execution: the command blocks of a rule are run",
    ),
    (
        "lighthouse-checks/src/fix/mod.rs",
        "execution: the CEL fix is compiled into a fixer",
    ),
];

fn sources(dir: &Path, found: &mut Vec<std::path::PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            found.push(path);
        }
    }
}

#[test]
fn only_the_allowed_modules_match_on_the_kind_of_a_block() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for member in fs::read_dir(&crates).unwrap() {
        let src = member.unwrap().path().join("src");
        if src.is_dir() {
            sources(&src, &mut files);
        }
    }
    let mut strays = Vec::new();
    for file in files {
        let text = fs::read_to_string(&file).unwrap();
        let relative = file
            .strip_prefix(&crates)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let names_a_kind = text.contains("CheckKind::") || text.contains("FixKind::");
        if names_a_kind && !ALLOWED.iter().any(|(allowed, _)| *allowed == relative) {
            strays.push(relative);
        }
    }
    assert!(
        strays.is_empty(),
        "these modules match on the kind of a block; ask `kind.block()` instead: {strays:?}"
    );
}
