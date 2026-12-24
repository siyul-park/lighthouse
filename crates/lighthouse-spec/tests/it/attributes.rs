//! The `Attribute` kind: its document, the rules the set holds to, what a
//! rule reads of it, and what that does to versions and configuration.

use lighthouse_model::API_VERSION;
use lighthouse_spec::{AttributeRef, Catalog, Config, Projects, SubjectKind};
use lighthouse_test_support::catalog::*;

/// An attribute document: `spec` is indented by two spaces.
fn attribute(id: &str, spec: &str) -> String {
    format!("apiVersion: {API_VERSION}\nkind: Attribute\nmetadata:\n  name: {id}\nspec:\n{spec}")
}

/// A file attribute `p/<name>` whose value reads `reads`.
fn file_attribute(name: &str, field: &str, expression: &str, extra: &str) -> (String, String) {
    (
        format!("p/{name}.yaml"),
        attribute(
            &format!("p/{name}"),
            &format!(
                "  subject: file\n  field: {field}\n  description: d\n{extra}  value:\n    type: cel\n    expression: '{expression}'\n"
            ),
        ),
    )
}

fn catalog(
    attributes: &[(String, String)],
    check: &str,
) -> Result<Catalog, lighthouse_spec::Error> {
    let mut files = rule_with(check);
    for (path, text) in attributes {
        files.insert(path.clone(), text.clone());
    }
    Catalog::from_files(files, &lighthouse_test_support::cel())
}

const READS_LAYOUT: &str = "  check:
    type: cel
    where: 'request.file.layout.blocks.size() > params.max'
    message: m
  params:
    properties:
      max: { type: integer, default: 1, description: d }
  examples:
    - name: bad
      language: go
      kind: invalid
      files: [{ path: a.go, body: 'package a' }]
      expect: [{ line: 1 }]
    - name: good
      language: go
      kind: valid
      files: [{ path: a.go, body: 'package a' }]
";

#[test]
fn an_attribute_that_reads_itself_or_a_circle_is_refused_and_named() {
    let direct = [file_attribute("a", "alpha", "object.alpha", "")];
    let circle = [
        file_attribute("a", "alpha", "object.beta", ""),
        file_attribute("b", "beta", "object.gamma", ""),
        file_attribute("c", "gamma", "object.alpha", ""),
    ];

    let itself = catalog(&direct, "").unwrap_err().to_string();
    let round = catalog(&circle, "").unwrap_err().to_string();

    assert!(
        itself.ends_with("`p/a`: the attribute reads itself"),
        "{itself}"
    );
    assert!(
        round.ends_with("`p/a`: attributes read each other in a circle: p/a, p/b, p/c"),
        "{round}"
    );
}

#[test]
fn a_field_is_unique_over_the_hierarchy_snake_case_and_not_reserved() {
    let symbol = |name: &str, subject: &str, field: &str| {
        (
            format!("p/{name}.yaml"),
            attribute(
                &format!("p/{name}"),
                &format!(
                    "  subject: {subject}\n  field: {field}\n  description: d\n  value: {{ type: cel, expression: 'true' }}\n"
                ),
            ),
        )
    };
    let clash = [symbol("a", "symbol", "ok"), symbol("b", "function", "ok")];
    let error = catalog(&clash, "").unwrap_err().to_string();
    assert!(error.contains("already a field"), "{error}");
    let apart = [symbol("a", "file", "ok"), symbol("b", "symbol", "ok")];
    assert!(catalog(&apart, "").is_ok());
    assert!(catalog(&[symbol("a", "file", "syntax")], "").is_ok());
    for field in ["object", "params", "request", "variables"] {
        let reserved = [symbol("a", "file", field)];
        assert!(catalog(&reserved, "").is_err(), "{field}");
    }
    // What a node has already is a native, which an attribute cannot share a
    // field with; the nodes of another subject may.
    for (subject, field) in [("symbol", "id"), ("function", "kind"), ("test", "type")] {
        let error = catalog(&[symbol("a", subject, field)], "")
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("already a native"),
            "{subject}.{field}: {error}"
        );
    }
    assert!(catalog(&[symbol("a", "file", "id")], "").is_ok());
    for field in [
        "Bad",
        "two__words",
        "trailing_",
        "9lives",
        "a-b",
        "step_1",
        "camelCase",
    ] {
        let bad = [symbol("a", "file", field)];
        assert!(catalog(&bad, "").is_err(), "{field}");
    }
    for subject in ["module", "comment", "directive"] {
        let unsupported = [symbol("a", subject, "ok")];
        let error = catalog(&unsupported, "").unwrap_err().to_string();
        assert!(
            error.contains(&format!("subject `{subject}` is not supported yet")),
            "{error}"
        );
    }
}

fn meaning_and_revision(attribute: (String, String)) -> (String, String) {
    let catalog = catalog(&[attribute], READS_LAYOUT).unwrap();
    let rule = catalog.rule("p/a").unwrap();
    (rule.meaning_version(), rule.check_revision(None))
}

#[test]
fn a_param_default_of_a_read_attribute_moves_the_meaning_and_an_expression_only_the_revision() {
    let params = |default: u32| {
        format!(
            "  params:\n    properties:\n      n: {{ type: integer, default: {default}, description: d }}\n"
        )
    };
    let base = meaning_and_revision(file_attribute("l", "layout", "{}", &params(1)));
    let default = meaning_and_revision(file_attribute("l", "layout", "{}", &params(2)));
    let expression = meaning_and_revision(file_attribute("l", "layout", "{\"b\": 1}", &params(1)));

    assert_ne!(base.0, default.0, "a default is meaning");
    assert_eq!(base.0, expression.0, "an expression is not");
    assert_ne!(base.1, expression.1, "an expression is the revision");
}

#[test]
fn a_rule_reading_no_attribute_means_and_is_revised_as_without_attributes() {
    let plain = catalog(&[], "").unwrap();
    let with = catalog(&[file_attribute("l", "layout", "{}", "")], "").unwrap();
    let (a, b) = (plain.rule("p/a").unwrap(), with.rule("p/a").unwrap());

    assert_eq!(a.meaning_version(), b.meaning_version());
    assert_eq!(a.check_revision(None), b.check_revision(None));
    assert!(b.attribute_use().refs().is_empty());
}

#[test]
fn a_rule_depends_on_the_attributes_it_reads_directly_or_through_others() {
    let chain = [
        file_attribute("l", "layout", "object.inner", ""),
        file_attribute("i", "inner", "1", ""),
    ];
    let catalog = catalog(&chain, READS_LAYOUT).unwrap();
    let uses = catalog.rule("p/a").unwrap().attribute_use();

    assert_eq!(
        uses.refs(),
        [AttributeRef {
            id: "p/l".to_owned(),
            field: "layout".to_owned(),
            subject: SubjectKind::File,
        }]
    );
    assert_eq!(uses.closure(), ["p/i", "p/l"]);
    assert!(uses.fields().contains("layout") && !uses.fields().contains("inner"));
}

fn config(text: &str) -> Config {
    Config::parse_inline(text).unwrap()
}

#[test]
fn configured_attribute_params_are_checked_and_resolve_per_file() {
    let attr = file_attribute(
        "l",
        "layout",
        "{}",
        "  params:\n    properties:\n      n: { type: integer, default: 1, description: d }\n",
    );
    let catalog = catalog(&[attr], "").unwrap();
    let projects = Projects::default();
    let ok = config(
        "[attributes.\"p/l\"]\nparams = { n = 2 }\n\n[[overrides]]\nfiles = [\"src/**\"]\n[overrides.attributes.\"p/l\"]\nparams = { n = 3 }\n",
    );
    ok.check_attributes(&projects, &catalog).unwrap();
    let at = |path: &str| {
        ok.attribute_params(std::path::Path::new(path), "go", &projects)
            .unwrap()["p/l"]["n"]
            .clone()
    };
    assert_eq!(at("main.go"), 2);
    assert_eq!(at("src/main.go"), 3);

    for (text, want) in [
        (
            "[attributes.\"p/none\"]\nparams = { n = 2 }\n",
            "no such attribute",
        ),
        (
            "[attributes.\"p/l\"]\nparams = { zzz = 2 }\n",
            "unknown param `zzz`",
        ),
        (
            "[attributes.\"p/l\"]\nparams = { n = \"x\" }\n",
            "param `n`",
        ),
    ] {
        let error = config(text)
            .check_attributes(&projects, &catalog)
            .unwrap_err()
            .to_string();
        assert!(error.contains(want), "{text}: {error}");
    }
}

#[test]
fn an_example_sets_attribute_params_that_the_attribute_declares() {
    let attr = file_attribute(
        "l",
        "layout",
        "{}",
        "  params:\n    properties:\n      n: { type: integer, default: 1, description: d }\n",
    );
    let example = |attributes: &str| {
        format!(
            "  check:\n    type: cel\n    where: 'true'\n    message: m\n  examples:\n    - name: bad\n      language: go\n      kind: invalid\n      files: [{{ path: a.go, body: 'package a' }}]\n      expect: [{{ line: 1 }}]\n      attributes: {attributes}\n    - name: good\n      language: go\n      kind: valid\n      files: [{{ path: a.go, body: 'package a' }}]\n"
        )
    };
    let ok = catalog(std::slice::from_ref(&attr), &example("{ p/l: { n: 2 } }")).unwrap();
    assert_eq!(
        ok.rule("p/a").unwrap().examples[0].attributes["p/l"]["n"],
        2
    );
    assert!(
        catalog(
            std::slice::from_ref(&attr),
            &example("{ p/none: { n: 2 } }")
        )
        .is_err()
    );
    assert!(catalog(&[attr], &example("{ p/l: { zzz: 2 } }")).is_err());
}

#[test]
fn attribute_resolve_params() {
    let attr = file_attribute(
        "l",
        "layout",
        "{}",
        "  params:\n    properties:\n      n: { type: integer, default: 1, description: d }\n  languages:\n    go:\n      params: { n: 5 }\n",
    );
    let catalog = catalog(&[attr], "").unwrap();
    let attribute = catalog.attribute("p/l").unwrap();
    let configured = serde_json::Map::from_iter([("n".to_owned(), serde_json::json!(7))]);

    assert_eq!(
        attribute.resolve_params(&Default::default(), None).unwrap()["n"],
        1
    );
    assert_eq!(
        attribute
            .resolve_params(&Default::default(), Some("go"))
            .unwrap()["n"],
        5
    );
    assert_eq!(
        attribute.resolve_params(&configured, Some("go")).unwrap()["n"],
        7
    );
    assert!(
        attribute
            .resolve_params(
                &serde_json::Map::from_iter([("x".to_owned(), serde_json::json!(1))]),
                None
            )
            .is_err()
    );
}

#[test]
fn catalog_attribute() {
    let catalog = catalog(&[file_attribute("l", "layout", "{}", "")], "").unwrap();

    assert_eq!(catalog.attribute("p/l").unwrap().field, "layout");
    assert!(catalog.attribute("p/none").is_none());
    assert_eq!(catalog.attributes().len(), 1);
}

#[test]
fn a_paramless_attribute_is_no_part_of_the_meaning_of_its_reader() {
    let read = catalog(&[file_attribute("l", "layout", "{}", "")], READS_LAYOUT).unwrap();
    let own_check = READS_LAYOUT.replace("request.file.layout.blocks.size()", "request.file.lines");
    let plain = catalog(&[], &own_check).unwrap();
    let (reader, own) = (read.rule("p/a").unwrap(), plain.rule("p/a").unwrap());

    assert_eq!(reader.meaning_version(), own.meaning_version());
    assert!(reader.attribute_use().meaning().is_none());
    assert_eq!(reader.attribute_use().closure(), ["p/l"]);
    assert_ne!(
        reader.check_revision(None),
        own.check_revision(None),
        "how it is computed is the revision"
    );
}

#[test]
fn attribute_use_meaning() {
    let params =
        "  params:\n    properties:\n      n: { type: integer, default: 1, description: d }\n";
    let attr = file_attribute("l", "layout", "{}", params);
    let read = catalog(std::slice::from_ref(&attr), READS_LAYOUT).unwrap();
    let uses = read.rule("p/a").unwrap().attribute_use();

    assert!(uses.meaning().unwrap()["p/l"]["field"] == "layout");
    assert!(
        catalog(&[attr], "")
            .unwrap()
            .rule("p/a")
            .unwrap()
            .attribute_use()
            .meaning()
            .is_none()
    );
}

#[test]
fn attribute_use_revision() {
    let read = catalog(
        &[file_attribute("l", "layout", "{\"a\": 1}", "")],
        READS_LAYOUT,
    )
    .unwrap();
    let uses = read.rule("p/a").unwrap().attribute_use();

    assert!(uses.revision().unwrap()["p/l"]["value"]["expression"] == "{\"a\": 1}");
}

#[test]
fn field_reads() {
    let cel = lighthouse_test_support::cel();
    let fields = std::collections::BTreeSet::from(["layout".to_owned()]);
    let reads = |source: &str| lighthouse_spec::field_reads(&cel.compile(source).unwrap(), &fields);
    let read = |anchor, field: &str| lighthouse_spec::FieldRead {
        anchor,
        via: Vec::new(),
        field: field.to_owned(),
    };
    use lighthouse_spec::Anchor::{Object, Other, RequestFile, RequestModule};

    let found = reads(
        "object.a == request.file.b && x.c == variables.d.e && params.f == request.rule.g && object['h'] == 1",
    );

    assert!(found.contains(&read(Object, "a")) && found.contains(&read(Object, "h")));
    assert!(found.contains(&read(RequestFile, "b")) && found.contains(&read(Other, "c")));
    for data in ["d", "e", "f", "g"] {
        assert!(!found.iter().any(|r| r.field == data), "{data}");
    }

    let module = reads("request.module.imports.exists(i, i == request.module.path)");
    assert!(module.contains(&read(RequestModule, "imports")));
    assert!(module.contains(&read(RequestModule, "path")));
    assert!(
        !module.iter().any(|r| r.anchor != RequestModule),
        "{module:?}"
    );
}

#[test]
fn a_key_looked_for_in_a_node_is_a_field_read_and_one_looked_for_in_a_list_is_not() {
    let cel = lighthouse_test_support::cel();
    let reads = |source: &str| -> Vec<String> {
        let program = cel.compile(source).unwrap();
        lighthouse_spec::field_reads(&program, &Default::default())
            .into_iter()
            .map(|r| r.field)
            .collect()
    };

    for node in [
        "'x' in object",
        "'x' in request.file",
        "'x' in request.module",
        "object.callers.exists(c, 'x' in c)",
    ] {
        assert!(reads(node).contains(&"x".to_owned()), "{node}");
    }
    for other in [
        "'x' in object.children",
        "'x' in params.kinds",
        "'x' in variables.seen",
        "cel.bind(l, object.children, 'x' in l)",
        "object.name in ['x']",
    ] {
        assert!(!reads(other).contains(&"x".to_owned()), "{other}");
    }
}

#[test]
fn what_runs_over_params_or_an_attribute_value_is_data() {
    let cel = lighthouse_test_support::cel();
    let fields = std::collections::BTreeSet::from(["layout".to_owned()]);
    let reads = |source: &str| lighthouse_spec::field_reads(&cel.compile(source).unwrap(), &fields);
    let names =
        |source: &str| -> Vec<String> { reads(source).into_iter().map(|r| r.field).collect() };

    // The element of a list of params is a value of the params.
    assert!(names("params.groups.map(g, g.layout)").is_empty());
    // So is what the value of an attribute holds, and what runs over it.
    assert!(names("request.file.layout.blocks.map(b, b.layout)").contains(&"layout".to_owned()));
    assert!(!names("request.file.layout.blocks.map(b, b.name)").contains(&"name".to_owned()));
    // An element of a list of the file is a node.
    assert!(names("request.file.symbols.map(s, s.layout)").contains(&"layout".to_owned()));
}

#[test]
fn what_a_comprehension_runs_over_is_read_outside_its_scope() {
    let cel = lighthouse_test_support::cel();
    let fields = std::collections::BTreeSet::from(["layout".to_owned()]);
    let program = cel
        .compile("request.file.symbols.map(s, s.layout.map(s, 1))")
        .unwrap();

    let found = lighthouse_spec::field_reads(&program, &fields);

    assert!(
        found.contains(&lighthouse_spec::FieldRead {
            anchor: lighthouse_spec::Anchor::RequestFile,
            via: vec!["symbols".to_owned()],
            field: "layout".to_owned(),
        }),
        "{found:?}"
    );
}

#[test]
fn scopes() {
    let program = lighthouse_test_support::cel()
        .compile("object.list.map(x, x.name)")
        .unwrap();
    let cel::common::ast::Expr::Comprehension(map) = &program.expression().expr else {
        panic!("no comprehension");
    };

    let (outside, inside) = lighthouse_spec::Origins::scopes(map);

    assert_eq!(outside, [&map.iter_range, &map.accu_init]);
    assert_eq!(inside, [&map.loop_cond, &map.loop_step, &map.result]);
}

#[test]
fn an_element_of_params_named_like_an_attribute_field_is_not_a_dependency() {
    let check = "  params:\n    properties:\n      groups: { type: array, items: { type: string }, default: [], description: d }\n  check:\n    type: cel\n    where: 'params.groups.exists(g, g.layout == 1)'\n    message: m\n  examples:\n    - name: bad\n      language: go\n      kind: invalid\n      files: [{ path: a.go, body: 'package a' }]\n      expect: [{ line: 1 }]\n    - name: good\n      language: go\n      kind: valid\n      files: [{ path: a.go, body: 'package a' }]\n";
    let catalog = catalog(&[file_attribute("l", "layout", "{}", "")], check).unwrap();

    assert!(
        catalog
            .rule("p/a")
            .unwrap()
            .attribute_use()
            .refs()
            .is_empty()
    );
}

#[test]
fn attribute_value_cel() {
    let catalog = catalog(&[file_attribute("l", "layout", "{}", "")], "").unwrap();
    let value = catalog.attribute("p/l").unwrap().value.as_ref().unwrap();

    assert_eq!(value.cel().expression, "{}");
    assert_eq!(value.name(), "cel");
}

#[test]
fn attribute_use_refs() {
    let catalog = catalog(&[file_attribute("l", "layout", "{}", "")], READS_LAYOUT).unwrap();
    let uses = catalog.rule("p/a").unwrap().attribute_use();

    assert_eq!(uses.refs().len(), 1);
    assert_eq!(
        (uses.refs()[0].id.as_str(), uses.refs()[0].field.as_str()),
        ("p/l", "layout")
    );
    assert_eq!(uses.refs()[0].subject, lighthouse_spec::SubjectKind::File);
}

#[test]
fn attribute_refs() {
    let chain = [
        file_attribute("l", "layout", "object.inner", ""),
        file_attribute("i", "inner", "1", ""),
    ];
    let catalog = catalog(&chain, "").unwrap();

    let direct = |id: &str| -> Vec<&str> {
        catalog.attribute(id).map_or_else(Vec::new, |a| {
            a.refs_in("").iter().map(|r| r.id.as_str()).collect()
        })
    };
    assert_eq!(direct("p/l"), ["p/i"]);
    assert!(direct("p/i").is_empty());
    assert!(direct("p/none").is_empty());
}

#[test]
fn a_variable_named_like_an_attribute_field_is_not_a_dependency() {
    let check = "  check:\n    type: cel\n    variables:\n      - { name: layout, expression: '1' }\n    where: 'variables.layout > 0'\n    message: m\n  examples:\n    - name: bad\n      language: go\n      kind: invalid\n      files: [{ path: a.go, body: 'package a' }]\n      expect: [{ line: 1 }]\n    - name: good\n      language: go\n      kind: valid\n      files: [{ path: a.go, body: 'package a' }]\n";
    let catalog = catalog(&[file_attribute("l", "layout", "{}", "")], check).unwrap();

    assert!(
        catalog
            .rule("p/a")
            .unwrap()
            .attribute_use()
            .refs()
            .is_empty()
    );
}

const EXAMPLES: &str = "  examples:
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

#[test]
fn identifiers_name_the_variables_the_comprehensions_and_the_calls_of_an_expression() {
    let names = lighthouse_spec::identifiers(
        &lighthouse_test_support::cel(),
        "xs.filter(x, f(x) > variables.limit)",
    );

    for name in ["f", "limit", "x", "xs"] {
        assert!(names.contains(name), "{name} in {names:?}");
    }
    assert!(lighthouse_spec::identifiers(&lighthouse_test_support::cel(), "1 +").is_empty());
}

#[test]
fn variable() {
    let check = |variable: &str| {
        format!(
            "  check:\n    type: cel\n    variables:\n      - {variable}\n    where: 'true'\n    message: m\n{EXAMPLES}"
        )
    };
    for variable in [
        "{ name: Bad, expression: '1' }",
        "{ name: object, expression: '1' }",
        "{ name: f_2, expression: '1' }",
    ] {
        assert!(catalog(&[], &check(variable)).is_err(), "{variable}");
    }
    let usable = "{ name: f2, expression: '1' }";
    assert!(catalog(&[], &check(usable)).is_ok());
}

#[test]
fn a_variable_has_no_params() {
    let rule = format!(
        "  check:\n    type: cel\n    variables:\n      - {{ name: f, params: [a], expression: '1' }}\n    where: 'true'\n    message: m\n{EXAMPLES}"
    );
    let error = catalog(&[], &rule).unwrap_err().to_string();
    assert!(error.contains("unknown field `params`"), "{error}");

    for value in [
        "  value:\n    type: cel\n    variables:\n      - { name: f, params: [a], expression: '1' }\n    expression: variables.f\n",
        "  languages:\n    rust:\n      value:\n        type: cel\n        variables:\n          - { name: f, params: [a], expression: '1' }\n        expression: variables.f\n",
    ] {
        let spec = format!("  subject: file\n  field: layout\n  description: d\n{value}");
        let files = [("p/l.yaml".to_owned(), attribute("p/l", &spec))];
        let error = catalog(&files, "").unwrap_err().to_string();
        assert!(error.contains("unknown field `params`"), "{error}");
    }
}

/// A file attribute `p/l` with no default value, valued only for rust.
fn rust_only() -> Catalog {
    let spec = "  subject: file\n  field: layout\n  description: d\n  languages:\n    rust:\n      value:\n        type: cel\n        expression: '1'\n";
    let files = [("p/l.yaml".to_owned(), attribute("p/l", spec))];
    catalog(&files, "").unwrap()
}

#[test]
fn attribute_value_in() {
    let default = catalog(&[file_attribute("l", "layout", "{}", "")], "").unwrap();
    let only = rust_only();

    assert!(default.attribute("p/l").unwrap().value_in("go").is_some());
    assert!(only.attribute("p/l").unwrap().value_in("rust").is_some());
    assert!(only.attribute("p/l").unwrap().value_in("go").is_none());
}

#[test]
fn attribute_revision_in() {
    let catalog = rust_only();
    let attribute = catalog.attribute("p/l").unwrap();

    let rust = attribute.revision_in("rust");

    assert_eq!(rust["value"]["expression"], "1");
    assert_eq!(attribute.revision_in("rust"), rust);
    assert!(attribute.revision_in("go")["value"].is_null());
}

#[test]
fn a_model_check_reads_the_attributes_its_select_names() {
    let model = "  check:
    type: model
    where: 'request.file.layout.blocks.size() > 1'
    prompt: Is it arranged?
  examples:
    - name: bad
      language: go
      kind: invalid
      files: [{ path: a.go, body: 'package a' }]
      expect: [{ line: 1 }]
    - name: good
      language: go
      kind: valid
      files: [{ path: a.go, body: 'package a' }]
";
    let catalog = catalog(&[file_attribute("l", "layout", "{}", "")], model).unwrap();

    let uses = catalog.rule("p/a").unwrap().attribute_use();

    assert_eq!(
        uses.refs(),
        [AttributeRef {
            id: "p/l".to_owned(),
            field: "layout".to_owned(),
            subject: SubjectKind::File,
        }]
    );
}

#[test]
fn a_message_that_does_not_parse_is_refused_when_the_reads_are_found() {
    let broken = READS_LAYOUT.replace("message: m", "message: '{{ never closed'");

    let error = catalog(&[file_attribute("l", "layout", "{}", "")], &broken)
        .unwrap_err()
        .to_string();

    assert!(error.contains("message"), "{error}");
}

#[test]
fn attribute_subject_is_symbol() {
    use lighthouse_spec::SubjectKind;

    assert!(SubjectKind::Symbol.is_symbol());
    assert!(SubjectKind::Function.is_symbol());
    assert!(SubjectKind::Test.is_symbol());
    assert!(!SubjectKind::File.is_symbol());
    assert!(!SubjectKind::Comment.is_symbol());
}

#[test]
fn attribute_subject_supported() {
    use lighthouse_spec::SubjectKind;

    assert!(SubjectKind::File.supported());
    assert!(SubjectKind::Test.supported());
    assert!(!SubjectKind::Comment.supported());
    assert!(!SubjectKind::Directive.supported());
}

/// A file attribute `p/l` that reads `p/i` where it has no block of its own:
/// its rust block reads nothing.
fn reading_but_in_rust() -> Vec<(String, String)> {
    let spec = "  subject: file\n  field: layout\n  description: d\n  value:\n    type: cel\n    expression: 'request.file.inner'\n  languages:\n    rust:\n      value:\n        type: cel\n        expression: '1'\n";
    vec![
        ("p/l.yaml".to_owned(), attribute("p/l", spec)),
        file_attribute("i", "inner", "1", ""),
    ]
}

#[test]
fn attribute_refs_in() {
    let catalog = catalog(&reading_but_in_rust(), "").unwrap();
    let layout = catalog.attribute("p/l").unwrap();

    assert_eq!(layout.refs_in("go").len(), 1);
    assert!(layout.refs_in("rust").is_empty());
}

#[test]
fn attribute_blocks() {
    let catalog = catalog(&reading_but_in_rust(), "").unwrap();

    let blocks = catalog.attribute("p/l").unwrap().blocks();

    assert_eq!(blocks.into_iter().collect::<Vec<_>>(), ["", "rust"]);
}

#[test]
fn attribute_use_closure_in() {
    let catalog = catalog(&reading_but_in_rust(), READS_LAYOUT).unwrap();
    let uses = catalog.rule("p/a").unwrap().attribute_use();

    assert_eq!(uses.closure_in("go"), ["p/i", "p/l"]);
    assert_eq!(uses.closure_in("rust"), ["p/l"]);
    assert_eq!(uses.closure(), ["p/i", "p/l"]);
}

#[test]
fn attribute_use_revision_in() {
    let catalog = catalog(&reading_but_in_rust(), READS_LAYOUT).unwrap();
    let uses = catalog.rule("p/a").unwrap().attribute_use();

    let (go, rust) = (
        uses.revision_in("go").unwrap(),
        uses.revision_in("rust").unwrap(),
    );

    assert!(go.get("p/i").is_some());
    assert!(
        rust.get("p/i").is_none(),
        "the rust block reads nothing else"
    );
}

#[test]
fn the_revision_of_a_rule_in_one_language_ignores_the_blocks_of_others() {
    let layout = |rust: &str| {
        let spec = format!(
            "  subject: file\n  field: layout\n  description: d\n  value:\n    type: cel\n    expression: '1'\n  languages:\n    rust:\n      value:\n        type: cel\n        expression: '{rust}'\n"
        );
        [("p/l.yaml".to_owned(), attribute("p/l", &spec))]
    };
    let (two, three) = (
        catalog(&layout("2"), READS_LAYOUT).unwrap(),
        catalog(&layout("3"), READS_LAYOUT).unwrap(),
    );
    let revision =
        |catalog: &Catalog, language| catalog.rule("p/a").unwrap().check_revision(Some(language));

    assert_eq!(revision(&two, "go"), revision(&three, "go"));
    assert_ne!(revision(&two, "rust"), revision(&three, "rust"));
    assert_ne!(
        two.rule("p/a").unwrap().check_revision(None),
        three.rule("p/a").unwrap().check_revision(None),
        "without a language, every block counts"
    );
}

/// A rule that reads nothing of its own, whose `go` check reads `layout`.
const GO_READS_LAYOUT: &str = "  check:
    type: cel
    select: file
    where: 'true'
    message: m
  languages:
    go:
      check:
        type: cel
        select: file
        where: 'request.file.layout > 0'
        message: m
    rust: {}
  examples:
    - name: bad
      language: go
      kind: invalid
      files: [{ path: a.go, body: 'package a' }]
      expect: [{ line: 1 }]
    - name: good
      language: rust
      kind: valid
      files: [{ path: a.rs, body: 'fn a() {}' }]
";

fn go_layout(expression: &str) -> Catalog {
    let spec = format!(
        "  subject: file\n  field: layout\n  description: d\n  languages:\n    go:\n      value:\n        type: cel\n        expression: '{expression}'\n"
    );
    let files = [("p/l.yaml".to_owned(), attribute("p/l", &spec))];
    catalog(&files, GO_READS_LAYOUT).unwrap()
}

#[test]
fn a_block_reads_the_attributes_of_its_own_check_only() {
    let catalog = go_layout("1");
    let uses = catalog.rule("p/a").unwrap().attribute_use();

    assert_eq!(uses.in_block("go").closure_in("go"), ["p/l"]);
    assert!(uses.in_block("rust").closure_in("rust").is_empty());
    assert_eq!(uses.closure(), ["p/l"], "the rule as a whole reads it");
}

#[test]
fn the_check_revision_of_a_language_ignores_the_attributes_only_another_block_reads() {
    let (one, two) = (go_layout("1"), go_layout("2"));
    let revision =
        |catalog: &Catalog, language| catalog.rule("p/a").unwrap().check_revision(Some(language));

    assert_eq!(revision(&one, "rust"), revision(&two, "rust"));
    assert_ne!(revision(&one, "go"), revision(&two, "go"));
}

/// A symbol rule whose own check selects `function` and whose `go` check
/// selects `symbol`, which reads no function attribute.
const SELECTS_BY_BLOCK: &str = "  check:
    type: cel
    select: function
    where: 'object.foo > 0'
    message: m
  languages:
    go:
      check:
        type: cel
        where: 'object.line > 0'
        message: m
    rust: {}
  examples:
    - name: bad
      language: go
      kind: invalid
      files: [{ path: a.go, body: 'package a' }]
      expect: [{ line: 1 }]
    - name: good
      language: rust
      kind: valid
      files: [{ path: a.rs, body: 'fn a() {}' }]
";

#[test]
fn each_block_binds_the_attributes_it_reads_to_what_it_selects() {
    let attribute = (
        "p/foo.yaml".to_owned(),
        attribute(
            "p/foo",
            "  subject: function\n  field: foo\n  description: d\n  value:\n    type: cel\n    expression: '1'\n",
        ),
    );
    let mut files = rule_with(SELECTS_BY_BLOCK);
    for text in files.values_mut() {
        *text = text.replace("subject: file", "subject: symbol");
    }
    files.insert(attribute.0, attribute.1);
    let catalog = Catalog::from_files(files, &lighthouse_test_support::cel()).unwrap();
    let uses = catalog.rule("p/a").unwrap().attribute_use();

    assert_eq!(uses.in_block("rust").closure_in("rust"), ["p/foo"]);
    assert!(
        uses.in_block("go").closure_in("go").is_empty(),
        "the go block selects symbols, which have no function attribute"
    );
    assert_eq!(
        uses.closure(),
        ["p/foo"],
        "the rule means what its blocks read"
    );
}

#[test]
fn a_read_of_a_field_nothing_defines_is_a_load_error_for_a_rule_and_an_attribute() {
    let known = [file_attribute("a", "alpha", "object.lines > 1", "")];
    assert!(catalog(&known, "").is_ok());

    let unknown = [file_attribute("a", "alpha", "object.nosuch > 1", "")];
    let error = catalog(&unknown, "").unwrap_err().to_string();
    assert!(
        error.contains("p/a: reads `nosuch`, which no native or attribute defines for `file`"),
        "{error}"
    );

    let rule = READS_LAYOUT.replace("request.file.layout.blocks.size()", "request.file.nosuch");
    let error = catalog(&[], &rule).unwrap_err().to_string();
    assert!(
        error.contains("reads `nosuch`, which no native or attribute defines for `file`"),
        "{error}"
    );
}
