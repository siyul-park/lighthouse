use lighthouse_model::{Diagnostic, Params, RunScope};
use lighthouse_plugin::{
    Context, Error, Indexed, LanguageManifest, LanguageProvider, Plugin, PluginManifest, Registry,
    Rule, RuleManifest, Unit, Workspace, params,
};

struct Named(RuleManifest);

impl Rule for Named {
    fn manifest(&self) -> &RuleManifest {
        &self.0
    }
    fn validate(&self, _: &Params) -> Result<(), Error> {
        Ok(())
    }
    fn check(&self, _: &Context, _: &Params) -> Result<Vec<Diagnostic>, Error> {
        Ok(Vec::new())
    }
}

fn manifest(id: &str) -> RuleManifest {
    RuleManifest {
        id: id.to_owned(),
        uid: None,
        severity: lighthouse_model::Severity::Warn,
        scope: RunScope::File,
        description: String::new(),
        docs: String::new(),
        capabilities: Vec::new(),
        applicability: lighthouse_model::ucm::Applicability::default(),
        revision: None,
        tools: Vec::new(),
    }
}

struct Rules {
    manifest: PluginManifest,
    ids: &'static [&'static str],
}

impl Rules {
    fn new(plugin: &str, ids: &'static [&'static str]) -> Self {
        Self {
            manifest: PluginManifest {
                id: plugin.to_owned(),
                version: "0".to_owned(),
            },
            ids,
        }
    }
}

impl Plugin for Rules {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }
    fn rules(&self) -> Vec<Box<dyn Rule>> {
        self.ids
            .iter()
            .map(|id| Box::new(Named(manifest(id))) as Box<dyn Rule>)
            .collect()
    }
}

#[test]
fn registry_register() {
    let mut registry = Registry::default();
    assert!(matches!(
        registry.register(&Rules::new("t", &["other/a"])),
        Err(Error::Prefix { .. })
    ));
    assert!(matches!(
        registry.register(&Rules::new("t", &["t/a", "t/a"])),
        Err(Error::Duplicate(_))
    ));
    assert!(!registry.has_plugin("t"));

    registry.register(&Rules::new("t", &["t/a"])).unwrap();
    assert!(matches!(
        registry.register(&Rules::new("t", &["t/b"])),
        Err(Error::Duplicate(_))
    ));
}

#[test]
fn registry_manifests_carry_the_version_of_each_plugin_in_registration_order() {
    let mut registry = Registry::default();
    registry.register(&Rules::new("b", &[])).unwrap();
    registry.register(&Rules::new("a", &[])).unwrap();
    let listed: Vec<_> = registry
        .manifests()
        .iter()
        .map(|m| (m.id.as_str(), m.version.as_str()))
        .collect();
    assert_eq!(listed, [("b", "0"), ("a", "0")]);
}

struct Lang(LanguageManifest);

impl LanguageProvider for Lang {
    fn manifest(&self) -> &LanguageManifest {
        &self.0
    }
    fn index(&self, _: &Workspace, _: &[Unit], _: &[String]) -> Result<Indexed, Error> {
        Ok(Indexed::default())
    }
}

struct Langs(PluginManifest, &'static [(&'static str, bool, i32)]);

impl Langs {
    fn new(plugin: &str, languages: &'static [(&'static str, bool, i32)]) -> Self {
        let manifest = PluginManifest {
            id: plugin.to_owned(),
            version: "0".to_owned(),
        };
        Self(manifest, languages)
    }
}

impl Plugin for Langs {
    fn manifest(&self) -> &PluginManifest {
        &self.0
    }
    fn languages(&self) -> Vec<Box<dyn LanguageProvider>> {
        self.1
            .iter()
            .map(|&(id, fallback, priority)| {
                Box::new(Lang(LanguageManifest {
                    fallback,
                    priority,
                    ..LanguageManifest::new(id, Vec::new())
                })) as Box<dyn LanguageProvider>
            })
            .collect()
    }
}

#[test]
fn fallback_providers_come_after_regular_ones_whatever_the_registration_order() {
    let mut registry = Registry::default();
    registry
        .register(&Langs::new("a", &[("text", true, 0)]))
        .unwrap();
    registry
        .register(&Langs::new("b", &[("go", false, 0), ("py", false, 0)]))
        .unwrap();
    let ids: Vec<_> = registry
        .languages()
        .iter()
        .map(|l| l.provider.manifest().id.clone())
        .collect();
    assert_eq!(ids, ["go", "py", "text"]);
}

#[test]
fn higher_priority_providers_come_first_and_ties_keep_registration_order() {
    let mut registry = Registry::default();
    registry
        .register(&Langs::new("a", &[("low", false, 0), ("tie", false, 5)]))
        .unwrap();
    registry
        .register(&Langs::new("b", &[("high", false, 9), ("tie2", false, 5)]))
        .unwrap();
    let ids: Vec<_> = registry
        .languages()
        .iter()
        .map(|l| l.provider.manifest().id.clone())
        .collect();
    assert_eq!(ids, ["high", "tie", "tie2", "low"]);
}

#[test]
fn params_deserializes_rule_params_and_names_the_rule_on_failure() {
    #[derive(serde::Deserialize, Debug)]
    #[serde(deny_unknown_fields)]
    struct Max {
        max: u64,
    }
    let ok: Max = params("p/a", &serde_json::from_str(r#"{"max": 3}"#).unwrap()).unwrap();
    assert_eq!(ok.max, 3);

    let err = params::<Max>("p/a", &serde_json::from_str(r#"{"nope": 1}"#).unwrap()).unwrap_err();
    assert!(matches!(&err, Error::Params { rule, .. } if rule == "p/a"));
}

#[test]
fn rule_manifest_fingerprints_are_seeded_by_the_uid_so_a_rename_moves_none() {
    let mut meta = manifest("design/new");
    let by_name = meta.fingerprint("pkg::f#function", "snippet");
    assert_eq!(
        by_name,
        lighthouse_model::Fingerprint::new("design/new", "pkg::f#function", "snippet"),
        "a rule without a uid is seeded by its id"
    );

    meta.uid = Some("5d6b1c1e-2b0e-4a43-9a3e-0f1b6f5d2a11".to_owned());
    let current = meta.fingerprint("pkg::f#function", "snippet");
    assert_ne!(current, by_name);
    let renamed = lighthouse_plugin::RuleManifest {
        id: "design/newer".to_owned(),
        ..meta
    };
    assert_eq!(
        renamed.fingerprint("pkg::f#function", "snippet"),
        current,
        "a rename moves no fingerprint"
    );
}

struct Aliased(
    PluginManifest,
    &'static [(&'static str, &'static [&'static str])],
);

impl Plugin for Aliased {
    fn manifest(&self) -> &PluginManifest {
        &self.0
    }
    fn languages(&self) -> Vec<Box<dyn LanguageProvider>> {
        self.1
            .iter()
            .map(|&(id, aliases)| {
                Box::new(Lang(LanguageManifest {
                    aliases: aliases.iter().map(|a| (*a).to_owned()).collect(),
                    ..LanguageManifest::new(id, Vec::new())
                })) as Box<dyn LanguageProvider>
            })
            .collect()
    }
}

fn aliased(plugin: &str, languages: &'static [(&'static str, &'static [&'static str])]) -> Aliased {
    let manifest = PluginManifest {
        id: plugin.to_owned(),
        version: "0".to_owned(),
    };
    Aliased(manifest, languages)
}

#[test]
fn a_language_is_found_by_any_alias_in_any_case_and_an_unknown_name_by_none() {
    let mut registry = Registry::default();
    registry
        .register(&aliased(
            "a",
            &[("go", &["go", "golang"]), ("rust", &["rs"])],
        ))
        .unwrap();

    assert_eq!(registry.language_named("golang"), Some("go"));
    assert_eq!(registry.language_named("GoLang"), Some("go"));
    assert_eq!(registry.language_named("RS"), Some("rust"));
    assert_eq!(registry.language_named("cobol"), None);
}

#[test]
fn an_alias_two_languages_share_is_a_load_error() {
    let mut registry = Registry::default();
    registry
        .register(&aliased("a", &[("go", &["golang"])]))
        .unwrap();

    let err = registry
        .register(&aliased("b", &[("other", &["GOLANG"])]))
        .unwrap_err();

    assert!(
        matches!(&err, Error::Alias { alias, .. } if alias == "golang"),
        "{err}"
    );
}

struct Ignoring(PluginManifest, &'static [&'static str]);

impl Plugin for Ignoring {
    fn manifest(&self) -> &PluginManifest {
        &self.0
    }
    fn ignores(&self) -> Vec<String> {
        self.1.iter().map(|p| (*p).to_owned()).collect()
    }
}

#[test]
fn ignores_are_those_of_each_registered_plugin_in_registration_order() {
    let manifest = |id: &str| PluginManifest {
        id: id.to_owned(),
        version: "0".to_owned(),
    };
    let mut registry = Registry::default();
    registry
        .register(&Ignoring(manifest("b"), &["target/", "!keep/"]))
        .unwrap();
    registry
        .register(&Ignoring(manifest("a"), &["vendor/"]))
        .unwrap();

    let ignores: Vec<_> = registry.ignores().collect();

    assert_eq!(
        ignores,
        [
            ("b", ["target/".to_owned(), "!keep/".to_owned()].as_slice()),
            ("a", ["vendor/".to_owned()].as_slice())
        ]
    );
}

#[test]
fn generated_is_that_of_each_registered_plugin() {
    struct Marking(PluginManifest);
    impl Plugin for Marking {
        fn manifest(&self) -> &PluginManifest {
            &self.0
        }
        fn generated(&self) -> lighthouse_model::GeneratedSpec {
            lighthouse_model::GeneratedSpec {
                files: vec!["*.gen.go".to_owned()],
                markers: vec!["@generated".to_owned()],
            }
        }
    }
    let mut registry = Registry::default();
    registry
        .register(&Marking(PluginManifest {
            id: "m".to_owned(),
            version: "0".to_owned(),
        }))
        .unwrap();

    let found: Vec<_> = registry.generated().collect();

    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, "m");
    assert_eq!(found[0].1.markers, ["@generated"]);
    assert_eq!(found[0].1.files, ["*.gen.go"]);
}
