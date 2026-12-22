//! The rules a rule must satisfy to enter the catalog.

use lighthouse_spec::{Catalog, Rule};
use lighthouse_test_support::catalog::*;
use serde_json::{Map, json};

#[test]
fn a_uid_is_a_uuid_v4_and_belongs_to_one_rule() {
    let with_uid = |id: &str, uid: &str| {
        rule(id, SPEC).replace(
            &format!("  name: {id}\n"),
            &format!("  name: {id}\n  uid: {uid}\n"),
        )
    };
    let uid = "5d6b1c1e-2b0e-4a43-9a3e-0f1b6f5d2a11";
    rejected(
        with("p/s/a.yaml", &with_uid("p/a", "not-a-uuid")),
        "not a lowercase UUID v4",
    );
    rejected(
        with(
            "p/s/a.yaml",
            &with_uid("p/a", "5D6B1C1E-2B0E-4A43-9A3E-0F1B6F5D2A11"),
        ),
        "not a lowercase UUID v4",
    );
    let mut twice = files(&[
        ("p/pack.yaml", pack("p", &[("s", &["a", "b"])])),
        ("p/s/a.yaml", with_uid("p/a", uid)),
        ("p/s/b.yaml", with_uid("p/b", uid)),
    ]);
    rejected(twice.clone(), "is also the uid of `p/a`");
    twice.insert(
        "p/s/b.yaml".to_owned(),
        with_uid("p/b", "0b0c5d8e-77d1-4f0f-8b61-6a4d2e9c3f10"),
    );
    assert!(Catalog::from_files(twice, &lighthouse_test_support::cel()).is_ok());
}

const EXAMPLE_PAIR: &str = "  examples:
    - name: bad
      language: go
      kind: invalid
      files: [{ path: a.go, body: x }]
      expect: [{ line: 1 }]
    - name: good
      language: go
      kind: valid
      files: [{ path: a.go, body: y }]
";

fn rejected(files: Files, needle: &str) {
    let err = Catalog::from_files(files, &lighthouse_test_support::cel()).unwrap_err();
    assert!(
        err.to_string().contains(needle),
        "{err} should mention {needle}"
    );
}

fn swap(from: &str, to: &str) -> Files {
    with("p/s/a.yaml", &rule("p/a", &SPEC.replace(from, to)))
}

#[test]
fn minimal_catalog_loads() {
    let catalog = Catalog::from_files(base(), &lighthouse_test_support::cel()).unwrap();
    assert_eq!(catalog.rule("p/a").unwrap().severity, None);
}

#[test]
fn identity_comes_from_metadata_not_from_where_the_file_lies() {
    let mut files = base();
    let text = files.remove("p/s/a.yaml").unwrap();
    files.insert("anywhere/at/all/renamed.yaml".to_owned(), text);
    let catalog = Catalog::from_files(files, &lighthouse_test_support::cel()).unwrap();
    assert_eq!(catalog.rule("p/a").unwrap().id(), "p/a");
}

#[test]
fn ids_must_be_unique() {
    let mut files = base();
    files.insert("p/s/copy.yaml".to_owned(), rule("p/a", SPEC));
    rejected(files, "defined twice");
}

#[test]
fn rule_subjects_are_enforced() {
    let severity_without_check = format!("{SPEC}{CHECKED_SPEC}");
    rejected(
        with("p/s/a.yaml", &rule("p/a", &severity_without_check)),
        "no `severity`",
    );
    let check_without_severity = format!(
        "{SPEC}  check:\n    type: cel\n    select: file\n    where: 'true'\n    message: m\n"
    );
    rejected(
        with("p/s/a.yaml", &rule("p/a", &check_without_severity)),
        "needs a `severity`",
    );
    rejected(swap("MUST", "must"), "MUST, SHOULD or MAY");
    rejected(swap("context: i", "context: ' '"), "context");
    let no_examples = "  severity: error\n  check:\n    type: cel\n    select: file\n    where: 'true'\n    message: m\n";
    rejected(
        with("p/s/a.yaml", &rule("p/a", &format!("{SPEC}{no_examples}"))),
        "valid and an invalid example",
    );
    rejected(
        swap("title: A\n", "title: A\n  nonsense: 1\n"),
        "unknown field",
    );
}

#[test]
fn checked_rules_need_a_valid_and_an_invalid_example() {
    let checked = "  check:\n    type: cel\n    select: file\n    where: 'true'\n    message: m\n";
    rejected(rule_with(checked), "valid and an invalid example");
    Catalog::from_files(
        rule_with(&format!("{checked}{EXAMPLE_PAIR}")),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    let judged = "  severity: info\n  check:\n    type: model\n";
    Catalog::from_files(
        with("p/s/a.yaml", &rule("p/a", &format!("{SPEC}{judged}"))),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
}

#[test]
fn a_cel_check_must_compile_and_select_what_the_scope_runs_over() {
    let cel = |select: &str, condition: &str| {
        format!(
            "  check:\n    type: cel\n    select: {select}\n    where: \"{condition}\"\n    message: m\n{EXAMPLE_PAIR}"
        )
    };
    Catalog::from_files(
        rule_with(&cel("file", "true")),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    rejected(rule_with(&cel("file", "1 +")), "check where");
    rejected(
        rule_with(&cel("file", "object.path.matches('a')")),
        "regex.matches",
    );
    Catalog::from_files(
        rule_with(&cel("file", "regex.matches(object.path, 'a')")),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    rejected(rule_with(&cel("module", "true")), "cannot run over");
    rejected(
        rule_with(&format!(
            "  check:\n    type: cel\n    select: file\n    where: 'true'\n    message: '{{{{ 1 + }}}}'\n{EXAMPLE_PAIR}"
        )),
        "check message",
    );
    rejected(
        rule_with("  check:\n    type: python\n    code: x\n"),
        "expected cel, command or model",
    );
}

#[test]
fn at_most_one_canonical_example_per_language_and_kind() {
    let example = |name: &str, language: &str, canonical: bool| {
        format!(
            "    - name: {name}\n      language: {language}\n      kind: valid\n      canonical: {canonical}\n      files: [{{ path: a, body: x }}]\n"
        )
    };
    let one = format!(
        "  examples:\n{}{}",
        example("a", "go", true),
        example("b", "rust", true)
    );
    Catalog::from_files(rule_with(&one), &lighthouse_test_support::cel()).unwrap();
    let two = format!(
        "  examples:\n{}{}",
        example("a", "go", true),
        example("b", "go", true)
    );
    rejected(rule_with(&two), "more than one canonical");
    let marked_once = format!(
        "  examples:\n{}{}",
        example("a", "go", true),
        example("b", "go", false)
    );
    Catalog::from_files(rule_with(&marked_once), &lighthouse_test_support::cel()).unwrap();
}

#[test]
fn example_rules_are_enforced() {
    let file = |extra: &str| {
        format!("  examples:\n    - name: e\n      language: go\n      kind: valid\n{extra}")
    };
    rejected(rule_with(&file("      files: []\n")), "no files");
    rejected(
        rule_with(&file(
            "      files: [{ path: a, body: x }]\n      expect: [{ line: 1 }]\n",
        )),
        "expects no diagnostics",
    );
    rejected(
        rule_with(&file(
            "      files: [{ path: a, body: x }, { path: a, body: y }]\n",
        )),
        "repeated",
    );
    rejected(
        rule_with(&file(
            "      files: [{ path: a, body: x }]\n      params: { nope: 1 }\n",
        )),
        "unknown option",
    );
    rejected(
        rule_with(&file("      files: [{ path: a }]\n")),
        "exactly one of",
    );
    rejected(
        rule_with(&file("      files: [{ path: a, body: x, source: y }]\n")),
        "exactly one of",
    );
}

#[test]
fn example_sources_resolve_next_to_the_rule_file() {
    let example = "  examples:\n    - name: e\n      language: go\n      kind: valid\n      files: [{ path: a.go, source: examples/a.go }]\n";
    rejected(rule_with(example), "does not exist");
    let mut files = rule_with(example);
    files.insert("p/s/examples/a.go".into(), "package a\n".into());
    let catalog = Catalog::from_files(files, &lighthouse_test_support::cel()).unwrap();
    assert_eq!(
        catalog.rule("p/a").unwrap().examples[0].files[0].text(),
        "package a\n"
    );
    for source in ["../a.go", "./examples/a.go"] {
        rejected(
            rule_with(&example.replace("examples/a.go", source)),
            "escapes",
        );
    }
    let mut files = rule_with(&example.replace("path: a.go", "path: .//a.go"));
    files.insert("p/s/examples/a.go".into(), "package a\n".into());
    rejected(files, "plain relative path");
}

fn options(kind: &str, default: &str, per_language: &str) -> String {
    format!(
        "  params:\n    properties:\n      max:\n        type: {kind}\n        default: {default}\n        description: d\n    additionalProperties: false\n{per_language}"
    )
}

#[test]
fn an_abstain_on_a_module_select_is_refused() {
    let spec = SPEC.replace("subject: file", "subject: module");
    let check = "  severity: info\n  check:\n    type: cel\n    select: module\n    where: 'false'\n    abstain: 'object.lines < 600'\n    message: m\n";
    rejected(
        with(
            "p/s/a.yaml",
            &rule("p/a", &format!("{spec}{check}{EXAMPLE_PAIR}")),
        ),
        "a model cannot judge `module`",
    );
}

#[test]
fn an_invalid_example_without_expect_is_refused() {
    let unexpecting = "  severity: info\n  check:\n    type: cel\n    select: file\n    where: 'true'\n    message: m\n  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{ path: a.txt, body: x }]\n    - name: good\n      language: text\n      kind: valid\n      files: [{ path: a.txt, body: y }]\n";
    rejected(
        with("p/s/a.yaml", &rule("p/a", &format!("{SPEC}{unexpecting}"))),
        "an invalid example expects at least one diagnostic",
    );
}

#[test]
fn an_expect_names_a_file_of_its_example() {
    let at = |path: &str| {
        format!(
            "  severity: info\n  check:\n    type: cel\n    select: file\n    where: 'true'\n    message: m\n  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{{ path: a.txt, body: x }}]\n      expect: [{{ line: 1, path: {path} }}]\n    - name: good\n      language: text\n      kind: valid\n      files: [{{ path: a.txt, body: y }}]\n"
        )
    };
    Catalog::from_files(
        with(
            "p/s/a.yaml",
            &rule("p/a", &format!("{SPEC}{}", at("a.txt"))),
        ),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    rejected(
        with(
            "p/s/a.yaml",
            &rule("p/a", &format!("{SPEC}{}", at("b.txt"))),
        ),
        "expects a diagnostic in `b.txt`, which is not a file of the example",
    );
}

#[test]
fn an_expect_of_a_multi_file_example_names_its_file() {
    let two = |expect: &str| {
        format!(
            "  severity: info\n  check:\n    type: cel\n    select: file\n    where: 'true'\n    message: m\n  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{{ path: a.txt, body: x }}, {{ path: b.txt, body: x }}]\n      expect: [{expect}]\n    - name: good\n      language: text\n      kind: valid\n      files: [{{ path: a.txt, body: y }}]\n"
        )
    };
    Catalog::from_files(
        with(
            "p/s/a.yaml",
            &rule("p/a", &format!("{SPEC}{}", two("{ line: 1, path: a.txt }"))),
        ),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    rejected(
        with(
            "p/s/a.yaml",
            &rule("p/a", &format!("{SPEC}{}", two("{ line: 1 }"))),
        ),
        "an example of several files names the file of each expected line",
    );
}

#[test]
fn a_param_key_is_snake_case_words() {
    let keyed = |key: &str| options("integer", "1", "").replace("max:", &format!("{key}:"));
    for key in ["max_words", "utf8", "max"] {
        Catalog::from_files(rule_with(&keyed(key)), &lighthouse_test_support::cel()).unwrap();
    }
    for key in ["maxWords", "Max", "step_1", "a__b", "_a"] {
        let files = rule_with(&keyed(key));
        let error = Catalog::from_files(files, &lighthouse_test_support::cel())
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("p/a")
                && error.contains(&format!("`{key}`"))
                && error.contains("snake_case"),
            "{key}: {error}"
        );
    }
}

#[test]
fn a_variable_name_is_snake_case_words() {
    let variables = |name: &str| {
        format!(
            "  check:\n    type: cel\n    select: file\n    variables:\n      - {{ name: {name}, expression: '1' }}\n    where: 'true'\n    message: m\n{EXAMPLE_PAIR}"
        )
    };
    for name in ["owner_count", "utf8"] {
        Catalog::from_files(rule_with(&variables(name)), &lighthouse_test_support::cel()).unwrap();
    }
    for name in ["ownerCount", "step_1", "a__b", "_a"] {
        let error =
            Catalog::from_files(rule_with(&variables(name)), &lighthouse_test_support::cel())
                .unwrap_err()
                .to_string();
        assert!(
            error.contains(&format!("`{name}`")) && error.contains("snake_case"),
            "{name}: {error}"
        );
    }
}

#[test]
fn option_values_match_their_type() {
    Catalog::from_files(
        rule_with(&options("integer", "1", "")),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    Catalog::from_files(
        rule_with(&options("array", "[a]", "")),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    rejected(rule_with(&options("integer", "one", "")), "not an integer");
    rejected(
        rule_with(&options(
            "integer",
            "1",
            "  languages:\n    go:\n      params: { max: true }\n",
        )),
        "not an integer",
    );
    rejected(
        rule_with(&options(
            "integer",
            "1",
            "  languages:\n    go:\n      params: { mx: 2 }\n",
        )),
        "unknown option `mx`",
    );
    rejected(
        rule_with(&options("integer", "1", "").replace("false", "true")),
        "additionalProperties",
    );
    rejected(
        rule_with(&options("integer", "1", "").replace("description: d", "description: ''")),
        "needs a description",
    );
}

const LIMIT_OPTION: &str = "  params:\n    properties:\n      max:\n        $ref: '#/$defs/limit'\n        default: 3\n        description: d\n    additionalProperties: false\n";

fn limit_rule() -> Rule {
    Catalog::from_files(rule_with(LIMIT_OPTION), &lighthouse_test_support::cel())
        .unwrap()
        .rule("p/a")
        .unwrap()
        .clone()
}

#[test]
fn a_limit_is_an_integer_or_an_object_of_integers() {
    let rule = limit_rule();
    let max = |v| Map::from_iter([("max".to_owned(), v)]);
    for ok in [
        json!(-1),
        json!(0),
        json!(7),
        json!({}),
        json!({ "default": 6, "constructor": 7, "test": -1 }),
        json!({ "default": -1, "function": 3 }),
    ] {
        assert!(rule.resolve_options(&max(ok.clone()), None).is_ok(), "{ok}");
    }
    for (bad, needle) in [
        (json!(-2), "at least -1"),
        (json!("3"), "matches none of the allowed shapes"),
        (json!(null), "matches none of the allowed shapes"),
        (json!(1.5), "matches none of the allowed shapes"),
        (json!({ "default": -2 }), "at least -1"),
        (
            json!({ "default": "x" }),
            "matches none of the allowed shapes",
        ),
        (json!({ "closure": 3 }), "unknown key `closure`"),
    ] {
        let problem = rule
            .resolve_options(&max(bad.clone()), None)
            .unwrap_err()
            .to_string();
        assert!(problem.contains(needle), "{bad}: {problem}");
    }
}

#[test]
fn one_of_accepts_exactly_one_matching_shape() {
    let both = "  params:\n    properties:\n      v:\n        oneOf:\n          - { type: number }\n          - { type: integer }\n        default: 1.5\n        description: d\n    additionalProperties: false\n";
    let rule = Catalog::from_files(rule_with(both), &lighthouse_test_support::cel())
        .unwrap()
        .rule("p/a")
        .unwrap()
        .clone();
    let v = |x| Map::from_iter([("v".to_owned(), x)]);
    assert!(rule.resolve_options(&v(json!(2.5)), None).is_ok());
    let problem = rule
        .resolve_options(&v(json!(2)), None)
        .unwrap_err()
        .to_string();
    assert!(problem.contains("more than one"), "{problem}");
}

#[test]
fn every_rule_is_listed_once_in_the_pack_its_id_names() {
    let mut files = base();
    files.insert("p/s/b.yaml".into(), rule("p/b", SPEC));
    rejected(files, "`p/b` is not listed in a section of its pack `p`");
    rejected(
        with("p/pack.yaml", &pack("p", &[("s", &["a", "a"])])),
        "listed twice",
    );
    rejected(
        with("p/pack.yaml", &pack("p", &[("s", &["a", "z"])])),
        "`z` is listed in section `s` but is not defined",
    );
    rejected(
        with("p/pack.yaml", &pack("p", &[("s", &["a"]), ("s", &[])])),
        "section `s` is listed twice",
    );
    let mut orphan = base();
    orphan.insert("q/s/x.yaml".into(), rule("q/x", SPEC));
    rejected(orphan, "is not listed in a section of its pack `q`");
}

#[test]
fn files_that_are_not_documents_are_ignored() {
    let mut files = base();
    files.insert(
        "p/s/testdata/Cargo.toml".into(),
        "[package]\nname = \"x\"\n".into(),
    );
    files.insert("p/s/notes.md".into(), "# notes\n".into());
    Catalog::from_files(files, &lighthouse_test_support::cel()).unwrap();
}

#[test]
fn the_same_catalog_reads_from_json_and_toml() {
    let json = r#"{"apiVersion":"lighthouse/v1alpha1","kind":"Pack","metadata":{"name":"p"},"spec":{"title":"P","intro":"x","sections":[{"name":"s","title":"S","intro":"x","rules":["a"]}]}}"#;
    let toml = "apiVersion = \"lighthouse/v1alpha1\"\nkind = \"Rule\"\n[metadata]\nname = \"p/a\"\n[spec]\ntitle = \"A\"\ncontext = \"i\"\nrequirement = \"A MUST b.\"\n[spec.scope]\nsubject = \"file\"\n";
    let mut files = Files::new();
    files.insert("p/pack.json".into(), json.into());
    files.insert("p/s/a.toml".into(), toml.into());
    let catalog = Catalog::from_files(files, &lighthouse_test_support::cel()).unwrap();
    assert_eq!(catalog.rule("p/a").unwrap().title, "A");
}

#[test]
fn several_documents_may_share_one_yaml_file() {
    let mut files = Files::new();
    files.insert(
        "all.yaml".into(),
        format!("{}---\n{}", pack("p", &[("s", &["a"])]), rule("p/a", SPEC)),
    );
    assert_eq!(
        Catalog::from_files(files, &lighthouse_test_support::cel())
            .unwrap()
            .rules()
            .count(),
        1
    );
}

#[test]
fn sources_map_to_rules_or_carry_a_reason() {
    let cases = [
        ("- ref: d#a-1\n      text: t\n", false),
        ("- ref: d#a-1\n      text: t\n      rules: [p/zzz]\n", false),
        (
            "- ref: d#a-1\n      text: t\n      rules: [p/a]\n      omitted: x\n",
            false,
        ),
        ("- ref: d#a-1\n      text: t\n      omitted: ' '\n", false),
        ("- ref: d#a-1\n      text: t\n      rules: [p/a]\n", true),
        (
            "- ref: d#a-1\n      text: t\n      omitted: project-specific\n",
            true,
        ),
        (
            "- ref: d#a\n      text: t\n      rules: [p/a]\n    - ref: d#a\n      text: u\n      rules: [p/a]\n",
            true,
        ),
        (
            "- ref: d#a\n      text: t\n      rules: [p/a]\n    - ref: d#a\n      text: t\n      rules: [p/a]\n",
            false,
        ),
    ];
    for (sources, ok) in cases {
        let text = format!(
            "apiVersion: lighthouse/v1alpha1\nkind: SourceMap\nmetadata:\n  name: sources\nspec:\n  sources:\n    {sources}"
        );
        let files = with("sources.yaml", &text);
        assert_eq!(
            Catalog::from_files(files, &lighthouse_test_support::cel()).is_ok(),
            ok,
            "{sources}"
        );
    }
}
