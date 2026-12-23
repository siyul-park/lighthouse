use lighthouse_model::Severity;
use lighthouse_spec::{
    Catalog, Check, CheckKind, ExampleFile, ModelCheck, Provenance, Rule, RuleStatus, SubjectKind,
};
use lighthouse_test_support::catalog::*;
use serde_json::{Map, json};

fn bundled(id: &str) -> &'static Rule {
    lighthouse_test_support::bundled()
        .rule(id)
        .unwrap_or_else(|| panic!("missing {id}"))
}

mod write {
    use lighthouse_model::Metadata;
    use lighthouse_spec::{
        Example, ExampleKind, Expect, LanguageSpec, OptionSchema, OptionType, OptionsSchema,
        RuleSpec, Scope,
    };

    use super::*;

    fn rich() -> Rule {
        let metadata = Metadata {
            name: "p/rich".to_owned(),
            uid: None,
            labels: Default::default(),
            annotations: Default::default(),
        };
        let spec = RuleSpec {
            title: "Rich".into(),
            context: "To be written.".into(),
            scope: Scope::new(SubjectKind::File),
            requirement: "A rich rule MUST round-trip.".into(),
            status: RuleStatus::Accepted,
            supersedes: Vec::new(),
            consequences: Some("More tests.".into()),
            severity: Some(Severity::Warn),
            params: Some(OptionsSchema::new(
                [(
                    "max".to_owned(),
                    OptionSchema::new(OptionType::Integer, json!(3), "Limit."),
                )]
                .into(),
            )),
            languages: [(
                "go".to_owned(),
                LanguageSpec {
                    params: Map::from_iter([("max".to_owned(), json!(4))]),
                    ..LanguageSpec::default()
                },
            )]
            .into(),
            check: Some(
                serde_json::from_value(
                    json!({"type":"cel","select":"file","where":"true","message":"m"}),
                )
                .unwrap(),
            ),
            fix: None,
            provenance: Provenance {
                was_derived_from: vec!["Someone 2001".into()],
            },
            examples: vec![
                Example {
                    name: "bad".into(),
                    language: "go".into(),
                    kind: ExampleKind::Invalid,
                    files: vec![ExampleFile::inline("a.go", "package a\n\nfunc F() {}")],
                    canonical: false,
                    expect: vec![Expect {
                        line: 3,
                        path: None,
                        message: Some("F".into()),
                    }],
                    params: Map::from_iter([("max".to_owned(), json!(1))]),
                    attributes: Default::default(),
                    fixed: Vec::new(),
                    conflicts: Vec::new(),
                },
                Example {
                    name: "good".into(),
                    language: "go".into(),
                    kind: ExampleKind::Valid,
                    files: vec![ExampleFile::inline("a.go", "package a")],
                    canonical: false,
                    expect: Vec::new(),
                    params: Map::new(),
                    attributes: Default::default(),
                    fixed: Vec::new(),
                    conflicts: Vec::new(),
                },
            ],
        };
        Rule::new(metadata, spec)
    }

    #[test]
    fn a_catalog_loads_from_its_directory() {
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in base() {
            let target = dir.path().join(path);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::write(target, text).unwrap();
        }

        let catalog = Catalog::load(dir.path(), &lighthouse_test_support::cel()).unwrap();

        assert_eq!(catalog.rules().count(), 1);
    }

    #[test]
    fn a_rule_text_loads_back_unchanged_and_joins_the_section_order() {
        let rule = rich();
        let mut files = base();
        files.insert(
            "p/pack.yaml".to_owned(),
            pack("p", &[("s", &["a", "rich"])]),
        );
        files.insert("p/s/rich.yaml".to_owned(), Catalog::rule_text(&rule));

        let catalog = Catalog::from_files(files, &lighthouse_test_support::cel()).unwrap();
        assert_eq!(catalog.rule("p/rich"), Some(&rule));
        let ids: Vec<_> = catalog.rules().map(|d| d.id()).collect();
        assert_eq!(ids, ["p/a", "p/rich"]);
        let text = Catalog::rule_text(&rule);
        assert!(
            text.starts_with("# yaml-language-server: $schema="),
            "{text}"
        );
        assert!(
            text.contains("apiVersion: lighthouse/v1alpha1\nkind: Rule\n"),
            "{text}"
        );
    }
}

#[test]
fn rule_version_changes_with_its_definition() {
    let rule = bundled("core/max-lines");
    assert_eq!(rule.version().len(), 16);
    assert_eq!(rule.version(), rule.clone().version());
    let edited = rule.clone().map_spec(|mut spec| {
        spec.requirement.push('!');
        spec
    });
    assert_ne!(edited.version(), rule.version());
}

#[test]
fn catalog_version_changes_with_any_rule() {
    let catalog = lighthouse_test_support::bundled();
    assert_eq!(
        catalog.version(),
        lighthouse_test_support::bundled().version()
    );
    assert_ne!(catalog.version(), Catalog::default().version());
}

#[test]
fn meaning_version_ignores_wording_examples_option_descriptions_and_adr_prose() {
    let rule = bundled("design/complexity");
    let reworded = rule.clone().map_spec(|mut spec| {
        spec.context.push_str(" More prose.");
        spec.examples.clear();
        for property in spec.params.as_mut().unwrap().properties.values_mut() {
            property.description.push_str(" Reworded.");
        }
        spec.requirement = format!("  {}  ", spec.requirement.replace(' ', "  "));
        spec.consequences = Some("Then.".into());
        spec
    });
    assert_eq!(reworded.meaning_version(), rule.meaning_version());
    assert_ne!(reworded.version(), rule.version());
}

#[test]
fn meaning_version_follows_what_the_rule_demands() {
    let rule = bundled("design/complexity");
    let changed = |change: fn(&mut lighthouse_spec::RuleSpec)| {
        rule.clone()
            .map_spec(|mut spec| {
                change(&mut spec);
                spec
            })
            .meaning_version()
    };
    let base = rule.meaning_version();
    assert_ne!(changed(|s| s.requirement.push_str(" Always.")), base);
    assert_ne!(changed(|s| s.severity = Some(Severity::Error)), base);
    assert_ne!(changed(|s| s.scope.subject = SubjectKind::Module), base);
    assert_ne!(
        changed(|s| {
            let property = s
                .params
                .as_mut()
                .unwrap()
                .properties
                .values_mut()
                .next()
                .unwrap();
            property.default = json!(12345);
        }),
        base
    );
    assert_ne!(
        changed(|s| {
            s.languages
                .entry("go".into())
                .or_default()
                .params
                .insert("hubFanIn".into(), json!(77));
        }),
        base
    );
}

#[test]
fn how_a_rule_is_checked_changes_its_check_revision_and_never_its_meaning() {
    let rule = bundled("design/complexity");
    let unchecked = rule.clone().map_spec(|mut spec| {
        spec.check = None;
        spec
    });
    let judged = rule.clone().map_spec(|mut spec| {
        spec.check = Some(Check::new(CheckKind::Model(ModelCheck::default())));
        spec
    });
    assert_eq!(unchecked.meaning_version(), rule.meaning_version());
    assert_eq!(judged.meaning_version(), rule.meaning_version());
    assert_ne!(unchecked.check_revision(None), rule.check_revision(None));
    assert_ne!(judged.check_revision(None), unchecked.check_revision(None));
    assert_ne!(judged.version(), rule.version());
}
