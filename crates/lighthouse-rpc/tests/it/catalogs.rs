//! The catalog a plugin ships, found from its manifest without starting it.

use std::{fs, path::Path};

use lighthouse_spec::Config;

const WITH_CATALOG: &str = "apiVersion = \"lighthouse/v1alpha1\"\nkind = \"Plugin\"\n[metadata]\nname = \"lang-x\"\n[spec]\nversion = \"1\"\ncatalog = \"rules\"\n[spec.runtime]\ncommand = \"./run\"\n";
const BUNDLED: &str = "apiVersion = \"lighthouse/v1alpha1\"\nkind = \"Plugin\"\n[metadata]\nname = \"core\"\n[spec]\nversion = \"1\"\ncatalog = \"rules\"\n";

fn plugin(root: &Path, dir: &str, manifest: &str, pack: &str) {
    let at = root.join(dir);
    fs::create_dir_all(at.join("rules").join(pack)).unwrap();
    fs::write(at.join("lighthouse-plugin.toml"), manifest).unwrap();
    fs::write(at.join("rules").join(pack).join("pack.yaml"), "").unwrap();
}

#[test]
fn a_manifest_names_its_catalog_and_a_bundled_one_has_no_process() {
    let dir = tempfile::tempdir().unwrap();
    plugin(dir.path(), "lang-x", WITH_CATALOG, "x");
    plugin(dir.path(), "core", BUNDLED, "core");

    let process = lighthouse_rpc::load(&dir.path().join("lang-x")).unwrap();
    let bundled = lighthouse_rpc::load(&dir.path().join("core")).unwrap();

    assert_eq!(process.catalog_dir(), Some(dir.path().join("lang-x/rules")));
    assert!(process.resource.spec.runtime.is_some());
    assert!(bundled.resource.spec.runtime.is_none());
}

#[test]
fn the_listed_plugins_are_found_in_listing_order_from_their_manifests() {
    let dir = tempfile::tempdir().unwrap();
    let search = dir.path().join("installed");
    plugin(&search, "lang-x", WITH_CATALOG, "x");
    plugin(
        &search,
        "unlisted",
        &WITH_CATALOG.replace("lang-x", "z"),
        "z",
    );
    plugin(dir.path(), "own/core", BUNDLED, "core");
    let config = Config::parse_inline(
        "plugins = [{ id = \"core\", path = \"own/core\" }, \"lang-y\", \"lang-x\"]\n",
    )
    .unwrap();

    let found = lighthouse_rpc::listed(&config, dir.path(), std::slice::from_ref(&search))
        .unwrap()
        .found;

    let shown: Vec<_> = found
        .iter()
        .map(|one| (one.id(), one.catalog_dir().unwrap(), one.argv()))
        .collect();
    let run = search.join("lang-x/./run").display().to_string();
    assert_eq!(
        shown,
        [
            ("core", dir.path().join("own/core/rules"), Vec::new()),
            ("lang-x", search.join("lang-x/rules"), vec![run]),
        ],
        "one found nowhere is left out"
    );
}

#[test]
fn the_plugin_of_a_pack_is_the_one_that_holds_it_else_the_plugin_of_the_language() {
    let dir = tempfile::tempdir().unwrap();
    let search = dir.path().join("installed");
    plugin(
        &search,
        "tools",
        &WITH_CATALOG.replace("lang-x", "toolbox"),
        "x",
    );

    let by_catalog = lighthouse_rpc::plugin_of_pack("x", std::slice::from_ref(&search));
    let by_language = lighthouse_rpc::plugin_of_pack("go", std::slice::from_ref(&search));

    assert_eq!(by_catalog, "toolbox");
    assert_eq!(by_language, "lang-go");
}

#[test]
fn found_build_stamp() {
    let dir = tempfile::tempdir().unwrap();
    plugin(dir.path(), "lang-x", WITH_CATALOG, "x");
    let found = lighthouse_rpc::load(&dir.path().join("lang-x")).unwrap();
    let stamp = || found.build_stamp(dir.path(), &[]);
    assert_eq!(stamp(), None, "there is no program yet");

    fs::write(dir.path().join("lang-x/run"), "a").unwrap();
    let first = stamp().unwrap();
    fs::write(dir.path().join("lang-x/run"), "ab").unwrap();

    assert_ne!(stamp().unwrap(), first);
}

#[test]
fn found_build_stamp_covers_the_packages_the_program_loads() {
    let dir = tempfile::tempdir().unwrap();
    plugin(dir.path(), "lang-x", WITH_CATALOG, "x");
    let found = lighthouse_rpc::load(&dir.path().join("lang-x")).unwrap();
    let package = dir.path().join("lang-x/node_modules/dep");
    fs::create_dir_all(&package).unwrap();
    fs::write(dir.path().join("lang-x/run"), "a").unwrap();
    fs::write(package.join("index.js"), "a").unwrap();
    let first = found.build_stamp(dir.path(), &[]).unwrap();

    fs::write(package.join("index.js"), "ab").unwrap();

    assert_ne!(found.build_stamp(dir.path(), &[]).unwrap(), first);
}

#[test]
fn found_manifest_path() {
    let dir = tempfile::tempdir().unwrap();
    plugin(dir.path(), "lang-x", WITH_CATALOG, "x");
    let found = lighthouse_rpc::load(&dir.path().join("lang-x")).unwrap();
    let manifest = dir.path().join("lang-x/lighthouse-plugin.toml");
    assert_eq!(found.manifest_path(), Some(manifest.clone()));

    fs::remove_file(manifest).unwrap();

    assert_eq!(found.manifest_path(), None, "it is gone");
}
