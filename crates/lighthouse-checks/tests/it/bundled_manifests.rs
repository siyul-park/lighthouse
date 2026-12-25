//! The manifests of the bundled plugins agree with the code that registers
//! them, and the bundled ids are the ones a project never lists.

use std::path::Path;

fn manifest_of(id: &str) -> lighthouse_rpc::Found {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../plugins")
        .join(id);
    lighthouse_rpc::load(&dir).unwrap_or_else(|e| panic!("{id}: {e}"))
}

#[test]
fn every_bundled_manifest_matches_its_registration() {
    let registry = lighthouse_test_support::registry();
    for id in ["lang-cel", "core", "design", "testing"] {
        let found = manifest_of(id);
        let registered = registry
            .manifests()
            .iter()
            .find(|m| m.id == id)
            .unwrap_or_else(|| panic!("`{id}` is not registered"));
        assert_eq!(found.id(), registered.id, "{id}");
        assert_eq!(found.resource.spec.version, registered.version, "{id}");
        assert!(found.resource.spec.runtime.is_none(), "{id} has no process");
    }
}

#[test]
fn a_bundled_plugin_names_a_catalog_exactly_when_it_provides_packs() {
    for (id, catalog) in [
        ("lang-cel", false),
        ("core", true),
        ("design", true),
        ("testing", true),
    ] {
        let found = manifest_of(id);
        assert_eq!(found.catalog_dir().is_some(), catalog, "{id}");
        if let Some(dir) = found.catalog_dir() {
            assert!(dir.join(id).join("pack.yaml").is_file(), "{id}");
        }
    }
}

#[test]
fn the_bundled_ids_are_the_library_and_the_packs() {
    let ids = lighthouse_checks::ids(
        &lighthouse_test_support::composition(),
        &lighthouse_test_support::libraries(),
    )
    .unwrap();

    assert_eq!(ids, ["lang-cel", "core", "design", "testing"]);
}

#[test]
fn the_registry_of_a_catalog_has_a_plugin_for_each_of_its_packs() {
    let registry = lighthouse_test_support::full_registry();

    for pack in lighthouse_test_support::full().packs() {
        assert!(registry.has_plugin(&pack.id), "{}", pack.id);
    }
    assert!(!lighthouse_test_support::registry().has_plugin("go"));
}

#[test]
fn checks_all() {
    let comp = lighthouse_test_support::composition();

    let made = lighthouse_checks::Checks::all(
        &comp,
        ["core", "design"],
        lighthouse_test_support::bundled(),
    )
    .unwrap();

    let ids: Vec<String> = made
        .into_iter()
        .map(|checks| {
            lighthouse_plugin::Plugin::manifest(&checks.unwrap())
                .id
                .clone()
        })
        .collect();
    assert_eq!(ids, ["core", "design"]);
}

/// A pool of a few workers: one that makes the bundled catalog on demand
/// while the others wait for it can steal a pack that asks for it too. A wait
/// for itself never ends, so the limit is far above what a loaded machine needs.
#[test]
fn a_registry_of_a_merged_catalog_over_a_fresh_composition_does_not_wait_for_itself() {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(4)
        .build()
        .unwrap();
    let (done, built) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let built = pool.install(|| {
            (0..25).all(|_| {
                let comp =
                    lighthouse_checks::compose(&lighthouse_test_support::libraries()).unwrap();
                lighthouse_checks::registry_of(
                    &comp,
                    lighthouse_test_support::full(),
                    lighthouse_test_support::libraries(),
                )
                .is_ok()
            })
        });
        let _ = done.send(built);
    });

    let result = built.recv_timeout(std::time::Duration::from_secs(600));

    assert_eq!(result, Ok(true), "the registry was not built in time");
}

#[test]
fn natives_of_a_plugin_join_a_composition_once_and_two_schemas_are_refused() {
    let comp = lighthouse_test_support::composition();
    let go = manifest_of("lang-go");
    let natives = go.resource.spec.natives("lang-go").unwrap();

    let same = comp.with_natives(natives.clone()).unwrap();
    assert_eq!(same.cel().natives().len(), comp.cel().natives().len());

    let mut other = natives[0].clone();
    other.schema = serde_json::json!({"type": "null"});
    other.by = lighthouse_spec::Observer::Provider("lang-other".to_owned());
    let error = comp.with_natives(vec![other]).err().unwrap();
    assert!(
        error.contains("lang-go") && error.contains("lang-other"),
        "{error}"
    );
}

#[test]
fn the_order_rules_are_those_whose_fix_moves_declarations() {
    let cel = lighthouse_test_support::cel();
    let mut ordering: Vec<_> = lighthouse_test_support::full()
        .rules()
        .filter(|rule| rule.orders(&cel))
        .map(|rule| rule.id().to_owned())
        .collect();
    ordering.sort_unstable();

    assert_eq!(
        ordering,
        [
            "design/declaration-groups",
            "design/top-down-order",
            "design/vertical-distance",
            "testing/file-layout",
        ]
    );
}
