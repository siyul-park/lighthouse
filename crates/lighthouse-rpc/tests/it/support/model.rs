//! What the tests of the model share: a case is a directory
//! `tests/conformance/<group>/<language>` with a `project` in it and the golden
//! of what the host makes of that project. Regenerate with `UPDATE_GOLDEN=1`
//! and read the diff.

use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    time::Duration,
};

use lighthouse_plugin::{Indexed, LanguageProvider, Plugin, Source, Unit, Workspace};
use lighthouse_rpc::RpcPlugin;
use serde_json::Value;

/// The directory of the case of `language` in `group`.
pub fn case(group: &str, language: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/conformance")
        .join(group)
        .join(language)
}

/// The language of the plugin in `plugin`, through the adapter.
pub fn connect(plugin: &Path, root: &Path) -> Box<dyn LanguageProvider> {
    let found = lighthouse_rpc::load(plugin).unwrap();
    RpcPlugin::connect(&found, root, Duration::from_secs(120), &Default::default())
        .unwrap()
        .languages()
        .remove(0)
}

/// `sources` indexed as the one unit `id` of a project that holds `files`.
pub fn index(
    provider: &dyn LanguageProvider,
    workspace: &Workspace,
    id: &str,
    sources: &[Source<'_>],
    files: &[String],
) -> Indexed {
    let imports = BTreeMap::new();
    let unit = Unit {
        id,
        key: "",
        files: sources,
        imports: &imports,
    };
    provider.index(workspace, &[unit], files).unwrap()
}

/// The files under `root` the provider claims, sorted.
pub fn claimed(root: &Path, provider: &dyn LanguageProvider) -> Vec<String> {
    let globs = lighthouse_spec::glob_set(&provider.manifest().globs).unwrap();
    let mut found = Vec::new();
    let mut directories = vec![root.to_owned()];
    while let Some(directory) = directories.pop() {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                directories.push(path);
                continue;
            }
            let rel = path.strip_prefix(root).unwrap();
            if globs.is_match(rel) {
                found.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    found.sort();
    found
}

/// Holds `found` to the golden of `case`, which names no directory of this
/// machine.
pub fn golden(case: &Path, found: &Value) {
    let path = case.join("expected.json");
    let mut text = serde_json::to_string_pretty(found).unwrap();
    text.push('\n');
    let root = case.canonicalize().unwrap();
    assert!(
        !text.contains(&*root.to_string_lossy()),
        "the model names the directory of the case: {text}"
    );
    if env::var_os("UPDATE_GOLDEN").is_some() {
        fs::write(&path, text).unwrap();
    } else {
        assert!(
            fs::read_to_string(&path).ok() == Some(text),
            "stale golden {} (UPDATE_GOLDEN=1 to regenerate)",
            path.display()
        );
    }
}
