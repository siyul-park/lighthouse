//! The natives of the registry: what an environment holds, and what a
//! definition and a language set say.

use std::collections::BTreeSet;

use lighthouse_spec::{
    AttributeSubject, Definition, Env, Languages, Native, NativeKind, NativeSpec, Observer,
};

fn native(field: &str) -> Native {
    Native {
        subject: AttributeSubject::File,
        field: field.to_owned(),
        description: "the size".to_owned(),
        schema: serde_json::json!({ "type": "integer" }),
        kind: NativeKind::Observation,
        measured: None,
        version: 1,
        capability: None,
        languages: Languages::All,
        citation: "none".to_owned(),
        by: Observer::Host,
    }
}

#[test]
fn a_manifest_states_the_kind_of_each_of_its_natives() {
    let declared = |kind: Option<&str>| {
        let mut value = serde_json::json!({
            "subject": "file",
            "field": "size",
            "description": "the size",
            "schema": { "type": "integer" },
            "citation": "the fixture",
        });
        if let Some(kind) = kind {
            value["kind"] = kind.into();
        }
        serde_json::from_value::<NativeSpec>(value)
    };

    let missing = declared(None).unwrap_err().to_string();
    let natives = NativeSpec::natives(&[declared(Some("measure")).unwrap()], "p", &[]).unwrap();

    assert!(missing.contains("missing field `kind`"), "{missing}");
    assert_eq!(natives[0].kind, NativeKind::Measure);
}

#[test]
fn an_environment_holds_the_natives_it_is_given_and_the_standard_one_none() {
    assert!(Env::standard().unwrap().natives().is_empty());
    let env = Env::standard().unwrap().with_natives(vec![native("size")]);
    assert_eq!(env.natives(), [native("size")]);
}

#[test]
fn a_definition_names_the_field_of_its_subject_and_says_what_it_is() {
    let definition = Definition::Native(native("size"));
    assert_eq!(definition.subject(), AttributeSubject::File);
    assert_eq!(definition.field(), "size");
    assert_eq!(definition.description(), "the size");
}

#[test]
fn a_set_of_languages_includes_only_its_members_and_all_includes_every_one() {
    let only = Languages::Only(BTreeSet::from(["go".to_owned()]));
    assert!(only.includes("go") && !only.includes("rust"));
    assert!(Languages::All.includes("rust"));
}

#[test]
fn the_version_of_a_native_a_rule_reads_moves_its_check_revision_and_not_its_meaning() {
    use lighthouse_spec::Catalog;
    use lighthouse_test_support::catalog::rule_with;

    let check = "  check:
    type: cel
    where: 'request.file.lines > 1'
    message: m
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
    let env = lighthouse_test_support::cel();
    let bumped = |name: &str| {
        let natives = env
            .natives()
            .iter()
            .cloned()
            .map(|mut n| {
                n.version += u32::from(n.subject == AttributeSubject::File && n.field == name);
                n
            })
            .collect();
        let env = env.clone().with_natives(natives);
        Catalog::from_files(rule_with(check), &env).unwrap()
    };
    let (before, read, other) = (bumped("none"), bumped("lines"), bumped("path"));
    let (before, read, other) = (
        before.rule("p/a").unwrap(),
        read.rule("p/a").unwrap(),
        other.rule("p/a").unwrap(),
    );

    assert_ne!(before.check_revision(None), read.check_revision(None));
    assert_eq!(before.check_revision(None), other.check_revision(None));
    assert_eq!(before.meaning_version(), read.meaning_version());
}

#[test]
fn a_local_rule_is_checked_against_the_attributes_of_the_packs_when_it_overlays_them() {
    use lighthouse_spec::Catalog;
    use lighthouse_test_support::catalog::rule_with;

    let check = "  check:
    type: cel
    where: 'request.file.nosuch > 1'
    message: m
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
    let local = |text: &str| {
        let files = rule_with(text)
            .into_iter()
            .filter(|(path, _)| !path.ends_with("pack.yaml"))
            .map(|(path, body)| {
                (
                    path.replace("p/", "").to_owned(),
                    body.replace("p/a", "local/a"),
                )
            })
            .collect();
        Catalog::from_local(files, &lighthouse_test_support::cel())
    };
    // On its own the layer cannot tell what the packs below define.
    let layer = local(check).unwrap();
    let error = Catalog::overlay(lighthouse_test_support::bundled(), &layer)
        .unwrap_err()
        .to_string();
    assert!(error.contains("reads `nosuch`"), "{error}");
}

#[test]
fn a_rule_needs_what_its_provider_must_do_for_the_natives_it_reads_to_exist() {
    use lighthouse_model::ucm::{Capability, Requirement};
    use lighthouse_spec::Catalog;
    use lighthouse_test_support::catalog::rule_with;

    let check = |read: &str| {
        format!(
            "  check:
    type: cel
    where: 'request.file.{read} > 1'
    message: m
  examples:
    - name: bad
      language: go
      kind: invalid
      files: [{{ path: a.go, body: 'package a' }}]
      expect: [{{ line: 1 }}]
    - name: good
      language: go
      kind: valid
      files: [{{ path: a.go, body: 'package a' }}]
"
        )
    };
    let env = lighthouse_test_support::cel();
    let natives = env
        .natives()
        .iter()
        .cloned()
        .map(|mut n| {
            if n.subject == AttributeSubject::File && n.field == "lines" {
                n.capability = Some(Capability::Extent);
            }
            n
        })
        .collect();
    let env = env.with_natives(natives);
    let needs = |read: &str| {
        let catalog = Catalog::from_files(rule_with(&check(read)), &env).unwrap();
        let rule = catalog.rule("p/a").unwrap();
        (
            rule.check_requirements(Some("go"), None)
                .contains(&Requirement::Capability(Capability::Extent)),
            rule.check_requirements(None, None)
                .contains(&Requirement::Capability(Capability::Extent)),
            rule.fix_requirements(None, None)
                .contains(&Requirement::Capability(Capability::Extent)),
        )
    };

    assert_eq!(needs("lines"), (true, true, false));
    assert_eq!(needs("path"), (false, false, false));
}

/// An attribute that reads a native for one language only does not ask it of
/// the providers of the others.
#[test]
fn a_rule_needs_of_each_language_what_its_attributes_read_there() {
    use lighthouse_model::ucm::{Capability, Requirement};
    use lighthouse_spec::Catalog;
    use lighthouse_test_support::catalog::rule_with;

    let check = "  check:
    type: cel
    select: file
    where: object.long
    message: m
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
    let attribute = "apiVersion: lighthouse/v1alpha1
kind: Attribute
metadata: { name: p/long }
spec:
  subject: file
  field: long
  description: Whether the file is long.
  value: { type: cel, expression: 'false' }
  languages:
    go:
      value: { type: cel, expression: 'object.lines > 1' }
";
    let env = lighthouse_test_support::cel();
    let natives = env
        .natives()
        .iter()
        .cloned()
        .map(|mut n| {
            if n.subject == AttributeSubject::File && n.field == "lines" {
                n.capability = Some(Capability::Extent);
            }
            n
        })
        .collect();
    let env = env.with_natives(natives);
    let mut files = rule_with(check);
    files.insert("p/s/long.yaml".to_owned(), attribute.to_owned());
    let catalog = Catalog::from_files(files, &env).unwrap();
    let rule = catalog.rule("p/a").unwrap();
    let needs = |language| {
        rule.check_requirements(language, None)
            .contains(&Requirement::Capability(Capability::Extent))
    };

    assert_eq!(
        (needs(Some("go")), needs(Some("rust")), needs(None)),
        (true, false, true)
    );
}

#[test]
fn fix_capabilities_follow_what_the_fix_reads_and_the_check_ones_what_the_check_reads() {
    use lighthouse_model::ucm::{Capability, Requirement};
    use lighthouse_spec::Catalog;
    use lighthouse_test_support::catalog::rule_with;

    let rule = |check: &str, edit: &str| {
        format!(
            "  check:
    type: cel
    select: file
    where: '{check}'
    message: m
  fix:
    safety: safe
    type: cel
    edits: \"[replace(request.finding.span, string({edit}))]\"
  examples:
    - name: bad
      language: go
      kind: invalid
      files: [{{ path: a.go, body: 'package a' }}]
      expect: [{{ line: 1 }}]
      fixed: [{{ path: a.go, body: 'b' }}]
    - name: good
      language: go
      kind: valid
      files: [{{ path: a.go, body: 'package b' }}]
"
        )
    };
    let env = lighthouse_test_support::cel();
    let natives = env
        .natives()
        .iter()
        .cloned()
        .map(|mut n| {
            if n.subject == AttributeSubject::File && n.field == "lines" {
                n.capability = Some(Capability::Extent);
            }
            n
        })
        .collect();
    let env = env.with_natives(natives);
    let needs = |check: &str, edit: &str| {
        let catalog = Catalog::from_files(rule_with(&rule(check, edit)), &env).unwrap();
        let rule = catalog.rule("p/a").unwrap();
        (
            rule.check_requirements(None, None)
                .contains(&Requirement::Capability(Capability::Extent)),
            rule.fix_requirements(None, None)
                .contains(&Requirement::Capability(Capability::Extent)),
        )
    };

    let catalog =
        Catalog::from_files(rule_with(&rule("true", "request.file.lines")), &env).unwrap();
    let uses = catalog.rule("p/a").unwrap().attribute_use();
    assert_eq!(uses.fix_capabilities(), [Capability::Extent]);
    assert!(uses.capabilities().is_empty());
    assert_eq!(needs("true", "request.file.lines"), (false, true));
    assert_eq!(
        needs("object.lines > 1", "request.file.path"),
        (true, false)
    );
    assert_eq!(
        needs("object.lines > 1", "request.file.lines"),
        (true, true)
    );
}

#[test]
fn a_catalog_says_what_a_rule_reads_that_a_language_has_not() {
    use lighthouse_spec::Catalog;
    use lighthouse_test_support::catalog::rule_with;

    let check = "  check:
    type: cel
    where: 'size(request.file.blocks) > 1'
    message: m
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
    let catalog = Catalog::from_files(rule_with(check), &lighthouse_test_support::cel()).unwrap();
    let rule = catalog.rule("p/a").unwrap();

    assert_eq!(catalog.may_not_apply(rule, "rust"), ["file.blocks"]);
    assert!(catalog.may_not_apply(rule, "go").is_empty());
}

#[test]
fn a_command_line_that_names_an_attribute_of_the_file_reads_a_native_that_is_text() {
    use lighthouse_spec::Catalog;
    use lighthouse_test_support::catalog::rule_with;

    let command = |hole: &str| {
        format!(
            "  check:
    type: command
    command: [tool, \"{{{{ request.file.{hole} }}}}\"]
    stdin: file
  examples:
    - name: bad
      language: go
      kind: invalid
      files: [{{ path: a.go, body: 'package a' }}]
      expect: [{{ line: 1 }}]
    - name: good
      language: go
      kind: valid
      files: [{{ path: a.go, body: 'package a' }}]
"
        )
    };
    let env = lighthouse_test_support::cel();
    let load = |hole: &str| Catalog::from_files(rule_with(&command(hole)), &env);

    let stem = load("edition");
    assert!(stem.is_ok(), "{:?}", stem.err().map(|e| e.to_string()));
    let typo = load("typo").map(|_| ()).unwrap_err().to_string();
    assert!(typo.contains("request.file.typo"), "{typo}");
    let catalog = load("edition").unwrap();
    assert_eq!(
        catalog.rule("p/a").unwrap().attribute_use().holes(),
        ["edition"]
    );
    assert!(
        load("syntactic").is_err(),
        "a native whose value is no text"
    );
}

/// What loading a local rule that selects a symbol and judges it with `condition`
/// says, over the bundled packs.
fn symbol_rule(condition: &str) -> Result<(), String> {
    use lighthouse_spec::Catalog;
    use lighthouse_test_support::catalog::rule_with;

    let check = format!(
        "  check:
    type: cel
    select: symbol
    where: \"{condition}\"
    message: m
  examples:
    - name: bad
      language: go
      kind: invalid
      files: [{{ path: a.go, body: 'package a' }}]
      expect: [{{ line: 1 }}]
    - name: good
      language: go
      kind: valid
      files: [{{ path: a.go, body: 'package a' }}]
"
    );
    let files = rule_with(&check)
        .into_iter()
        .filter(|(path, _)| !path.ends_with("pack.yaml"))
        .map(|(path, body)| {
            (
                path.replace("p/", "").to_owned(),
                body.replace("p/a", "local/a"),
            )
        })
        .collect();
    let layer =
        Catalog::from_local(files, &lighthouse_test_support::cel()).map_err(|e| e.to_string())?;
    Catalog::overlay(lighthouse_test_support::bundled(), &layer)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[test]
fn a_field_an_object_native_does_not_list_is_not_declared() {
    symbol_rule("object.metrics.lines > 1").unwrap();
    let error = symbol_rule("object.metrics.typo > 1").unwrap_err();
    assert!(
        error.contains("field `typo` of `symbol.metrics` is not declared"),
        "{error}"
    );
}

#[test]
fn a_field_of_a_related_node_is_one_of_its_subject_at_any_depth() {
    symbol_rule("object.callers.exists(c, c.name == 'x')").unwrap();
    symbol_rule("object.callers.exists(c, c.callers.exists(d, d.name == 'x'))").unwrap();
    let one = symbol_rule("object.callers.exists(c, c.typo == 1)").unwrap_err();
    assert!(
        one.contains("reads `typo`, which no native or attribute defines for `symbol`"),
        "{one}"
    );
    let two =
        symbol_rule("object.callers.exists(c, c.callers.exists(d, d.typo == 1))").unwrap_err();
    assert!(two.contains("reads `typo`"), "{two}");
}

#[test]
fn a_field_of_a_node_reached_through_an_owner_a_filter_or_an_index_is_checked() {
    symbol_rule("object.owner != null && object.owner.members.exists(m, m.name == 'x')").unwrap();
    let owner = symbol_rule("object.owner != null && object.owner.typo == 1").unwrap_err();
    assert!(owner.contains("reads `typo`"), "{owner}");
    let filter =
        symbol_rule("object.members.filter(m, m.kind == 'x').exists(m, m.typo == 1)").unwrap_err();
    assert!(filter.contains("reads `typo`"), "{filter}");
    let index = symbol_rule("object.callers[0].typo == 1").unwrap_err();
    assert!(index.contains("reads `typo`"), "{index}");
}

#[test]
fn what_is_not_known_to_be_a_node_is_not_checked() {
    // A map literal, the value of a map, and what a mapped list holds have no
    // schema: a read of them is data.
    symbol_rule("{'a': 1}.blocks > 0").unwrap();
    symbol_rule("object.callers.map(c, {'a': c.name}).exists(e, e.a == 'x')").unwrap();
}

#[test]
fn relations_are_the_names_a_value_holds_nodes_under() {
    let relations = |schema: serde_json::Value| {
        let found = Native {
            schema,
            ..native("near")
        };
        found
            .relations(AttributeSubject::Symbol)
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let node = serde_json::json!({ "$ref": "#/$defs/symbol" });
    let nullable = serde_json::json!({ "oneOf": [node, { "type": "null" }] });

    for schema in [
        node.clone(),
        serde_json::json!({ "type": "array", "items": node }),
        nullable.clone(),
    ] {
        assert_eq!(relations(schema), ["near"]);
    }
    assert_eq!(
        relations(serde_json::json!({ "type": "array", "items": {
            "type": "object", "properties": { "id": { "type": "string" }, "definition": nullable }
        } })),
        ["definition"]
    );
    assert!(relations(serde_json::json!({ "type": "object", "properties": {} })).is_empty());
    assert!(relations(serde_json::json!({ "type": "string" })).is_empty());
}

#[test]
fn a_credited_test_is_its_id_and_whether_it_is_syntactic() {
    symbol_rule("object.tests.exists(t, !t.syntactic && t.id != '')").unwrap();

    let error = symbol_rule("object.tests.exists(t, t.match == 'exact')").unwrap_err();

    assert!(
        error.contains("field `match` of `symbol.tests` is not declared"),
        "{error}"
    );
}
