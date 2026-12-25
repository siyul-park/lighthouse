//! The skill digest comes from the catalog, never from a started plugin: every
//! rule the engine's registry enables must already be in it.

use crate::support::write;
use lighthouse_engine::active;
use lighthouse_session::{Session, environment::User, skill_for};

#[test]
fn skill_for_lists_every_rule_the_engines_registry_enables() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join(".home");
    lighthouse_test_support::installed(&home, &lighthouse_test_support::lang_rust());
    write(
        &dir,
        "lighthouse.toml",
        lighthouse_test_support::project(
            "plugins = [\"lang-rust\"]\nextends = [\"core/recommended\", \"design/recommended\", \"testing/recommended\"]\n",
        ),
    );
    let user = User {
        plugins: Some(home.join("lighthouse/plugins")),
        ..User::default()
    };
    let session = Session::find_in(dir.path(), &user).unwrap().unwrap();

    // The registry the engine runs with has the language plugin started.
    let (registry, started) = session.start_plugins(&Default::default()).unwrap();
    assert!(started.registered.incomplete.is_empty());
    assert!(
        registry
            .languages()
            .iter()
            .any(|l| l.provider.manifest().id == "rust")
    );
    let catalog = &session.catalog;
    let enabled = active(&session.config, catalog.projects()).unwrap();
    assert!(!enabled.is_empty());

    let skill = skill_for(&session).unwrap();
    for id in &enabled {
        assert!(catalog.rule(id).is_some(), "{id} has no rule");
        assert!(
            skill.contains(&format!("`{id}`")),
            "{id} missing from the skill"
        );
    }
}
