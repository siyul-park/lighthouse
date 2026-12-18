use std::{path::Path, sync::Arc, time::Duration};

use lighthouse_model::{Format, Metadata, Resource, Safety, Severity};
use lighthouse_spec::{
    Config, Error, Level, PluginRef, ProjectSpec, Projects, RuleConfig, RuleSetting, Rules, Stage,
    Step, Trace, glob_set,
};
use serde_json::json;

fn rule(level: Option<Severity>, options: &[(&str, i64)]) -> RuleConfig {
    RuleConfig {
        params: options
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).into()))
            .collect(),
        ..RuleConfig::new(level)
    }
}

/// The way a project's document writes `config`.
fn setting(config: &RuleConfig) -> RuleSetting {
    let level = config.level.map_or("off".to_owned(), |l| l.to_string());
    serde_json::from_value(json!({
        "level": level,
        "params": config.params,
        "generated": config.generated,
    }))
    .unwrap()
}

/// The options `languages.<id>` hands to its provider.
fn options<'a>(config: &'a Config, id: &str) -> &'a serde_json::Map<String, serde_json::Value> {
    config
        .languages()
        .find(|(language, _)| *language == id)
        .map(|(_, options)| options)
        .unwrap()
}

fn shared(name: &str, extends: &[&str], rules: Rules) -> Resource<ProjectSpec> {
    Resource::new(
        Metadata::named(name),
        ProjectSpec {
            extends: extends.iter().map(|e| (*e).to_owned()).collect(),
            rules: rules
                .iter()
                .map(|(id, config)| (id.clone(), setting(config)))
                .collect(),
            ..ProjectSpec::default()
        },
    )
}

fn projects() -> Projects {
    Projects::new([shared(
        "core/recommended",
        &[],
        Rules::from([
            (
                "core/a".to_owned(),
                rule(Some(Severity::Warn), &[("max", 5)]),
            ),
            ("core/b".to_owned(), rule(Some(Severity::Info), &[])),
        ]),
    )])
    .unwrap()
}

fn resolve(text: &str, path: &str, lang: &str) -> Arc<Rules> {
    Config::parse_inline(text)
        .unwrap()
        .resolve(Path::new(path), lang, &projects())
        .unwrap()
}

const LAYERED: &str = r#"
[rules]
"core/a" = "warn"
[[overrides]]
files = ["internal/**"]
rules = { "core/a" = "error" }
[[overrides]]
languages = ["go"]
rules = { "core/a" = "info" }
[[overrides]]
files = ["internal/**"]
languages = ["go"]
rules = { "core/a" = "error" }
"#;

#[test]
fn config_parse() {
    let msg = |text: &str| Config::parse_inline(text).unwrap_err().to_string();
    assert!(msg("[rules]\n\"a/b\" = \"loud\"").contains("unknown level `loud`"));
    assert!(msg("[rules]\n\"a/b\" = \"review\"").contains("use `info`"));
    assert!(msg("[rules]\n\"a/b\" = { params = { max = 1 } }").contains("missing field `level`"));
    assert!(msg("[rules]\n\"a/b\" = 3").contains("level string or a table"));
    assert!(msg("bogus = 1").contains("unknown field `bogus`"));
    assert!(msg("[[overrides]]\nfiles = [\"[\"]").contains("invalid glob `[`"));
    assert!(msg("plugins = [3]").contains("a plugin is an id or a table with an `id`"));
    assert!(msg("plugins = [{ path = \"x\" }]").contains("missing field `id`"));
    assert!(msg("plugins = [{ id = \"x\", other = 1 }]").contains("unknown field `other`"));
    assert!(msg("plugins = [{ id = \"x\", timeout = \"soon\" }]").contains("not a duration"));
}

#[test]
fn glob_set_star_stays_within_a_directory_and_double_star_crosses_them() {
    let set = glob_set(["*.rs"]).unwrap();
    assert!(set.is_match("a.rs"));
    assert!(!set.is_match("src/a.rs"));
    let set = glob_set(["**/*.rs"]).unwrap();
    assert!(set.is_match("src/deep/a.rs"));
    assert!(glob_set(["**"]).unwrap().is_match("src/deep/a.rs"));
    assert!(!glob_set(["src/*"]).unwrap().is_match("src/a/b"));
}

#[test]
fn config_load() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lighthouse.toml");
    assert!(matches!(Config::load(&path), Err(Error::Io { .. })));
    std::fs::write(&path, "[spec]\nextends = [\"core/recommended\"]").unwrap();
    assert!(matches!(Config::load(&path), Err(Error::Document(_))));
    std::fs::write(
        &path,
        ENVELOPE.replace("plugins = [\"core\"]", "extends = [\"core/recommended\"]"),
    )
    .unwrap();
    assert_eq!(Config::load(&path).unwrap().extends(), ["core/recommended"]);
}

#[test]
fn config_plugins() {
    let config = Config::parse_inline(
        "plugins = [\"core\", { id = \"lang-go\", path = \"tools/go\", timeout = \"30s\" }]",
    )
    .unwrap();
    let plugins = config.plugins();
    assert_eq!(plugins[0], PluginRef::new("core"));
    assert_eq!(plugins[1].id, "lang-go");
    assert_eq!(plugins[1].path.as_deref(), Some(Path::new("tools/go")));
}

const ENVELOPE: &str = r#"
apiVersion = "lighthouse/v1alpha1"
kind = "Project"
[metadata]
name = "demo"
[spec]
plugins = ["core"]
"#;

#[test]
fn config_discover_walks_up_to_the_nearest_file() {
    let dir = tempfile::tempdir().unwrap();
    let nested = dir.path().join("a/b");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(dir.path().join("lighthouse.toml"), ENVELOPE).unwrap();
    let (path, config) = Config::discover(&nested).unwrap().unwrap();
    assert_eq!(path, dir.path().join("lighthouse.toml"));
    assert_eq!(config.plugins(), [PluginRef::new("core")]);
    assert_eq!(config.name(), "demo");
}

#[test]
fn config_lists() {
    let config = Config::parse_inline("plugins = [\"lang-go\"]").unwrap();
    assert!(config.lists("lang-go") && !config.lists("design"));
}

#[test]
fn the_same_project_reads_from_yaml_toml_and_json() {
    let yaml = "apiVersion: lighthouse/v1alpha1\nkind: Project\nmetadata: {name: demo}\nspec:\n  plugins: [core, {id: lang-go, timeout: 30s}]\n  rules:\n    core/a: {level: warn, params: {max: 3}}\n";
    let json = r#"{"apiVersion":"lighthouse/v1alpha1","kind":"Project","metadata":{"name":"demo"},"spec":{"plugins":["core",{"id":"lang-go","timeout":"30s"}],"rules":{"core/a":{"level":"warn","params":{"max":3}}}}}"#;
    let toml = "apiVersion = \"lighthouse/v1alpha1\"\nkind = \"Project\"\n[metadata]\nname = \"demo\"\n[spec]\nplugins = [\"core\", { id = \"lang-go\", timeout = \"30s\" }]\n[spec.rules]\n\"core/a\" = { level = \"warn\", params = { max = 3 } }\n";
    let seen: Vec<_> = [
        (Format::Yaml, yaml),
        (Format::Toml, toml),
        (Format::Json, json),
    ]
    .into_iter()
    .map(|(format, text)| {
        let config = Config::parse_as(format, "demo", text).unwrap();
        let rules = config.resolve(Path::new("x"), "text", &projects()).unwrap();
        (config.plugins().to_vec(), rules)
    })
    .collect();
    assert_eq!(seen[0], seen[1]);
    assert_eq!(seen[1], seen[2]);
    assert_eq!(seen[0].0[1].timeout(), Some(Duration::from_secs(30)));
    assert_eq!(
        seen[0].1["core/a"],
        rule(Some(Severity::Warn), &[("max", 3)])
    );
}

#[test]
fn config_languages() {
    let config = Config::parse_inline("[languages.go]\ntags = [\"integration\"]\n").unwrap();
    assert_eq!(options(&config, "go")["tags"][0], "integration");
}

#[test]
fn a_plugin_table_without_a_path_is_the_bare_id() {
    let bare = Config::parse_inline("plugins = [\"core\", \"lang-cel\"]").unwrap();
    let table = Config::parse_inline("plugins = [\"core\", { id = \"lang-cel\" }]").unwrap();

    assert_eq!(table.plugins(), bare.plugins());
    assert_eq!(table.plugins()[1], PluginRef::new("lang-cel"));
    assert!(table.lists("lang-cel"));
}

#[test]
fn plugin_ref_timeout_is_a_duration_string() {
    let config =
        Config::parse_inline("plugins = [\"a\", { id = \"b\", timeout = \"2m\" }]").unwrap();
    assert_eq!(config.plugins()[0].timeout(), None);
    assert_eq!(
        config.plugins()[1].timeout(),
        Some(Duration::from_secs(120))
    );
    let error = Config::parse_inline("plugins = [{ id = \"b\", timeout = 30 }]").unwrap_err();
    assert!(error.to_string().contains("timeout"), "{error}");
    let error = Config::parse_inline("plugins = [{ id = \"b\", timeout = \"30\" }]").unwrap_err();
    assert!(error.to_string().contains("timeout"), "{error}");
}

#[test]
fn config_constructor_prefixes() {
    let config = Config::parse_inline(
        "[languages.go]\nconstructorPrefixes = [\"Make\"]\n[languages.rust]\ntags = 1\n",
    )
    .unwrap();
    let prefixes: Vec<_> = config.constructor_prefixes().collect();
    assert_eq!(prefixes, [("go", &["Make".to_owned()][..])]);
    assert!(!options(&config, "go").contains_key("constructorPrefixes"));
}

#[test]
fn config_test_naming() {
    let config = Config::parse_inline(
        "[languages.rust]\ntestNaming = { prefix = \"t_\", snakeCase = true }\n[languages.go]\ntags = 1\n",
    )
    .unwrap();

    let naming: Vec<_> = config.test_naming().collect();

    assert_eq!(naming.len(), 1);
    assert_eq!(naming[0].0, "rust");
    assert_eq!(naming[0].1.prefix.as_deref(), Some("t_"));
    assert_eq!(naming[0].1.snake_case, Some(true));
    assert_eq!(naming[0].1.variants, None);
    assert!(!options(&config, "rust").contains_key("testNaming"));
}

#[test]
fn injections_name_one_fixed_language_or_one_to_read_from_each_region() {
    let config = Config::parse_inline(
        r#"
[[injections]]
id = "condition"
files = ["rules/**/*.yaml"]
language = "cel"
select = "$.spec.check.where"
"#,
    )
    .unwrap();
    assert_eq!(config.injections().len(), 1);
    assert_eq!(config.injections()[0].language.as_deref(), Some("cel"));
    assert!(
        Config::parse_inline(
            r#"
[[injections]]
id = "condition"
files = ["rules/**/*.yaml"]
host = "yaml"
language = "cel"
select = "$.spec.check.where"
"#
        )
        .is_err()
    );
    for language in [
        r#"language = "cel"
languageFrom = "$.language""#,
        r#"language = """#,
        r#"languageFrom = """#,
        "",
    ] {
        let source = format!(
            r#"[[injections]]
id = "condition"
files = ["rules/**/*.yaml"]
select = "$.spec.check.where"
{language}
"#
        );
        assert!(
            Config::parse_inline(&source).is_err(),
            "an empty, missing or doubled language must be rejected: {language}"
        );
    }
    let named = Config::parse_inline(
        r#"[[injections]]
id = "fences"
files = ["**/*.md"]
select = "$..?(@.kind == 'code_block')"
languageFrom = "$.lang"
context = { example = true }
"#,
    )
    .unwrap();
    assert_eq!(
        named.injections()[0].language_from.as_deref(),
        Some("$.lang")
    );
    assert_eq!(named.injections()[0].language, None);
    assert!(
        Config::parse_inline(
            r#"[[injections]]
id = "condition"
files = ["rules/**/*.yaml"]
select = "$?(@.kind = 'Rule').spec.check.where"
language = "cel"
"#
        )
        .is_err(),
        "a malformed selector must fail config loading"
    );
    for context in [
        r#"{ variable = { name = "$.name" } }"#,
        r#"{ identity = {} }"#,
        r#"{ variable = { value = "$.expression", extra = true } }"#,
        r#"{ variable = { value = "$.expression", shared = "yes" } }"#,
        r#"{ declared = { select = "$.kind", ignored = true } }"#,
    ] {
        let source = format!(
            r#"
[[injections]]
id = "condition"
files = ["rules/**/*.yaml"]
select = "$"
language = "cel"
context = {context}
"#
        );
        assert!(
            Config::parse_inline(&source).is_err(),
            "invalid injection context should fail config loading: {context}"
        );
    }
}

#[test]
fn a_fix_table_with_an_unknown_field_is_refused() {
    assert!(Config::parse_inline("[fix]\ncommands = \"allow\"\n").is_err());
}

#[test]
fn a_rule_gives_its_fixes_a_safety_that_the_unsafe_of_a_later_layer_beats() {
    let safety = |text: &str| {
        let config = Config::parse_inline(text).unwrap();
        let rules = config
            .resolve(Path::new("a.go"), "go", &Projects::default())
            .unwrap();
        rules.get("d/x").and_then(|rule| rule.safety)
    };
    let document =
        |safety: &str| format!("[rules.\"d/x\"]\nlevel = \"warn\"\nsafety = \"{safety}\"\n");

    assert_eq!(safety(&document("safe")), Some(Safety::Safe));
    assert_eq!(safety(&document("unsafe")), Some(Safety::Unsafe));
    assert_eq!(safety("[rules.\"d/x\"]\nlevel = \"warn\"\n"), None);
    let later = |first: &str, second: &str| {
        safety(&format!(
            "{}[[overrides]]\nfiles = [\"**/*.go\"]\n[overrides.rules.\"d/x\"]\nlevel = \"warn\"\nsafety = \"{second}\"\n",
            document(first)
        ))
    };
    assert_eq!(later("unsafe", "safe"), Some(Safety::Unsafe), "unsafe wins");
    assert_eq!(later("safe", "unsafe"), Some(Safety::Unsafe));
    assert_eq!(later("safe", "safe"), Some(Safety::Safe));
    assert!(
        Config::parse_inline("[rules.\"d/x\"]\nlevel = \"warn\"\nsafety = \"maybe\"\n").is_err()
    );
}

#[test]
fn the_kinds_of_a_configuration_are_described_by_schemas() {
    let kinds: Vec<&str> = lighthouse_spec::descriptors()
        .iter()
        .map(|d| d.kind)
        .collect();

    assert!(kinds.contains(&"Project"));
    assert!(!kinds.contains(&"Preset"));
}

#[test]
fn a_parsed_project_builds_a_config() {
    let document = Resource::new(
        Metadata::named("built"),
        lighthouse_spec::ProjectSpec {
            extends: vec!["core/recommended".to_owned()],
            rules: [(
                "core/a".to_owned(),
                lighthouse_spec::RuleSetting::Level(lighthouse_spec::Level::Off),
            )]
            .into(),
            ..lighthouse_spec::ProjectSpec::default()
        },
    );

    let config = Config::from_resource(document).unwrap();

    assert_eq!(config.name(), "built");
    assert_eq!(config.extends(), ["core/recommended"]);
    let rules = config.resolve(Path::new("x"), "text", &projects()).unwrap();
    assert_eq!(rules["core/a"].level, None);
}

#[test]
fn rule_settings_and_levels_convert_both_ways() {
    let plain: RuleSetting = serde_json::from_value(json!("warn")).unwrap();
    let detailed: RuleSetting =
        serde_json::from_value(json!({ "level": "error", "params": { "max": 3 } })).unwrap();

    assert_eq!(plain, RuleSetting::Level(Level::Warn));
    assert!(
        matches!(detailed, RuleSetting::Detailed(ref d) if d.level == Level::Error && d.params["max"] == 3)
    );
    assert_eq!(
        RuleConfig::from(detailed),
        rule(Some(Severity::Error), &[("max", 3)])
    );
    assert_eq!(Option::<Severity>::from(Level::Off), None);
    assert_eq!(Level::from(Some(Severity::Info)), Level::Info);
}

#[test]
fn a_configuration_file_is_found_in_a_directory_by_any_of_its_names() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(Config::file_in(dir.path()), None);

    std::fs::write(dir.path().join("lighthouse.json"), "{}").unwrap();
    assert_eq!(
        Config::file_in(dir.path()),
        Some(dir.path().join("lighthouse.json"))
    );
    std::fs::write(dir.path().join("lighthouse.toml"), "").unwrap();
    assert_eq!(
        Config::file_in(dir.path()),
        Some(dir.path().join("lighthouse.toml"))
    );
}

#[test]
fn a_project_starts_from_the_projects_it_extends() {
    let level = |severity| Rules::from([("p/a".to_owned(), rule(Some(severity), &[]))]);
    let projects = Projects::new([
        shared("p/base", &[], level(Severity::Warn)),
        shared("p/strict", &["p/base"], level(Severity::Error)),
    ])
    .unwrap();
    let config = Config::parse_inline("extends = [\"p/strict\"]").unwrap();

    let rules = config.resolve(Path::new("x"), "text", &projects).unwrap();

    assert_eq!(rules["p/a"].level, Some(Severity::Error));
}

#[test]
fn an_extended_project_keeps_its_overrides() {
    let mut base = shared("p/base", &[], Rules::new());
    base.spec.overrides = vec![lighthouse_spec::OverrideSpec {
        files: vec!["gen/**".to_owned()],
        rules: [("p/a".to_owned(), RuleSetting::Level(Level::Info))].into(),
        ..lighthouse_spec::OverrideSpec::default()
    }];
    let projects = Projects::new([base]).unwrap();
    let config = Config::parse_inline("extends = [\"p/base\"]\n[rules]\n\"p/a\" = \"error\"\n[[overrides]]\nfiles = [\"vendor/**\"]\nrules = { \"p/a\" = \"off\" }").unwrap();

    let at = |path| config.resolve(Path::new(path), "text", &projects).unwrap()["p/a"].level;

    assert_eq!(at("src/x.rs"), Some(Severity::Error));
    assert_eq!(at("vendor/x.rs"), None);
    // The project's own rules come after what it extends, overrides included.
    assert_eq!(at("gen/x.rs"), Some(Severity::Error));
}

#[test]
fn projects_that_extend_a_stranger_or_each_other_have_no_rules() {
    let projects = Projects::new([
        shared("p/lost", &["p/nope"], Rules::new()),
        shared("p/one", &["p/two"], Rules::new()),
        shared("p/two", &["p/one"], Rules::new()),
    ])
    .unwrap();
    let resolve = |name: &str| {
        Config::parse_inline(&format!("extends = [\"{name}\"]"))
            .unwrap()
            .resolve(Path::new("x"), "text", &projects)
            .unwrap_err()
    };

    assert!(matches!(resolve("p/lost"), Error::UnknownProject(id) if id == "p/nope"));
    assert!(matches!(resolve("p/one"), Error::ProjectCycle(_)));
    assert!(matches!(resolve("p/missing"), Error::UnknownProject(_)));
}

#[test]
fn two_projects_of_one_name_are_refused() {
    let twice = Projects::new([
        shared("p/a", &[], Rules::new()),
        shared("p/a", &[], Rules::new()),
    ]);

    assert!(matches!(twice, Err(Error::DuplicateProject(name)) if name == "p/a"));
}

#[test]
fn the_entries_of_a_project_are_those_of_what_it_extends_and_its_own() {
    let config =
        Config::parse_inline("extends = [\"core/recommended\"]\n[rules]\n\"core/c\" = \"info\"")
            .unwrap();

    let known = projects();
    let entries = config.entries(&known).unwrap();

    let ids: Vec<&str> = entries.iter().map(|(id, _)| *id).collect();
    assert_eq!(ids, ["core/a", "core/b", "core/c"]);
}

#[test]
fn generated_is_files_and_markers_and_nothing_else() {
    let config =
        Config::parse_inline("[generated]\nfiles = [\"*.pb.go\"]\nmarkers = ['Made by \\w+']\n")
            .unwrap();

    assert_eq!(config.generated_files(), ["*.pb.go"]);
    assert_eq!(config.generated_markers(), ["Made by \\w+"]);
    assert!(
        Config::parse_inline("")
            .unwrap()
            .generated_files()
            .is_empty()
    );
    assert!(Config::parse_inline("[generated]\ncheck = \"skip\"\n").is_err());
    assert!(Config::parse_inline("[generated]\nmarkers = ['(']\n").is_err());
}

#[test]
fn config_extends() {
    let config = Config::parse_inline("extends = [\"a/x\", \"b/y\"]").unwrap();
    assert_eq!(config.extends(), ["a/x", "b/y"]);
}

#[test]
fn a_rule_can_say_whether_it_checks_generated_code() {
    let config = Config::parse_inline(
        "[rules]\n\"core/a\" = { level = \"warn\", generated = true }\n\"core/b\" = \"warn\"",
    )
    .unwrap();

    let rules = config.resolve(Path::new("x"), "text", &projects()).unwrap();

    assert_eq!(rules["core/a"].generated, Some(true));
    assert_eq!(rules["core/b"].generated, None);
}

#[test]
fn config_configured() {
    let config = Config::parse_inline(
        "[rules]\n\"a/x\" = \"warn\"\n[[overrides]]\nrules = { \"b/y\" = \"off\" }\n",
    )
    .unwrap();
    let ids: Vec<_> = config.configured().map(|(id, _)| id).collect();
    assert_eq!(ids, ["a/x", "b/y"]);
}

#[test]
fn config_resolve() {
    let got = resolve(
        r#"
extends = ["core/recommended"]
[rules]
"core/a" = { level = "error", params = { max = 9 } }
"core/c" = "info"
"#,
        "x.rs",
        "rust",
    );
    assert_eq!(got["core/a"], rule(Some(Severity::Error), &[("max", 9)]));
    assert_eq!(got["core/b"], rule(Some(Severity::Info), &[]));
    assert_eq!(got["core/c"], rule(Some(Severity::Info), &[]));

    let got = resolve(
        "extends = [\"core/recommended\"]\n[rules]\n\"core/a\" = \"error\"\n",
        "x.rs",
        "rust",
    );
    assert_eq!(got["core/a"], rule(Some(Severity::Error), &[("max", 5)]));

    let single = Projects::new([shared(
        "p/x",
        &[],
        Rules::from([(
            "core/a".to_owned(),
            rule(Some(Severity::Warn), &[("max", 5), ("depth", 1)]),
        )]),
    )])
    .unwrap();
    let config = Config::parse_inline(
        r#"
extends = ["p/x"]
[rules]
"core/a" = { level = "warn", params = { max = 9, extra = 2 } }
[[overrides]]
files = ["src/**"]
rules = { "core/a" = { level = "error", params = { depth = 7 } } }
"#,
    )
    .unwrap();
    let got = config
        .resolve(Path::new("src/x.rs"), "rust", &single)
        .unwrap();
    assert_eq!(
        got["core/a"],
        rule(
            Some(Severity::Error),
            &[("max", 9), ("depth", 7), ("extra", 2)]
        )
    );

    let got = resolve("[rules]\n\"core/a\" = \"off\"\n", "x.rs", "rust");
    assert_eq!(got["core/a"].level, None);

    let level = |path, lang| resolve(LAYERED, path, lang)["core/a"].level;
    assert_eq!(level("pkg/x.rs", "rust"), Some(Severity::Warn));
    assert_eq!(level("internal/x.rs", "rust"), Some(Severity::Error));
    assert_eq!(level("pkg/x.go", "go"), Some(Severity::Info));
    assert_eq!(level("internal/x.go", "go"), Some(Severity::Error));

    let config = Config::parse_inline("extends = [\"nope/x\"]").unwrap();
    let err = config
        .resolve(Path::new("x"), "text", &projects())
        .unwrap_err();
    assert!(matches!(err, Error::UnknownProject(id) if id == "nope/x"));
}

#[test]
fn trace() {
    let trace = |text: &str, path: &str, lang: &str| {
        let body = text
            .replace("[rules]", "[spec.rules]")
            .replace("[[overrides]]", "[[spec.overrides]]");
        let text = format!(
            "apiVersion = \"lighthouse/v1alpha1\"\nkind = \"Project\"\n[metadata]\nname = \"demo\"\n[spec]\n{body}"
        );
        let config = Config::parse_as(Format::Toml, "lighthouse.toml", &text).unwrap();
        let rules = config.resolve(Path::new(path), lang, &projects()).unwrap();
        rules["core/a"]
            .trace
            .0
            .iter()
            .map(|s| {
                (
                    s.stage.clone(),
                    s.source.clone(),
                    s.matched.clone(),
                    s.level,
                )
            })
            .collect::<Vec<_>>()
    };
    let got = trace(
        &format!("extends = [\"core/recommended\"]\n{LAYERED}"),
        "internal/x.go",
        "go",
    );
    let extends = (
        Stage::Extends,
        "core/recommended".to_owned(),
        None,
        Level::Warn,
    );
    let project = (
        Stage::Project,
        "lighthouse.toml".to_owned(),
        None,
        Level::Warn,
    );
    let at = |n: usize, selects: &str, level| {
        (
            Stage::Override,
            "lighthouse.toml".to_owned(),
            Some(format!("overrides[{n}]: {selects}")),
            level,
        )
    };
    assert_eq!(
        got,
        [
            extends.clone(),
            project.clone(),
            at(0, "files internal/**", Level::Error),
            at(1, "languages go", Level::Info),
            at(2, "files internal/**; languages go", Level::Error),
        ]
    );
    // Overrides the file does not match leave no step.
    let got = trace(LAYERED, "pkg/x.rs", "rust");
    assert_eq!(got, [project]);
    // The trace is provenance: two rules that say the same are equal, whatever
    // layers said it.
    assert_eq!(Trace::default(), Trace(vec![]));
    let rules = Config::parse_inline("[rules]\n\"core/a\" = \"warn\"")
        .unwrap()
        .resolve(Path::new("x"), "text", &projects())
        .unwrap();
    assert_eq!(rules["core/a"].trace.0.len(), 1);
    assert_eq!(rules["core/a"], RuleConfig::new(Some(Severity::Warn)));
    // A rule only an override names starts its trace there.
    let got = trace(
        "[[overrides]]\nfiles = [\"a/**\"]\nrules = { \"core/a\" = \"off\" }",
        "a/x",
        "text",
    );
    assert_eq!(got, [at(0, "files a/**", Level::Off)]);
}

#[test]
fn step() {
    let plain = Step {
        stage: Stage::Project,
        source: "lighthouse.toml".to_owned(),
        matched: None,
        level: Level::Warn,
    };
    assert_eq!(plain.to_string(), "project warn (lighthouse.toml)");
    let matched = Step {
        stage: Stage::Override,
        matched: Some("overrides[0]: files src/**".to_owned()),
        level: Level::Off,
        ..plain
    };
    assert_eq!(
        matched.to_string(),
        "override off (lighthouse.toml, overrides[0]: files src/**)"
    );
}

#[test]
fn stage() {
    let words: Vec<String> = [
        Stage::Authored,
        Stage::Extends,
        Stage::Project,
        Stage::Override,
    ]
    .iter()
    .map(Stage::to_string)
    .collect();
    assert_eq!(words, ["authored", "extends", "project", "override"]);
}

#[test]
fn object_options_merge_per_key_across_layers_in_toml() {
    let limits = RuleConfig {
        params: serde_json::from_value(json!({ "max": { "default": 5, "test": -1 } })).unwrap(),
        ..RuleConfig::new(Some(Severity::Warn))
    };
    let layers = Projects::new([shared(
        "base/limits",
        &[],
        Rules::from([("core/a".to_owned(), limits)]),
    )])
    .unwrap();
    let text = "extends = [\"base/limits\"]\n[rules]\n\"core/a\" = { level = \"warn\", params = { max = { default = 8 } } }\n";
    let rules = Config::parse_inline(text)
        .unwrap()
        .resolve(Path::new("a.rs"), "rust", &layers)
        .unwrap();
    let max = &rules["core/a"].params["max"];
    assert_eq!(max["default"], 8, "the later layer wins per key");
    assert_eq!(max["test"], -1, "and keeps the keys it does not name");
}

#[test]
fn enabling_adds_plugins_that_are_not_listed_and_providers_are_the_projects_own() {
    let config = Config::parse_inline(
        "plugins = [\"a\"]\n[models.providers.p]\ncommand = [\"run\"]\nprotocol = \"typesafe\"\n",
    )
    .unwrap();

    let enabled = config.clone().enabling(["a", "core", "design"]);

    let ids: Vec<_> = enabled.plugins().iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["a", "core", "design"]);
    assert_eq!(config.plugins().len(), 1);
    assert!(config.providers().contains_key("p"));
    assert_eq!(config.providers().len(), 1);
}

/// A shareable project with the injections and plugins it brings.
fn bringing(name: &str, extends: &[&str], toml: &str) -> Resource<ProjectSpec> {
    let mut project = shared(name, extends, Rules::new());
    let spec: ProjectSpec = toml::from_str(toml).unwrap();
    project.spec.injections = spec.injections;
    project.spec.plugins = spec.plugins;
    project
}

fn injection(id: &str, select: &str) -> String {
    format!(
        "[[injections]]\nid = \"{id}\"\nfiles = [\"*.yaml\"]\nselect = \"{select}\"\nlanguage = \"cel\"\n"
    )
}

#[test]
fn injections_and_plugins_come_down_two_levels_of_extends_in_order() {
    let projects = Projects::new([
        bringing(
            "p/base",
            &[],
            &format!(
                "plugins = [\"lang-yaml\", \"lang-toml\"]\n{}{}",
                injection("one", "$.a"),
                injection("two", "$.b")
            ),
        ),
        bringing(
            "p/mid",
            &["p/base"],
            &format!(
                "plugins = [\"lang-toml\", \"lang-go\"]\n{}{}",
                injection("two", "$.mid"),
                injection("three", "$.c")
            ),
        ),
    ])
    .unwrap();
    let config = Config::parse_inline(&format!(
        "plugins = [\"lang-rust\", \"lang-go\"]\nextends = [\"p/mid\"]\n{}",
        injection("three", "$.own")
    ))
    .unwrap();

    let all = config.inheriting(&projects).unwrap();

    let ids: Vec<(&str, &str)> = all
        .injections()
        .iter()
        .map(|i| (i.id.as_str(), i.select.as_str()))
        .collect();
    assert_eq!(
        ids,
        [("one", "$.a"), ("two", "$.mid"), ("three", "$.own")],
        "extended first; the same id is replaced in its place"
    );
    let plugins: Vec<&str> = all.plugins().iter().map(|p| p.id.as_str()).collect();
    assert_eq!(
        plugins,
        ["lang-rust", "lang-go", "lang-yaml", "lang-toml"],
        "own listing first, then the union of what is extended"
    );
    assert_eq!(all.required_by("lang-yaml"), Some("p/base"));
    assert_eq!(all.required_by("lang-toml"), Some("p/base"));
    assert_eq!(
        all.required_by("lang-go"),
        None,
        "the project lists it itself"
    );
    let again = all.inheriting(&projects).unwrap();
    assert_eq!(again.injections(), all.injections());
    assert_eq!(again.plugins(), all.plugins());
    assert_eq!(again.required_by("lang-yaml"), Some("p/base"));
}

#[test]
fn a_project_without_extended_injections_or_plugins_stays_as_it_is() {
    let config =
        Config::parse_inline("plugins = [\"lang-go\"]\nextends = [\"core/recommended\"]").unwrap();

    let all = config.inheriting(&projects()).unwrap();

    assert_eq!(all.plugins(), config.plugins());
    assert!(all.injections().is_empty());
}

#[test]
fn projects_injecting_a_language_are_those_whose_own_injections_produce_it() {
    let projects = Projects::new([
        bringing("p/cel", &[], &injection("one", "$.a")),
        bringing("p/other", &[], ""),
        bringing("p/also", &["p/cel"], &injection("two", "$.b")),
        bringing(
            "p/dynamic",
            &[],
            "[[injections]]\nid = \"d\"\nfiles = [\"*.md\"]\nselect = \"$\"\nlanguageFrom = \"$.lang\"\n",
        ),
    ])
    .unwrap();

    let producing: Vec<&str> = projects.injecting("cel").collect();

    assert_eq!(
        producing,
        ["p/also", "p/cel"],
        "sorted, by their own entries"
    );
    assert_eq!(projects.injecting("go").count(), 0);
}

fn docs(entries: &[&str]) -> String {
    entries
        .iter()
        .map(|entry| format!("[[docs]]\n{entry}\n"))
        .collect()
}

#[test]
fn config_docs() {
    let config = Config::parse_inline(&docs(&[
        "path = \"docs/rules.md\"\ntemplate = \"docs/rules.md.j2\"\npacks = [\"design\", \"go\"]",
        "path = \"docs/all.md\"\ntemplate = \"docs/all.md.j2\"",
    ]))
    .unwrap();

    let docs = config.docs();

    assert_eq!(docs.len(), 2);
    assert_eq!(docs[0].path, "docs/rules.md");
    assert_eq!(docs[0].template, "docs/rules.md.j2");
    assert_eq!(
        docs[0].packs.as_deref(),
        Some(&["design".to_owned(), "go".to_owned()][..])
    );
    assert_eq!(docs[1].packs, None, "every pack with a checked rule");
    assert!(Config::parse_inline("").unwrap().docs().is_empty());
}

#[test]
fn a_document_the_project_configures_is_checked_when_it_is_read() {
    let error = |entries: &[&str]| {
        Config::parse_inline(&docs(entries))
            .unwrap_err()
            .to_string()
    };
    let at = |path: &str, template: &str| format!("path = \"{path}\"\ntemplate = \"{template}\"");

    for (entries, message) in [
        (
            vec![at("../x.md", "t.j2")],
            "`docs[0].path` `../x.md` is not relative to the root",
        ),
        (
            vec![at("/x.md", "t.j2")],
            "`docs[0].path` `/x.md` is not relative to the root",
        ),
        (vec![at("a\\\\b.md", "t.j2")], "is not relative to the root"),
        (
            vec![at("./x.md", "t.j2")],
            "`docs[0].path` `./x.md` is not relative to the root",
        ),
        (
            vec![at("docs//a.md", "t.j2")],
            "`docs[0].path` `docs//a.md` is not relative to the root",
        ),
        (
            vec![at("docs/./a.md", "t.j2")],
            "`docs[0].path` `docs/./a.md` is not relative to the root",
        ),
        (
            vec![at("lighthouse.toml/", "t.j2")],
            "`docs[0].path` `lighthouse.toml/` is not relative to the root",
        ),
        (
            vec![at("", "t.j2")],
            "`docs[0].path` `` is not relative to the root",
        ),
        (
            vec![at("x.md", "../t.j2")],
            "`docs[0].template` `../t.j2` is not relative to the root",
        ),
        (
            vec![at("lighthouse.toml", "t.j2")],
            "`docs[0].path` `lighthouse.toml` must end in `.md`",
        ),
        (
            vec![at("LIGHTHOUSE.toml", "t.j2")],
            "`docs[0].path` `LIGHTHOUSE.toml` must end in `.md`",
        ),
        (
            vec![at(".git/hooks/pre-commit", "t.j2")],
            "`docs[0].path` `.git/hooks/pre-commit` must end in `.md`",
        ),
        (
            vec![at("b.j2", "t.j2")],
            "`docs[0].path` `b.j2` must end in `.md`",
        ),
        (
            vec![at("x.md", ".git/config")],
            "`docs[0].template` `.git/config` must end in `.j2`",
        ),
        (
            vec![at("x.md", "t.md")],
            "`docs[0].template` `t.md` must end in `.j2`",
        ),
        (
            vec![at("docs/a.md", "a.j2"), at("docs/a.md", "b.j2")],
            "`docs[1].path` `docs/a.md` is written twice",
        ),
        (
            vec![at("docs/a.md", "a.j2"), at("docs/A.md", "b.j2")],
            "`docs[1].path` `docs/A.md` is written twice",
        ),
        (
            vec!["path = \"x.md\"".to_owned()],
            "missing field `template`",
        ),
    ] {
        let entries: Vec<&str> = entries.iter().map(String::as_str).collect();
        let text = error(&entries);
        assert!(text.contains(message), "{message}: {text}");
    }
}

#[test]
fn an_extended_project_gives_the_documents_to_the_project_that_is_run() {
    let mut base = shared("p/base", &[], Rules::new());
    base.spec.docs = vec![lighthouse_spec::DocSpec {
        path: "docs/base.md".to_owned(),
        template: "base.j2".to_owned(),
        packs: None,
    }];
    let projects = Projects::new([base]).unwrap();
    let config = Config::parse_inline("extends = [\"p/base\"]").unwrap();

    let inheriting = config.inheriting(&projects).unwrap();

    assert!(
        inheriting.docs().is_empty(),
        "docs belong to the project that is run"
    );
}

#[test]
fn is_relative() {
    for relative in ["a", "a/b.md", ".hidden/x"] {
        assert!(lighthouse_spec::is_relative(relative), "{relative}");
    }
    for other in [
        "", ".", "./a", "../a", "a/../b", "/a", "a/", "a//b", "a/./b",
    ] {
        assert!(!lighthouse_spec::is_relative(other), "{other}");
    }
}

#[test]
fn with_rule_params_sets_options_over_the_projects_and_enables_a_rule_it_lacks() {
    let config = Config::parse_inline(
        "[rules]\n\"p/a\" = { level = \"error\", params = { max = 1, min = 2 } }",
    )
    .unwrap()
    .with_rule_params(
        "p/a",
        Severity::Warn,
        &json!({"max": 5}).as_object().unwrap().clone(),
    )
    .with_rule_params(
        "p/b",
        Severity::Warn,
        &json!({"max": 7}).as_object().unwrap().clone(),
    );

    let rules = config
        .resolve(Path::new("x"), "text", &Projects::default())
        .unwrap();

    assert_eq!(rules["p/a"].level, Some(Severity::Error));
    assert_eq!(rules["p/a"].params["max"], 5);
    assert_eq!(rules["p/a"].params["min"], 2);
    assert_eq!(rules["p/b"].level, Some(Severity::Warn));
    assert_eq!(rules["p/b"].params["max"], 7);
}

#[test]
fn with_attribute_params_sets_params_over_the_projects() {
    let config = Config::parse_inline("[attributes.\"a/b\"]\nparams = { max = 1, min = 2 }")
        .unwrap()
        .with_attribute_params(
            &[(
                "a/b".to_owned(),
                json!({"max": 5}).as_object().unwrap().clone(),
            )]
            .into(),
        );

    let params = config
        .attribute_params(Path::new("x"), "text", &Projects::default())
        .unwrap();

    assert_eq!(params["a/b"]["max"], 5);
    assert_eq!(params["a/b"]["min"], 2);
}

#[test]
fn with_extends_adds_the_projects_the_configuration_does_not_extend_yet() {
    let base = Rules::from([("p/a".to_owned(), rule(Some(Severity::Warn), &[]))]);
    let projects = Projects::new([shared("p/base", &[], base)]).unwrap();
    let config = Config::parse_inline("extends = [\"p/base\"]")
        .unwrap()
        .with_extends(&["p/base".to_owned()]);

    assert_eq!(config.extends(), ["p/base"]);
    let alone = Config::parse_inline("").unwrap();
    assert!(
        alone
            .resolve(Path::new("x"), "text", &projects)
            .unwrap()
            .is_empty()
    );
    let extended = alone.with_extends(&["p/base".to_owned()]);
    let rules = extended.resolve(Path::new("x"), "text", &projects).unwrap();
    assert_eq!(rules["p/a"].level, Some(Severity::Warn));
}

#[test]
fn with_rule_params_wins_over_an_override_of_the_project() {
    let config = Config::parse_inline("[rules]\n\"p/a\" = \"warn\"\n[[overrides]]\nfiles = [\"*.txt\"]\nrules = { \"p/a\" = { level = \"warn\", params = { max = 1 } } }")
        .unwrap()
        .with_rule_params("p/a", Severity::Warn, &json!({"max": 5}).as_object().unwrap().clone());

    let rules = config
        .resolve(Path::new("a.txt"), "text", &Projects::default())
        .unwrap();

    assert_eq!(rules["p/a"].params["max"], 5);
}

#[test]
fn with_rule_params_keeps_the_keys_of_an_object_option_it_does_not_set() {
    let config = Config::parse_inline(
        "[rules]\n\"p/a\" = { level = \"warn\", params = { max = { default = 5, test = -1 } } }",
    )
    .unwrap()
    .with_rule_params(
        "p/a",
        Severity::Warn,
        &json!({"max": {"default": 8}}).as_object().unwrap().clone(),
    );

    let rules = config
        .resolve(Path::new("x"), "text", &Projects::default())
        .unwrap();

    assert_eq!(
        rules["p/a"].params["max"],
        json!({"default": 8, "test": -1})
    );
}
