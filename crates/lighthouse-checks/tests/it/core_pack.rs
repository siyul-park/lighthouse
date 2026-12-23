use std::{collections::BTreeMap, path::Path, sync::Arc};

use lighthouse_model::RunScope;
use lighthouse_model::{
    Options, Severity,
    ucm::{File, Fragment, Project},
};
use lighthouse_plugin::{Analyses, Context, Error, Text, Workspace};
use lighthouse_spec::{Config, Rules};
use serde_json::json;

fn options(max: u64) -> Options {
    serde_json::from_value(json!({ "max": max })).unwrap()
}

/// The rules of the standard project `name`, as a configuration that extends
/// it resolves them.
fn preset(name: &str) -> Arc<Rules> {
    Config::parse_inline(&format!("extends = [\"{name}\"]"))
        .unwrap()
        .resolve(
            Path::new(""),
            "",
            lighthouse_test_support::bundled().projects(),
        )
        .unwrap()
}

fn file() -> File {
    File {
        path: "dir/a.txt".into(),
        lang: "text".to_owned(),
        generated: false,
        test: false,
        attributes: Default::default(),
        ..Default::default()
    }
}

fn run_rule(text: &str, options: &Options) -> Result<Vec<lighthouse_model::Diagnostic>, Error> {
    let registry = lighthouse_test_support::registry();
    let file = file();
    let ws = Workspace::new(".");
    let project = Project::merge([Fragment::default()]);
    let natives = Analyses::new();
    let given = Text::given(text);
    let ctx = Context {
        workspace: &ws,
        model: &project,
        file: Some((&file, &given)),
        analyses: &natives,
        directives: &lighthouse_plugin::Directives::default(),
        notices: &lighthouse_plugin::Notices::default(),
        applies: lighthouse_model::ucm::Applicability::default(),
        models: &lighthouse_plugin::NoModels,
        batch: &Default::default(),
        documents: &lighthouse_plugin::NO_DOCUMENTS,
        queries: &lighthouse_plugin::NoQueries,
        deadline: lighthouse_plugin::DEFAULT_ATTRIBUTE_DEADLINE,
    };
    registry
        .rule("core/max-lines")
        .unwrap()
        .check(&ctx, options)
}

#[test]
fn registry_is_valid_and_exposes_core() {
    let registry = lighthouse_test_support::registry();
    registry.validate().unwrap();
    assert!(registry.has_plugin("core"));
    let meta = registry.rule("core/max-lines").unwrap().manifest();
    assert_eq!(meta.scope, RunScope::File);
    assert!(
        meta.analyzers.is_empty(),
        "the lines of a file are read from its text"
    );
}

#[test]
fn a_rule_exists_for_a_rule_a_program_checks() {
    let registry = lighthouse_test_support::registry();
    let meta = registry.rule("core/max-lines").unwrap().manifest();
    assert_eq!(meta.id, "core/max-lines");
    assert_eq!(meta.severity, Severity::Info);
    assert_eq!(meta.scope, RunScope::File);
    for annotation in ["core/allow-reason", "core/no-unused-allow"] {
        assert!(registry.rule(annotation).is_some(), "{annotation}");
    }
}

#[test]
fn recommended_preset_derives_levels_from_rule_meta() {
    let registry = lighthouse_test_support::registry();
    let preset = preset("core/recommended");
    let want: BTreeMap<_, _> = registry
        .rules()
        .filter(|r| lighthouse_plugin::plugin_of(&r.manifest().id) == "core")
        .map(|r| (r.manifest().id.clone(), Some(r.manifest().severity)))
        .collect();
    let got: BTreeMap<_, _> = preset.iter().map(|(id, c)| (id.clone(), c.level)).collect();
    assert_eq!(got, want);
    assert_eq!(want["core/max-lines"], Some(Severity::Info));
}

#[test]
fn the_standard_projects_hold_exactly_the_rules_the_registry_has() {
    let registry = lighthouse_test_support::registry();
    let catalog = lighthouse_test_support::bundled();
    let projects = catalog.projects();
    for pack in catalog.packs() {
        let ours: Vec<String> = registry
            .rules()
            .filter(|r| lighthouse_plugin::plugin_of(&r.manifest().id) == pack.id)
            .map(|r| r.manifest().id.clone())
            // A model check a project may enable is a rule the presets leave out.
            .filter(|id| catalog.rule(id).is_some_and(|d| d.automated()))
            .collect();
        let strict = format!("{}/strict", pack.id);
        let widest = if projects.get(&strict).is_some() {
            strict
        } else {
            format!("{}/recommended", pack.id)
        };
        let held: Vec<String> = preset(&widest).keys().cloned().collect();
        assert_eq!(held, ours, "{}", pack.id);
    }
}

#[test]
fn rule_reports_lines_beyond_the_limit() {
    let found = run_rule("a\nb\nc\n", &options(2)).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].span.start.line, 3);
    assert_eq!(
        found[0].evidence,
        json!({ "kind": "lines", "lines": 3, "max": 2 })
    );
    assert!(run_rule("a\nb\n", &options(2)).unwrap().is_empty());
}

#[test]
fn rule_validates_options() {
    let registry = lighthouse_test_support::registry();
    let rule = registry.rule("core/max-lines").unwrap();
    rule.validate(&Options::new()).unwrap();
    rule.validate(&options(5)).unwrap();
    let bad: Options = serde_json::from_value(json!({ "mx": 5 })).unwrap();
    assert!(matches!(rule.validate(&bad), Err(Error::Options { .. })));
}

#[test]
fn registered_rules_are_exactly_the_automated_catalog_rules() {
    use lighthouse_spec::CheckKind;

    let registry = lighthouse_test_support::registry();
    let catalog = lighthouse_test_support::bundled();
    let registered: std::collections::BTreeSet<_> =
        registry.rules().map(|r| r.manifest().id.clone()).collect();
    for id in &registered {
        let rule = catalog
            .rule(id)
            .unwrap_or_else(|| panic!("{id} has no rule"));
        match rule.primary_check().map(|c| &c.kind) {
            Some(CheckKind::Cel(_) | CheckKind::Command(_) | CheckKind::Model(_)) => {}
            other => panic!("{id} is registered but its rule's check is {other:?}"),
        }
    }
    let checked: std::collections::BTreeSet<_> = catalog
        .rules()
        .filter(|d| d.automated())
        .map(|d| d.id().to_owned())
        .collect();
    // Every automated rule has a rule; the others are model checks a
    // project may enable, which the presets leave off.
    assert!(checked.is_subset(&registered));
    for extra in registered.difference(&checked) {
        let rule = catalog.rule(extra).expect("a rule");
        assert!(matches!(
            rule.primary_check().map(|c| &c.kind),
            Some(CheckKind::Model(_))
        ));
    }
}

#[test]
fn every_fix_names_a_registered_fixer_and_the_registry_holds_no_other() {
    use lighthouse_spec::FixKind;

    let registry = lighthouse_test_support::registry();
    let catalog = lighthouse_test_support::bundled();
    let mut fixable = std::collections::BTreeSet::new();
    for rule in catalog.rules() {
        let Some(fix) = rule.primary_fix() else {
            continue;
        };
        // A command fix is run by the fix run itself, which registers no fixer.
        if !matches!(fix.kind, FixKind::Cel(_)) {
            continue;
        }
        let id = &rule.id().to_owned();
        fixable.insert(id.clone());
        assert!(registry.rule(id).is_some(), "{id} has a fix but no rule");
        let fixer = registry
            .fixer(id)
            .unwrap_or_else(|| panic!("{id} has a fix but no registered fixer"));
        assert_eq!(&fixer.manifest().id, id);
        let mut needs = Vec::new();
        for fix in rule.fixes() {
            for capability in fix
                .requirements(Some(&lighthouse_test_support::cel()))
                .capabilities()
            {
                if !needs.contains(&capability) {
                    needs.push(capability);
                }
            }
        }
        assert_eq!(fixer.manifest().requires, needs, "{id}");
    }
    let registered: std::collections::BTreeSet<_> =
        registry.fixers().map(|f| f.manifest().id.clone()).collect();
    assert_eq!(registered, fixable);
    assert!(!fixable.is_empty());
}

#[test]
fn the_bundled_fixes_say_what_each_rule_needs_to_be_fixed() {
    let catalog = lighthouse_test_support::bundled();
    let safety = |id: &str| {
        catalog
            .rule(id)
            .and_then(|d| d.fix.as_ref())
            .map(|f| f.safety.to_string())
    };
    for id in ["design/declaration-groups", "testing/file-layout"] {
        assert_eq!(safety(id).as_deref(), Some("safe"), "{id}");
    }
    for id in [
        "design/vertical-distance",
        "design/no-noise-comment",
        "core/no-unused-allow",
    ] {
        assert_eq!(safety(id).as_deref(), Some("unsafe"), "{id}");
    }
}

#[test]
fn default_limit_comes_from_the_catalog() {
    let text = "x\n".repeat(1001);
    assert_eq!(run_rule(&text, &Options::new()).unwrap().len(), 1);
    assert!(
        run_rule(&"x\n".repeat(1000), &Options::new())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn bundled_plugins_provide_cel_and_fallback_text_languages() {
    let registry = lighthouse_test_support::registry();
    let plugins: Vec<_> = registry.manifests().iter().map(|p| p.id.as_str()).collect();
    assert_eq!(
        plugins,
        ["lang-cel", "core", "metrics", "design", "testing"]
    );
    let full = lighthouse_test_support::full_registry();
    let plugins: Vec<_> = full.manifests().iter().map(|p| p.id.as_str()).collect();
    assert_eq!(
        plugins,
        [
            "lang-cel", "core", "metrics", "design", "go", "markdown", "rust", "testing"
        ]
    );
    let languages: Vec<_> = registry
        .languages()
        .iter()
        .map(|l| l.provider.manifest().id.clone())
        .collect();
    assert_eq!(languages, ["cel", "text"]);
    let design: Vec<_> = registry
        .rules()
        .filter(|r| lighthouse_plugin::plugin_of(&r.manifest().id) == "design")
        .map(|r| r.manifest().id.clone())
        .collect();
    assert_eq!(
        design,
        [
            "design/abbreviations",
            "design/abstraction-level",
            "design/complexity",
            "design/consistent-terms",
            "design/constructor-validation",
            "design/consumer-interfaces",
            "design/context-first",
            "design/coupling",
            "design/declaration-blocks",
            "design/declaration-groups",
            "design/encapsulated-platform",
            "design/encapsulated-state",
            "design/error-categories",
            "design/error-identity",
            "design/error-translation",
            "design/exported-doc",
            "design/feature-envy",
            "design/file-placement",
            "design/general-extraction",
            "design/layers",
            "design/max-name-words",
            "design/module-layout",
            "design/module-placement",
            "design/narrow-inputs",
            "design/no-caller-dependency",
            "design/no-conjoined-modules",
            "design/no-detached-comment",
            "design/no-duplication",
            "design/no-generated-edits",
            "design/no-hybrid-type",
            "design/no-mutable-globals",
            "design/no-noise-comment",
            "design/no-panic",
            "design/no-private-types",
            "design/no-reassigned-globals",
            "design/no-redundant-qualifier",
            "design/no-redundant-symbol",
            "design/no-single-line-bodies",
            "design/no-speculative-generality",
            "design/no-state-in-errors",
            "design/no-stored-context",
            "design/no-todo",
            "design/no-type-encoding",
            "design/no-unused-symbol",
            "design/optional-options",
            "design/owner-file",
            "design/plural-collections",
            "design/predicate-names",
            "design/prefer-method",
            "design/prefer-reuse",
            "design/reserved-verbs",
            "design/resource-owner",
            "design/scoped-borrows",
            "design/short-names",
            "design/signature-size",
            "design/single-responsibility",
            "design/state-owner",
            "design/stateless-layout",
            "design/task-shutdown",
            "design/top-down-order",
            "design/vertical-distance",
        ]
    );
    let design: Vec<_> = design
        .into_iter()
        .filter(|id| {
            lighthouse_test_support::bundled()
                .rule(id)
                .is_some_and(|d| d.automated())
        })
        .collect();
    let recommended = preset("design/recommended");
    assert_eq!(recommended.len(), design.len());
    assert!(recommended.contains_key("design/layers"));
    assert!(
        recommended["design/no-redundant-qualifier"]
            .params
            .is_empty()
    );
    assert_eq!(
        preset("design/strict")["design/no-redundant-qualifier"].params["members"],
        json!(["field", "method", "variant"])
    );
    assert!(preset("core/recommended")["core/max-len"].params.is_empty());
    assert_eq!(
        preset("core/strict")["core/max-len"].params["enabled"],
        json!(true)
    );
    let testing = preset("testing/recommended");
    assert_eq!(testing.len(), 11);
    assert_eq!(
        testing["testing/no-missing-owner"].level,
        Some(Severity::Warn)
    );
    assert_eq!(
        testing["testing/no-duplicate-owner"].level,
        Some(Severity::Error)
    );
}

#[test]
fn core_names_the_files_of_the_version_managers_that_serve_any_language() {
    assert_eq!(
        lighthouse_checks::core_version_files(),
        [".tool-versions", "mise.toml", ".mise.toml"]
    );
}

#[test]
fn the_directive_rules_need_a_language_that_declares_its_comments() {
    let catalog = lighthouse_test_support::bundled();
    let cel = lighthouse_test_support::cel();
    for id in ["core/allow-reason", "core/no-unused-allow"] {
        let rule = catalog
            .rule(id)
            .unwrap_or_else(|| panic!("{id} is bundled"));
        let needs = rule.check_requirements(Some("go"), Some(&cel));
        assert!(
            needs
                .capabilities()
                .any(|c| c == lighthouse_model::ucm::Capability::Comments),
            "{id} reads directives, which only a language with comments has"
        );
    }
}
