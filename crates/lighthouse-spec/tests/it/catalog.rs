use std::{collections::BTreeMap, path::Path};

use lighthouse_model::{RunScope, Severity};
use lighthouse_spec::{Catalog, Env, ExampleFile, Rule, SubjectKind, authored_severity};
use lighthouse_test_support::catalog::*;
use serde_json::{Map, json};

pub(crate) fn bundled(id: &str) -> &'static Rule {
    lighthouse_test_support::bundled()
        .rule(id)
        .unwrap_or_else(|| panic!("missing {id}"))
}

#[test]
fn bundled_catalog_has_the_packs_of_the_bundled_plugins_and_full_adds_the_languages() {
    let ids: Vec<_> = lighthouse_test_support::bundled()
        .packs()
        .iter()
        .map(|p| &*p.id)
        .collect();
    assert_eq!(ids, ["core", "design", "testing"]);
    let full: Vec<_> = lighthouse_test_support::full()
        .packs()
        .iter()
        .map(|p| &*p.id)
        .collect();
    assert_eq!(
        full,
        ["core", "design", "go", "markdown", "rust", "testing"]
    );
}

#[test]
fn a_rule_is_keyed_by_its_uid_else_by_its_id() {
    let named = bundled("core/max-lines");
    let uid = named.uid().unwrap();

    assert_eq!(named.key(), uid);
    assert!(named.is_key(uid) && named.is_key("core/max-lines"));
    assert!(!named.is_key("core/other"));
    assert_eq!(named.metadata().name, named.id());
    let plain = Catalog::from_files(base(), &lighthouse_test_support::cel()).unwrap();
    assert_eq!(plain.rule("p/a").unwrap().key(), "p/a");
}

#[test]
fn a_finding_asks_for_review_unless_its_rule_authored_an_error_or_a_judgment_stands() {
    for (authored, asks) in [
        (Severity::Error, false),
        (Severity::Warn, true),
        (Severity::Info, true),
    ] {
        assert_eq!(authored.needs_review(false), asks, "{authored}");
        assert!(!authored.needs_review(true), "{authored} judged");
    }
    let warn = bundled("design/error-identity");
    assert!(authored_severity(Severity::Error, Some(warn)).needs_review(false));
    let definitive = bundled("design/declaration-groups");
    assert!(!authored_severity(Severity::Warn, Some(definitive)).needs_review(false));
}

#[test]
fn subject_run_scope() {
    let cases = [
        (SubjectKind::Symbol, RunScope::File),
        (SubjectKind::File, RunScope::File),
        (SubjectKind::Test, RunScope::File),
        (SubjectKind::Module, RunScope::Project),
        (SubjectKind::Reference, RunScope::File),
        (SubjectKind::Project, RunScope::Project),
        (SubjectKind::Rule, RunScope::Project),
    ];
    for (subject, want) in cases {
        assert_eq!(subject.scope(), want, "{subject}");
    }
}

#[test]
fn rule_resolve_params_checks_the_shape_of_lists_and_objects() {
    let rule = bundled("design/layers");
    let params = |ignore| Map::from_iter([("ignore".to_owned(), ignore)]);
    let ok = json!([{ "from": "a", "to": "b", "reason": "moves down" }]);
    assert!(rule.resolve_params(&params(ok), None).is_ok());
    let missing = json!([{ "from": "a", "to": "b" }]);
    let problem = rule
        .resolve_params(&params(missing), None)
        .unwrap_err()
        .to_string();
    assert!(problem.contains("needs `reason`"), "{problem}");
    let wrong = json!([{ "from": "a", "to": 1, "reason": "r" }]);
    assert!(rule.resolve_params(&params(wrong), None).is_err());
    let extra = json!([{ "from": "a", "to": "b", "reason": "r", "why": "x" }]);
    assert!(rule.resolve_params(&params(extra), None).is_err());
    let layers = Map::from_iter([("layers".to_owned(), json!([["a"], "b"]))]);
    assert!(rule.resolve_params(&layers, None).is_err());
}

#[test]
fn shape() {
    let shape: lighthouse_spec::Shape = serde_json::from_value(json!({
        "type": "array",
        "items": { "type": "string" },
    }))
    .unwrap();
    assert_eq!(shape.kind, Some(lighthouse_spec::ParamType::Array));
    assert_eq!(
        shape.items.unwrap().kind,
        Some(lighthouse_spec::ParamType::String)
    );
}

#[test]
fn example_file_text() {
    let files = &bundled("design/error-identity").examples[0].files;
    assert!(files[0].source().is_some());
    assert!(files[0].text().contains("fmt.Errorf"));
    let inline = &bundled("design/no-redundant-symbol").examples[0].files[0];
    assert!(inline.source().is_none());
    assert_eq!(ExampleFile::inline("a.go", "package a").text(), "package a");
}

#[test]
fn checked_rules_carry_runnable_examples() {
    for rule in lighthouse_test_support::bundled()
        .rules()
        .filter(|d| d.automated())
    {
        let invalid = rule
            .examples
            .iter()
            .find(|e| e.kind == lighthouse_spec::ExampleKind::Invalid && !e.expect.is_empty());
        assert!(
            invalid.is_some(),
            "{} has no invalid example that expects a diagnostic",
            rule.id()
        );
    }
}

#[test]
fn a_cel_check_lives_in_its_rule() {
    let base = rule_with("");
    let probe = "  title: P
  context: i
  scope: { subject: symbol }
  requirement: A MUST b.
  severity: error
  check:
    type: cel
    select: symbol
    where: 'true'
    message: x
  examples:
    - name: bad
      language: text
      kind: invalid
      files: [{ path: a.txt, body: x }]
      expect: [{ line: 1 }]
    - name: good
      language: text
      kind: valid
      files: [{ path: a.txt, body: x }]
";
    drop(base);
    let files = files(&[("probe.yaml", rule("local/probe", probe))]);
    let catalog = Catalog::from_local(files, &lighthouse_test_support::cel()).unwrap();
    let rule = catalog.rule("local/probe").unwrap();
    assert!(matches!(
        rule.check,
        Some(lighthouse_spec::Check {
            kind: lighthouse_spec::CheckKind::Cel(_),
            ..
        })
    ));
    assert_eq!(rule.pack(), "local");
}

#[test]
fn every_bundled_rule_has_its_own_uid() {
    let mut seen = std::collections::BTreeSet::new();
    for rule in lighthouse_test_support::bundled().rules() {
        let uid = rule
            .uid()
            .unwrap_or_else(|| panic!("{} has no uid", rule.id()));
        assert!(lighthouse_model::is_uid(uid), "{}: {uid}", rule.id());
        assert!(seen.insert(uid), "{} repeats a uid", rule.id());
    }
}

mod overlay {
    use super::*;

    const OPTION: &str = "  params:\n    properties:\n      max:\n        type: integer\n        default: 1\n        description: d\n    additionalProperties: false\n";

    fn base_catalog() -> Catalog {
        let judged = format!("{SPEC}  severity: info\n  check:\n    type: model\n{OPTION}");
        Catalog::from_files(
            with("p/s/a.yaml", &rule("p/a", &judged)),
            &lighthouse_test_support::cel(),
        )
        .unwrap()
    }

    fn local(entries: &[(&str, String)]) -> Catalog {
        Catalog::from_files(files(entries), &lighthouse_test_support::cel()).unwrap()
    }

    #[test]
    fn local_layer_adds_packs_sections_and_rules() {
        let extra = local(&[
            (
                "p/pack.yaml",
                pack("p", &[("s", &["b"]), ("t", &[])]).replace("title: P", "title: Ignored"),
            ),
            ("p/s/b.yaml", rule("p/b", SPEC)),
            ("q/pack.yaml", pack("q", &[])),
        ]);
        let merged = Catalog::overlay(&base_catalog(), &extra).unwrap();
        let ids: Vec<_> = merged.rules().map(|d| d.id()).collect();
        assert_eq!(ids, ["p/a", "p/b"]);
        assert_eq!(merged.packs()[0].title, "P");
        assert_eq!(merged.packs()[0].sections.len(), 2);
        assert_eq!(merged.packs().len(), 2);
    }

    #[test]
    fn colliding_ids_are_rejected() {
        let clash = local(&[
            ("p/pack.yaml", pack("p", &[("s", &["a"])])),
            ("p/s/a.yaml", rule("p/a", SPEC)),
        ]);
        let err = Catalog::overlay(&base_catalog(), &clash).unwrap_err();
        assert!(err.to_string().contains("defined twice"));
    }

    fn team(name: &str, spec: &str) -> String {
        format!(
            "apiVersion: lighthouse/v1alpha1\nkind: Project\nmetadata:\n  name: {name}\nspec:\n{spec}"
        )
    }

    #[test]
    fn a_project_document_of_a_layer_is_a_project_that_extends_can_name() {
        let layer = Catalog::from_local(
            files(&[("team.yaml", team("team/base", "  rules:\n    p/a: warn\n"))]),
            &lighthouse_test_support::cel(),
        )
        .unwrap();
        let merged = Catalog::overlay(&base_catalog(), &layer).unwrap();

        let projects = merged.projects();

        let names: Vec<&str> = projects.names().collect();
        assert!(names.contains(&"team/base"), "{names:?}");
        assert!(projects.get("team/base").is_some());
    }

    #[test]
    fn a_project_that_extends_an_unknown_project_or_itself_is_refused() {
        let unknown = Catalog::from_local(
            files(&[("team.yaml", team("team/a", "  extends: [team/none]\n"))]),
            &lighthouse_test_support::cel(),
        )
        .unwrap();
        let err = Catalog::overlay(&base_catalog(), &unknown).unwrap_err();
        assert!(
            err.to_string().contains("unknown project `team/none`"),
            "{err}"
        );
        let circle = Catalog::from_local(
            files(&[
                ("a.yaml", team("team/a", "  extends: [team/b]\n")),
                ("b.yaml", team("team/b", "  extends: [team/a]\n")),
            ]),
            &lighthouse_test_support::cel(),
        )
        .unwrap();
        let err = Catalog::overlay(&base_catalog(), &circle).unwrap_err();
        assert!(err.to_string().contains("extends itself"), "{err}");
    }

    #[test]
    fn layers_validate_their_own_sources_only() {
        let sources = "apiVersion: lighthouse/v1alpha1\nkind: SourceMap\nmetadata:\n  name: sources\nspec:\n  sources:\n    - ref: d#x-1\n      text: t\n      omitted: project-specific\n";
        let layer = local(&[
            ("l/pack.yaml", pack("l", &[])),
            ("sources.yaml", sources.to_owned()),
        ]);
        let merged = Catalog::overlay(&base_catalog(), &layer).unwrap();
        assert!(merged.rules().count() == 1);
    }

    #[test]
    fn a_local_rule_needs_the_local_prefix_and_a_cel_check() {
        let probe = rule("p/x", SPEC);
        let error =
            Catalog::from_local(files(&[("x.yaml", probe)]), &lighthouse_test_support::cel())
                .unwrap_err();
        assert!(error.to_string().contains("local/<name>"), "{error}");
    }
}

#[test]
fn the_authored_severity_follows_the_rule_else_what_was_reported() {
    let warn = bundled("design/error-identity");
    assert_eq!(
        authored_severity(Severity::Error, Some(warn)),
        Severity::Warn
    );
    assert_eq!(authored_severity(Severity::Error, None), Severity::Error);
    assert_eq!(authored_severity(Severity::Warn, None), Severity::Warn);
    assert_eq!(authored_severity(Severity::Info, None), Severity::Info);
}

#[test]
fn checked_rules_mark_one_canonical_example_per_language() {
    for rule in lighthouse_test_support::bundled().rules() {
        for language in ["go", "rust"] {
            let valid = |e: &&lighthouse_spec::Example| {
                e.language == language && e.kind == lighthouse_spec::ExampleKind::Valid
            };
            if !rule.automated() || !rule.examples.iter().any(|e| valid(&e)) {
                continue;
            }
            let marked = rule.examples.iter().filter(valid).filter(|e| e.canonical);
            assert_eq!(marked.count(), 1, "{} {language}", rule.id());
        }
    }
}

#[test]
fn rule_text_and_write_local_round_trip_through_the_local_layer() {
    let spec = "  title: Probe\n  context: A probe.\n  scope: { subject: file }\n  requirement: A probe MUST hold.\n  severity: error\n  check:\n    type: cel\n    select: file\n    where: 'true'\n    message: m\n  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{ path: a.txt, body: x }]\n      expect: [{ line: 1 }]\n    - name: good\n      language: text\n      kind: valid\n      files: [{ path: a.txt, body: x }]\n";
    let layer = Catalog::from_local(
        files(&[("probe.yaml", rule("local/probe", spec))]),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    let probe = layer.rule("local/probe").unwrap();
    let text = Catalog::rule_text(probe);
    assert!(text.contains("kind: Rule"), "{text}");
    assert!(text.contains("type: cel"), "{text}");

    let dir = tempfile::tempdir().unwrap();
    let rules = dir.path().join("nested/rules");
    Catalog::write_local(&rules, "probe", &text).unwrap();
    let written = std::fs::read_to_string(rules.join("probe.yaml")).unwrap();
    assert_eq!(written, text);
    assert!(!rules.join("probe.yaml.tmp").exists());

    let layer = Catalog::from_local(
        [("probe.yaml".to_owned(), written)].into(),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    assert_eq!(layer.rule("local/probe"), Some(probe));
    assert!(Catalog::write_local(&rules.join("probe.yaml/x"), "y", "z").is_err());
}

#[test]
fn write_local_refuses_names_and_targets_that_leave_the_directory() {
    for name in [
        "", "../evil", "a/b", "a\\b", "..", "a..b", ".hidden", "Upper", "x y",
    ] {
        assert!(!Catalog::local_name_ok(name), "{name:?}");
    }
    for name in ["short-notes", "a.b_c-1", "9lives"] {
        assert!(Catalog::local_name_ok(name), "{name:?}");
    }

    let dir = tempfile::tempdir().unwrap();
    let rules = dir.path().join("rules");
    for name in ["../evil", "a/b", ""] {
        assert!(Catalog::write_local(&rules, name, "x").is_err(), "{name:?}");
    }
    assert!(!dir.path().join("evil.yaml").exists());

    std::fs::create_dir_all(&rules).unwrap();
    let outside = dir.path().join("elsewhere.yaml");
    std::fs::write(&outside, "keep").unwrap();
    std::os::unix::fs::symlink(&outside, rules.join("linked.yaml")).unwrap();
    assert!(Catalog::write_local(&rules, "linked", "overwritten").is_err());
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep");
}

#[test]
fn rule_language_keys_are_applicability_even_when_they_hold_params() {
    let all = bundled("core/rule-naming");
    for language in ["go", "rust", "cel", "yaml", "toml"] {
        assert!(all.applies_to(language), "{language}");
    }

    let rule = bundled("design/abbreviations");
    assert!(rule.applies_to("go"));
    assert!(rule.applies_to("rust"));
    assert!(rule.applies_to("cel"));
    assert!(!rule.applies_to("yaml"));
    assert!(!rule.applies_to("toml"));

    let empty = rule.clone().map_spec(|mut spec| {
        spec.languages.clear();
        spec
    });
    for language in ["go", "rust", "cel", "yaml", "toml"] {
        assert!(empty.applies_to(language), "empty map: {language}");
    }
}

#[test]
fn scope_applicability() {
    let scope = bundled("testing/public-boundary").scope;
    assert_eq!(
        scope.applicability().tests,
        lighthouse_model::TestScope::Only
    );
    assert!(!scope.applicability().generated);
    let all = bundled("core/max-len").scope.applicability();
    assert!(all.generated);
    assert_eq!(all.tests, lighthouse_model::TestScope::Include);
}

#[test]
fn a_document_without_an_envelope_is_a_document_error() {
    let error = Catalog::from_files(
        with("p/s/a.yaml", "id: p/a\n"),
        &lighthouse_test_support::cel(),
    )
    .unwrap_err();
    assert!(
        matches!(error, lighthouse_spec::Error::Document(_)),
        "{error}"
    );
}

#[test]
fn an_object_limit_merges_over_the_default_and_the_language() {
    let rule = bundled("design/signature-size");
    let none = Map::new();
    let limits = |set: &Map<String, serde_json::Value>, language| {
        rule.resolve_params(set, language).unwrap()["limits"]["params"].clone()
    };
    let go = limits(&none, Some("go"));
    assert_eq!(go["default"], 8);
    assert_eq!(go["constructor"], 9);
    assert_eq!(go["test"], -1);
    let rust = limits(&none, Some("rust"));
    assert_eq!(rust["default"], 7);
    assert_eq!(rust["constructor"], 8);
    assert_eq!(rust["entrypoint"], -1);

    let whole = Map::from_iter([("limits".to_owned(), json!({ "params": 3 }))]);
    assert_eq!(limits(&whole, None), 3, "an integer replaces the object");
    let off = Map::from_iter([("limits".to_owned(), json!({ "params": -1 }))]);
    assert_eq!(limits(&off, None), -1);
}

#[test]
fn a_param_schema_refuses_keys_it_does_not_know() {
    let text = "type: integer\ndefault: 1\ndescription: d\nminmum: 0\n";
    let parsed: Result<lighthouse_spec::ParamSchema, _> = serde_norway::from_str(text);
    assert!(parsed.is_err(), "a misspelled keyword is refused");
}

#[test]
fn rule_resolve_params() {
    let rule = bundled("core/max-lines").clone().map_spec(|mut spec| {
        spec.languages
            .entry("go".to_owned())
            .or_default()
            .params
            .insert("max".to_owned(), json!(500));
        spec
    });
    let none = Map::new();
    assert_eq!(rule.resolve_params(&none, None).unwrap()["max"], 1000);
    assert_eq!(rule.resolve_params(&none, Some("go")).unwrap()["max"], 500);
    assert_eq!(
        rule.resolve_params(&none, Some("rust")).unwrap()["max"],
        1000
    );

    let set = |v| Map::from_iter([("max".to_owned(), v)]);
    assert_eq!(
        rule.resolve_params(&set(json!(7)), Some("go")).unwrap()["max"],
        7
    );
    let unknown = Map::from_iter([("mx".to_owned(), json!(1))]);
    assert!(
        rule.resolve_params(&unknown, None)
            .unwrap_err()
            .to_string()
            .contains("unknown param")
    );
    assert!(rule.resolve_params(&set(json!("big")), None).is_err());
}

#[test]
fn embedded() {
    let catalog = Catalog::embedded(&lighthouse_test_support::cel()).unwrap();

    assert!(catalog.rule("core/max-lines").is_some());
}

/// A run trusts the bundled catalog, so the build validates all of it.
#[test]
fn every_bundled_and_shipped_pack_is_valid_in_full() {
    let cel = lighthouse_test_support::cel();
    let plugins = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    let empty = tempfile::tempdir().unwrap();

    let bundled = Catalog::load_over_embedded(empty.path(), &cel).unwrap();

    assert_eq!(
        bundled.version(),
        Catalog::embedded(&cel).unwrap().version()
    );
    for plugin in ["lang-go", "lang-markdown", "lang-rust"] {
        Catalog::load_over_embedded(&plugins.join(plugin).join("rules"), &cel).unwrap();
    }
}

/// The build writes the bundled documents anew; they say what their sources
/// say.
#[test]
fn the_embedded_catalog_is_what_its_source_files_say() {
    let cel = lighthouse_test_support::cel();
    let plugins = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    let mut files = BTreeMap::new();
    for plugin in ["core", "design", "testing"] {
        files.extend(Catalog::read_files(&plugins.join(plugin).join("rules")).unwrap());
    }
    let described = |catalog: &Catalog| {
        let rules: Vec<String> = catalog
            .rules()
            .map(|rule| format!("{:?} {:?}", rule.id(), rule.spec()))
            .collect();
        format!("{rules:?} {:?} {:?}", catalog.packs(), catalog.attributes())
    };

    let source = Catalog::from_files(files, &cel).unwrap();
    let embedded = Catalog::embedded(&cel).unwrap();

    assert_eq!(embedded.version(), source.version());
    assert_eq!(described(&embedded), described(&source));
}

/// An environment that rejects the optional syntax cannot compile some
/// bundled expression: a run says so as a full load does.
#[test]
fn a_bundled_expression_that_does_not_compile_is_the_error_of_a_full_load() {
    let cel = Env::new(cel::Env::stdlib().with_optional_support(false), []);
    let empty = tempfile::tempdir().unwrap();
    let full = Catalog::load_over_embedded(empty.path(), &cel).unwrap_err();

    let trusted = Catalog::embedded(&cel).unwrap_err();

    assert_eq!(trusted.to_string(), full.to_string());
}

#[test]
fn with_adds_the_packs_of_a_plugin_to_the_bundled_ones() {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in base() {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let files = Catalog::read_files(dir.path()).unwrap();
    assert_eq!(
        files.keys().collect::<Vec<_>>(),
        ["p/pack.yaml", "p/s/a.yaml"]
    );

    let cel = lighthouse_test_support::cel();
    let embedded = Catalog::embedded(&cel).unwrap();

    let catalog = embedded.with(files, &cel).unwrap();

    let full = Catalog::load_over_embedded(dir.path(), &cel).unwrap();
    assert_eq!(catalog.version(), full.version());
    let attributes =
        |c: &Catalog| -> Vec<String> { c.attributes().iter().map(|a| a.id().to_owned()).collect() };
    assert_eq!(attributes(&catalog), attributes(&full));

    let ids: Vec<_> = catalog.packs().iter().map(|p| &*p.id).collect();
    assert_eq!(ids, ["core", "design", "p", "testing"]);
    assert!(catalog.rule("p/a").is_some() && catalog.rule("core/max-lines").is_some());

    let mut clash = Catalog::read_files(dir.path()).unwrap();
    clash.insert("core/pack.yaml".to_owned(), String::new());
    let error = embedded.with(clash, &cel).unwrap_err();
    assert!(error.to_string().contains("core/pack.yaml"), "{error}");

    // A plugin's files change without a build, so they are validated.
    let mut broken = Catalog::read_files(dir.path()).unwrap();
    let rule = broken["p/s/a.yaml"].replace("MUST", "might");
    broken.insert("p/s/a.yaml".to_owned(), rule);
    let error = embedded.with(broken, &cel).unwrap_err();
    assert!(error.to_string().contains("MUST, SHOULD or MAY"), "{error}");
}

/// An example of a plugin's rule may show a file the bundled catalog ships,
/// whichever way the catalog of the plugin is loaded.
#[test]
fn with_finds_the_example_source_that_a_bundled_file_holds() {
    let cel = lighthouse_test_support::cel();
    let example = "  examples:\n    - name: t\n      kind: valid\n      language: go\n      files:\n        - path: a.go\n          source: testdata/unwrapped-errorf.go\n";
    let dir = tempfile::tempdir().unwrap();
    let files = files(&[
        ("p/pack.yaml", pack("p", &[("s", &["a"])])),
        (
            "design/errors/a.yaml",
            rule("p/a", &format!("{SPEC}{example}")),
        ),
    ]);
    for (path, text) in &files {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    let catalog = Catalog::embedded(&cel).unwrap().with(files, &cel).unwrap();

    let full = Catalog::load_over_embedded(dir.path(), &cel).unwrap();
    assert_eq!(catalog.version(), full.version());
    let shown =
        include_str!("../../../../plugins/design/rules/design/errors/testdata/unwrapped-errorf.go");
    for loaded in [&catalog, &full] {
        let file = &loaded.rule("p/a").unwrap().spec().examples[0].files[0];
        assert_eq!(file.text(), shown);
    }
}

/// Rules and attributes have their ids apart: an attribute of a plugin that
/// has the id of a bundled rule is new, and validated.
#[test]
fn with_validates_an_added_attribute_that_has_the_id_of_a_bundled_rule() {
    let cel = lighthouse_test_support::cel();
    let attribute = "apiVersion: lighthouse/v1alpha1\nkind: Attribute\nmetadata: { name: design/complexity }\nspec:\n  subject: symbol\n  field: again\n  description: ''\n  value: { type: cel, expression: 'true' }\n";
    let files = [("p/again.yaml".to_owned(), attribute.to_owned())].into();

    let error = Catalog::embedded(&cel)
        .unwrap()
        .with(files, &cel)
        .unwrap_err();

    assert!(error.to_string().contains("description"), "{error}");
}

#[test]
fn a_root_loaded_over_the_embedded_catalog_replaces_its_own_files_and_adds_its_packs() {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in base() {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let core = dir.path().join("core/pack.yaml");
    std::fs::create_dir_all(core.parent().unwrap()).unwrap();
    std::fs::write(
        core,
        include_str!("../../../../plugins/core/rules/core/pack.yaml"),
    )
    .unwrap();

    let catalog = Catalog::load_over_embedded(dir.path(), &lighthouse_test_support::cel()).unwrap();

    assert!(catalog.rule("p/a").is_some() && catalog.rule("design/top-down-order").is_some());
}
