use std::path::PathBuf;

use lighthouse_model::ucm::File;
use lighthouse_plugin::{HostFile, Source, Workspace};
use serde_json::json;

use super::*;

#[test]
fn sibling_source_fields_share_their_logical_document_identity() {
    let context = json!({
        "identity": {"kind": "Rule", "name": "design/no-unused-symbol"}
    });
    assert_eq!(
        named_document(&context).as_deref(),
        Some("Rule:design/no-unused-symbol")
    );
    assert_eq!(
        named_document(&json!({"identity": {"tenant": "test", "name": "example"}})).as_deref(),
        Some(r#"{"name":"example","tenant":"test"}"#)
    );
    assert_eq!(
        named_document(&json!({"document": "explicit"})).as_deref(),
        Some("explicit")
    );
    assert_eq!(named_document(&json!({})), None);
}

#[test]
fn undeclared_source_expressions_keep_edges_without_becoming_functions() {
    let host = "where: object.name != \"\"\n";
    let expression = "object.name != \"\"";
    let start = host.find(expression).unwrap();
    let file = File {
        path: PathBuf::from("rules/example.yaml"),
        language: "yaml".to_owned(),
        generated: false,
        test: false,
        attributes: Default::default(),
        ..Default::default()
    };
    let embedded = HostFile {
        file,
        text: host.to_owned(),
        regions: vec![Region {
            id: "rule-where:rules/example.yaml:0:$.where".to_owned(),
            node_pointer: "/where".to_owned(),
            provider: "cel".to_owned(),
            syntax: None,
            context: json!({"identity":{"kind":"Rule","name":"example/check"}}),
            text: expression.to_owned(),
            source_range: [start as u32, (start + expression.len()) as u32],
            text_map: Some(vec![lighthouse_plugin::TextMapSegment {
                text_range: [0, expression.len() as u32],
                source_range: [start as u32, (start + expression.len()) as u32],
            }]),
        }],
    };
    let source = Source {
        file: &embedded.file,
        text: &embedded.text,
        regions: &embedded.regions,
    };
    let indexed = run(source);
    assert!(indexed.incomplete.is_empty(), "{:?}", indexed.incomplete);
    assert!(
        indexed
            .fragments
            .iter()
            .all(|fragment| fragment.functions.is_empty())
    );
    assert!(
        indexed
            .fragments
            .iter()
            .any(|fragment| !fragment.references.is_empty())
    );
}

#[test]
fn indexes_embedded_cel_at_original_host_coordinates() {
    let host = "where: object.name != \"\"\n";
    let expression = "object.name != \"\"";
    let start = host.find(expression).unwrap();
    let file = File {
        path: PathBuf::from("rules/example.yaml"),
        language: "yaml".to_owned(),
        generated: false,
        test: false,
        attributes: Default::default(),
        ..Default::default()
    };
    let embedded = HostFile {
        file,
        text: host.to_owned(),
        regions: vec![Region {
            id: "rule-where:rules/example.yaml:0:$.where".to_owned(),
            node_pointer: "/where".to_owned(),
            provider: "cel".to_owned(),
            syntax: None,
            context: json!({"identity":{"kind":"Rule","name":"example/check"}, "declared":true}),
            text: expression.to_owned(),
            source_range: [start as u32, (start + expression.len()) as u32],
            text_map: Some(
                expression
                    .char_indices()
                    .map(|(offset, ch)| lighthouse_plugin::TextMapSegment {
                        text_range: [offset as u32, (offset + ch.len_utf8()) as u32],
                        source_range: [
                            (start + offset) as u32,
                            (start + offset + ch.len_utf8()) as u32,
                        ],
                    })
                    .collect(),
            ),
        }],
    };
    let source = Source {
        file: &embedded.file,
        text: &embedded.text,
        regions: &embedded.regions,
    };
    let indexed = run(source);
    assert!(indexed.incomplete.is_empty(), "{:?}", indexed.incomplete);
    let project = lighthouse_model::ucm::Project::merge(indexed.fragments);
    assert_eq!(project.files.len(), 1);
    assert_eq!(project.files[0].language, "yaml");
    let expression_symbol = project
        .symbols
        .iter()
        .find(|symbol| symbol.name == "where")
        .unwrap();
    let place = project
        .places
        .iter()
        .find(|place| place.symbol == expression_symbol.id)
        .unwrap();
    assert_eq!(place.span.start.line, 1);
    assert_eq!(place.span.start.col, 8);
    assert!(
        project
            .functions
            .iter()
            .any(|function| function.statements > 0)
    );

    let mut unsupported = embedded.clone();
    unsupported.regions[0].syntax = Some("sql".to_owned());
    let source = Source {
        file: &unsupported.file,
        text: &unsupported.text,
        regions: &unsupported.regions,
    };
    let indexed = run(source);
    assert!(
        indexed
            .incomplete
            .iter()
            .any(|gap| gap.reason.contains("does not support embedded syntax sql")),
        "{:?}",
        indexed.incomplete
    );
    assert!(
        indexed
            .fragments
            .iter()
            .all(|fragment| fragment.functions.is_empty()),
        "unsupported syntax must not be analyzed as direct CEL"
    );
}

#[test]
fn template_syntax_rejects_unclosed_or_unmatched_delimiters() {
    assert_eq!(template_parts("hello {{ value }}!").unwrap().len(), 1);
    assert!(template_parts("hello {{ value").is_err());
    assert!(template_parts("hello value }}").is_err());
    assert!(template_parts("{{ }}").is_err());
}

#[test]
fn a_value_variable_is_a_variable_symbol_with_a_function_summary() {
    let host = "name: hasUser\nexpression: 'true'\n";
    let expression = "true";
    let start = host.find("'true'").unwrap() + 1;
    let name_start = host.find("hasUser").unwrap();
    let file = File {
        path: PathBuf::from("rules/example.yaml"),
        language: "yaml".to_owned(),
        generated: false,
        test: false,
        attributes: Default::default(),
        ..Default::default()
    };
    let embedded = HostFile {
        file,
        text: host.to_owned(),
        regions: vec![Region {
            id: "rule-variables:rules/example.yaml:0:$.expression".to_owned(),
            node_pointer: "/expression".to_owned(),
            provider: "cel".to_owned(),
            syntax: None,
            context: json!({
                "identity": {"kind": "Rule", "name": "example/check"},
                "variable": {
                    "name": "hasUser",
                    "nameStart": name_start,
                    "nameEnd": name_start + "hasUser".len(),
                },
            }),
            text: expression.to_owned(),
            source_range: [start as u32, (start + expression.len()) as u32],
            text_map: None,
        }],
    };
    let source = Source {
        file: &embedded.file,
        text: &embedded.text,
        regions: &embedded.regions,
    };

    let indexed = run(source);

    assert!(indexed.incomplete.is_empty(), "{:?}", indexed.incomplete);
    let symbols: Vec<_> = indexed
        .fragments
        .iter()
        .flat_map(|fragment| &fragment.symbols)
        .filter(|symbol| symbol.name == "hasUser")
        .collect();
    assert_eq!(symbols.len(), 1, "{symbols:?}");
    assert_eq!(symbols[0].kind, lighthouse_model::ucm::SymbolKind::Var);
    let summaries: Vec<_> = indexed
        .fragments
        .iter()
        .flat_map(|fragment| &fragment.functions)
        .collect();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].params, 0);
    assert!(summaries[0].signature.params.is_empty());
}

const DOCUMENT: &str = "params:
  properties:
    max_words:
      description: d
field: owner_name
variables:
  - name: owner_name
    expression: 7
where: params.max_words > size(variables.owner_name) && params.max_words > 0
";

fn region(pointer: &str, text: &str, context: serde_json::Value) -> Region {
    let start = DOCUMENT.find(text).unwrap();
    Region {
        id: format!("rule:{pointer}"),
        node_pointer: pointer.to_owned(),
        provider: "cel".to_owned(),
        syntax: None,
        context,
        text: text.to_owned(),
        source_range: [start as u32, (start + text.len()) as u32],
        text_map: None,
    }
}

fn declarations() -> Answer {
    let identity = json!({"kind": "Rule", "name": "example/check"});
    let at = |text: &str| DOCUMENT.find(text).unwrap();
    let param = at("max_words:");
    let object_end = at("d\nfield") + 1;
    let field = at("owner_name");
    let variable = at("- name: owner_name") + "- name: ".len();
    let embedded = HostFile {
        file: File {
            path: PathBuf::from("rules/example.yaml"),
            language: "yaml".to_owned(),
            generated: false,
            test: false,
            attributes: Default::default(),
            ..Default::default()
        },
        text: DOCUMENT.to_owned(),
        regions: vec![
            region(
                "/params/properties/max_words",
                "d",
                json!({
                    "identity": identity,
                    "declaration": {
                        "kind": "param",
                        "name": "max_words",
                        "extentStart": param + "max_words:\n      ".len(),
                        "extentEnd": object_end,
                    },
                }),
            ),
            region(
                "/field",
                "owner_name",
                json!({
                    "identity": identity,
                    "declaration": {
                        "kind": "field",
                        "name": "owner_name",
                        "nameStart": field,
                        "nameEnd": field + "owner_name".len(),
                        "extentStart": field,
                        "extentEnd": field + "owner_name".len(),
                    },
                }),
            ),
            region(
                "/variables/0",
                "7",
                json!({
                    "identity": identity,
                    "variable": {
                        "name": "owner_name",
                        "nameStart": variable,
                        "nameEnd": variable + "owner_name".len(),
                    },
                }),
            ),
            region(
                "/where",
                "params.max_words > size(variables.owner_name) && params.max_words > 0",
                json!({"identity": identity, "declared": true}),
            ),
        ],
    };
    run(Source {
        file: &embedded.file,
        text: &embedded.text,
        regions: &embedded.regions,
    })
}

#[test]
fn a_params_key_is_a_const_symbol_at_its_key_and_an_attribute_field_a_field_symbol() {
    use lighthouse_model::ucm::SymbolKind;
    let indexed = declarations();

    let symbols: Vec<_> = indexed
        .fragments
        .iter()
        .flat_map(|fragment| fragment.symbols.iter().zip(&fragment.places))
        .collect();
    let named = |name: &str, kind| {
        symbols
            .iter()
            .filter(|(symbol, _)| symbol.name == name && symbol.kind == kind)
            .collect::<Vec<_>>()
    };
    let param = named("max_words", SymbolKind::Const);
    assert_eq!(param.len(), 1, "{symbols:?}");
    // The span is the key, on the line of `max_words:`.
    assert_eq!(
        (param[0].1.span.start.line, param[0].1.span.start.col),
        (3, 5)
    );
    assert_eq!(param[0].1.span.end.col - param[0].1.span.start.col, 9);
    assert!(param[0].1.extent.is_some());
    assert_eq!(named("owner_name", SymbolKind::Field).len(), 1);
    assert_eq!(named("owner_name", SymbolKind::Var).len(), 1);
}

#[test]
fn reads_of_params_and_variables_resolve_to_what_the_document_declares() {
    use lighthouse_model::ucm::{ReferenceKind, SymbolKind, Target};
    let indexed = declarations();

    let id_of = |name: &str, kind| {
        indexed
            .fragments
            .iter()
            .flat_map(|fragment| &fragment.symbols)
            .find(|symbol| symbol.name == name && symbol.kind == kind)
            .map(|symbol| symbol.id.as_str().to_owned())
            .unwrap()
    };
    let reads = |id: &str| {
        indexed
            .fragments
            .iter()
            .flat_map(|fragment| &fragment.references)
            .filter(|reference| {
                reference.kind == ReferenceKind::Read
                    && matches!(&reference.to, Target::Path(path) if path == id)
            })
            .count()
    };
    assert_eq!(reads(&id_of("max_words", SymbolKind::Const)), 2);
    assert_eq!(reads(&id_of("owner_name", SymbolKind::Var)), 1);
    assert_eq!(reads(&id_of("owner_name", SymbolKind::Field)), 0);
}

#[test]
fn a_param_key_is_found_before_its_value_in_block_and_flow_style() {
    let block = "max:\n  type: x";
    let at = block.find("type").unwrap();
    assert_eq!(key_before(block, at, "max"), Some((0, 3)));
    let flow = "{ \"max\": {a: 1} }";
    assert_eq!(
        key_before(flow, flow.find("{a").unwrap(), "max"),
        Some((3, 6))
    );
    assert_eq!(key_before("min: 1", 5, "max"), None);
}

#[test]
fn a_call_to_a_function_of_cel_resolves_to_its_symbol() {
    let file = File {
        path: PathBuf::from("rules/example.yaml"),
        language: "yaml".to_owned(),
        ..Default::default()
    };
    let text = "where: size(object.name) > 0\n";
    let expression = "size(object.name) > 0";
    let start = u32::try_from(text.find(expression).unwrap()).unwrap();
    let regions = [Region {
        id: "rule:/where".to_owned(),
        node_pointer: "/where".to_owned(),
        provider: "cel".to_owned(),
        syntax: None,
        context: json!({"identity":{"kind":"Rule","name":"example/check"}, "declared":true}),
        text: expression.to_owned(),
        source_range: [start, start + 21],
        text_map: None,
    }];

    let indexed = run(Source {
        file: &file,
        text,
        regions: &regions,
    });
    let project = lighthouse_model::ucm::Project::merge(indexed.fragments);

    let call = project
        .references
        .iter()
        .find(|reference| reference.kind == lighthouse_model::ucm::ReferenceKind::Call)
        .unwrap();
    assert!(
        matches!(
            &call.to,
            lighthouse_model::ucm::Target::Resolved(lighthouse_model::ucm::Node::Symbol(to))
                if to.as_str() == "cel/stdlib::size#function"
        ),
        "{:?}",
        call.to
    );
}

/// What the language answered for one source, as one unit.
struct Answer {
    fragments: Vec<lighthouse_model::ucm::Fragment>,
    incomplete: Vec<lighthouse_model::Incomplete>,
}

fn run(source: Source) -> Answer {
    let unit = lighthouse_plugin::Unit {
        id: "unit",
        files: &[source],
    };
    let indexed = Language::new()
        .index(&Workspace::new("/tmp"), &[unit], &[])
        .unwrap();
    let mut answer = Answer {
        fragments: Vec::new(),
        incomplete: indexed.incomplete,
    };
    for unit in indexed.units {
        answer.fragments.extend(unit.fragments);
        answer.incomplete.extend(unit.incomplete);
    }
    answer
}

const LANGUAGES: &str = "go:
  variables:
    - name: limit
      expression: 1
  where: variables.limit > 0
  edits: variables.limit
rust:
  variables:
    - name: limit
      expression: 2
  where: variables.limit > 1
";

/// The rule whose `go` and `rust` checks both declare `limit`, and whose go
/// fix reads it: each read resolves to the declaration of its own block.
fn blocks() -> Answer {
    let identity = json!({"kind": "Rule", "name": "example/check"});
    let at = |text: &str| LANGUAGES.find(text).unwrap();
    let region = |pointer: &str, text: &str, context: serde_json::Value, from: usize| {
        let start = LANGUAGES[from..].find(text).unwrap() + from;
        Region {
            id: format!("rule:{pointer}"),
            node_pointer: pointer.to_owned(),
            provider: "cel".to_owned(),
            syntax: None,
            context,
            text: text.to_owned(),
            source_range: [start as u32, (start + text.len()) as u32],
            text_map: None,
        }
    };
    let variable = |from: usize| {
        let at = LANGUAGES[from..].find("limit").unwrap() + from;
        json!({
            "identity": identity,
            "variable": {"name": "limit", "nameStart": at, "nameEnd": at + 5},
        })
    };
    let (go, rust) = (at("go:"), at("rust:"));
    let declared = json!({"identity": identity, "declared": true});
    let embedded = HostFile {
        file: File {
            path: PathBuf::from("rules/example.yaml"),
            language: "yaml".to_owned(),
            generated: false,
            test: false,
            attributes: Default::default(),
            ..Default::default()
        },
        text: LANGUAGES.to_owned(),
        regions: vec![
            region(
                "/spec/languages/go/check/variables/0/expression",
                "1",
                variable(go),
                go,
            ),
            region(
                "/spec/languages/go/check/where",
                "variables.limit > 0",
                declared.clone(),
                go,
            ),
            region(
                "/spec/languages/go/fix/edits",
                "variables.limit",
                declared.clone(),
                at("edits"),
            ),
            region(
                "/spec/languages/rust/check/variables/0/expression",
                "2",
                variable(rust),
                rust,
            ),
            region(
                "/spec/languages/rust/check/where",
                "variables.limit > 1",
                declared,
                rust,
            ),
        ],
    };
    run(Source {
        file: &embedded.file,
        text: &embedded.text,
        regions: &embedded.regions,
    })
}

#[test]
fn a_variable_is_read_in_the_block_that_declares_it() {
    use lighthouse_model::ucm::{ReferenceKind, SymbolKind, Target};
    let indexed = blocks();

    let limit = |language: &str| {
        indexed
            .fragments
            .iter()
            .flat_map(|fragment| &fragment.symbols)
            .find(|symbol| {
                symbol.name == "limit"
                    && symbol.kind == SymbolKind::Var
                    && symbol
                        .id
                        .as_str()
                        .contains(&format!("languages/{language}/"))
            })
            .map(|symbol| symbol.id.as_str().to_owned())
            .unwrap()
    };
    let readers = |id: &str| {
        let mut from: Vec<String> = indexed
            .fragments
            .iter()
            .flat_map(|fragment| &fragment.references)
            .filter(|reference| {
                reference.kind == ReferenceKind::Read
                    && matches!(&reference.to, Target::Path(path) if path == id)
            })
            .filter_map(|reference| match &reference.from {
                lighthouse_model::ucm::Node::Symbol(from) => Some(from.as_str().to_owned()),
                _ => None,
            })
            .collect();
        from.sort();
        from
    };

    let (go, rust) = (readers(&limit("go")), readers(&limit("rust")));
    assert_eq!(go.len(), 2, "{go:?}");
    assert!(
        go.iter().all(|from| from.contains("languages/go/")),
        "{go:?}"
    );
    assert_eq!(rust.len(), 1, "{rust:?}");
    assert!(rust[0].contains("languages/rust/check"), "{rust:?}");
}

#[test]
fn a_param_the_fix_of_every_language_reads_is_one_reference() {
    let identity = json!({"kind": "Rule", "name": "example/check"});
    let text = "limit: {}\nwhere: variables.a\nedits: params.limit\n";
    let region = |pointer: &str, part: &str, context: serde_json::Value| {
        let start = text.find(part).unwrap();
        Region {
            id: format!("rule:{pointer}"),
            node_pointer: pointer.to_owned(),
            provider: "cel".to_owned(),
            syntax: None,
            context,
            text: part.to_owned(),
            source_range: [start as u32, (start + part.len()) as u32],
            text_map: None,
        }
    };
    let declared = json!({"identity": identity, "declared": true});
    let embedded = HostFile {
        file: File {
            path: PathBuf::from("rules/example.yaml"),
            language: "yaml".to_owned(),
            generated: false,
            test: false,
            attributes: Default::default(),
            ..Default::default()
        },
        text: text.to_owned(),
        regions: vec![
            region(
                "/spec/params/properties/limit",
                "{}",
                json!({"identity": identity, "declaration": {"kind": "param", "name": "limit"}}),
            ),
            region(
                "/spec/languages/go/check/where",
                "variables.a",
                declared.clone(),
            ),
            region(
                "/spec/languages/rust/check/where",
                "variables.a",
                declared.clone(),
            ),
            region("/spec/fix/edits", "params.limit", declared),
        ],
    };

    let answer = run(Source {
        file: &embedded.file,
        text: &embedded.text,
        regions: &embedded.regions,
    });

    let reads = answer
        .fragments
        .iter()
        .flat_map(|fragment| &fragment.references)
        .filter(|reference| format!("{:?}", reference.to).contains("limit"))
        .count();
    assert_eq!(reads, 1);
}

/// A document whose expressions reach the text the parser reads by an escape,
/// a fold, a block and a template.
const SCALARS: &str = r#"escaped: "a.name == \"x\" && size(a.tags) > 0"
folded: >-
  a.name != ""
  && a.tags.exists(t, t == "y")
literal: |-
  a.name != "" &&
    has(a.b.c)
message: "{{ a.name }} has {{ size(a.tags) }}"
"#;

/// The region of the scalar of [`SCALARS`] that `key` holds: each piece is a
/// part of its text and the source that stands for it.
fn scalar(key: &str, pieces: &[(&str, &str)]) -> Region {
    let mut cursor = SCALARS.find(&format!("{key}:")).unwrap() + key.len() + 1;
    let (mut text, mut text_map) = (String::new(), Vec::new());
    for (piece, source) in pieces {
        let at = SCALARS[cursor..].find(source).unwrap() + cursor;
        cursor = at + source.len();
        text_map.push(lighthouse_plugin::TextMapSegment {
            text_range: [text.len() as u32, (text.len() + piece.len()) as u32],
            source_range: [at as u32, cursor as u32],
        });
        text.push_str(piece);
    }
    Region {
        id: key.to_owned(),
        node_pointer: format!("/{key}"),
        provider: "cel".to_owned(),
        syntax: (key == "message").then(|| "template".to_owned()),
        context: json!({"identity": {"kind": "Rule", "name": "example/check"}, "declared": true}),
        source_range: [text_map[0].source_range[0], cursor as u32],
        text,
        text_map: Some(text_map),
    }
}

#[test]
fn every_span_of_a_scalar_lies_where_the_document_writes_it() {
    let file = File {
        path: PathBuf::from("rules/example.yaml"),
        language: "yaml".to_owned(),
        ..Default::default()
    };
    let same = |piece: &'static str| (piece, piece);
    let regions = [
        scalar(
            "escaped",
            &[
                same("a.name == "),
                ("\"", "\\\""),
                same("x"),
                ("\"", "\\\""),
                same(" && size(a.tags) > 0"),
            ],
        ),
        scalar(
            "folded",
            &[
                same("a.name != \"\""),
                (" ", "\n  "),
                same("&& a.tags.exists(t, t == \"y\")"),
            ],
        ),
        scalar(
            "literal",
            &[same("a.name != \"\" &&\n"), same("  has(a.b.c)")],
        ),
        scalar("message", &[same("{{ a.name }} has {{ size(a.tags) }}")]),
    ];

    let indexed = run(Source {
        file: &file,
        text: SCALARS,
        regions: &regions,
    });

    assert!(indexed.incomplete.is_empty(), "{:?}", indexed.incomplete);
    assert_eq!(
        spans(&indexed.fragments),
        [
            "escaped::expression#function 1:11-1:46 extent 1:11-1:46 body 1:11-1:46",
            "folded::expression#function 3:3-4:32 extent 3:3-4:32 body 3:3-4:32",
            "literal::expression#function 6:3-7:15 extent 6:3-7:15 body 6:3-7:15",
            "message::0::expression#function 8:14-8:20 extent 8:14-8:20 body 8:14-8:20",
            "message::1::expression#function 8:31-8:43 extent 8:31-8:43 body 8:31-8:43",
            "Read 1:11-1:12 cel/unresolved::a#var",
            "Read 1:13-1:17 cel/fields::name#field",
            "Call 1:30-1:34 cel/stdlib::size#function",
            "Read 1:35-1:36 cel/unresolved::a#var",
            "Read 1:37-1:41 cel/fields::tags#field",
            "Read 3:3-3:4 cel/unresolved::a#var",
            "Read 3:5-3:9 cel/fields::name#field",
            "Read 4:6-4:7 cel/unresolved::a#var",
            "Read 4:8-4:12 cel/fields::tags#field",
            "Call 4:19-4:20 cel/unresolved::@not_strictly_false#function",
            "Call 4:19-4:20 cel/unresolved::!_#function",
            "Read 6:3-6:4 cel/unresolved::a#var",
            "Read 6:5-6:9 cel/fields::name#field",
            "Read 7:9-7:10 cel/unresolved::a#var",
            "Read 7:11-7:12 cel/fields::b#field",
            "Read 7:8-7:9 cel/fields::c#field",
            "Read 8:14-8:15 cel/unresolved::a#var",
            "Read 8:16-8:20 cel/fields::name#field",
            "Call 8:31-8:35 cel/stdlib::size#function",
            "Read 8:36-8:37 cel/unresolved::a#var",
            "Read 8:38-8:42 cel/fields::tags#field",
        ]
    );
}

/// Every span of the symbols of the regions and of their references.
fn spans(fragments: &[lighthouse_model::ucm::Fragment]) -> Vec<String> {
    let at = |span: lighthouse_model::Span| {
        let (start, end) = (span.start, span.end);
        format!("{}:{}-{}:{}", start.line, start.col, end.line, end.col)
    };
    let mut found = Vec::new();
    let host = &fragments[0];
    for place in &host.places {
        let id = place
            .symbol
            .as_str()
            .trim_start_matches("cel::Rule:example/check::");
        let body = place
            .body
            .map_or_else(String::new, |body| format!(" body {}", at(body)));
        let extent = place
            .extent
            .map_or_else(String::new, |extent| format!(" extent {}", at(extent)));
        found.push(format!("{id} {}{extent}{body}", at(place.span)));
    }
    for reference in &host.references {
        let lighthouse_model::ucm::Target::Path(to) = &reference.to else {
            found.push(format!(
                "{:?} {} {:?}",
                reference.kind,
                at(reference.span),
                reference.to
            ));
            continue;
        };
        found.push(format!("{:?} {} {to}", reference.kind, at(reference.span)));
    }
    found
}

#[test]
fn an_offset_past_the_end_of_the_document_stands_at_its_end() {
    let host = lighthouse_model::LineIndex::new("name: a\n");

    let span = source::host_span(&host, 6, 99);

    assert_eq!((span.start.line, span.start.col), (1, 7));
    assert_eq!((span.end.line, span.end.col), (2, 1));
}

#[test]
fn the_expressions_of_a_template_share_the_map_of_its_region() {
    let file = File {
        path: PathBuf::from("rules/example.yaml"),
        language: "yaml".to_owned(),
        ..Default::default()
    };
    let region = scalar(
        "message",
        &[(
            "{{ a.name }} has {{ size(a.tags) }}",
            "{{ a.name }} has {{ size(a.tags) }}",
        )],
    );
    let files = [Source {
        file: &file,
        text: SCALARS,
        regions: &[region],
    }];
    let hosts = [lighthouse_model::LineIndex::new(SCALARS)];

    let drafts = drafts(&files, &hosts, &mut Output::default());

    let [first, second] = drafts[0].expressions.as_slice() else {
        panic!("a template of two expressions");
    };
    assert!(std::ptr::eq(&*first.source.map, &*second.source.map));
}

/// The ids of the symbols of a host file whose CEL strings `values` lie at the
/// pointers of the statements from `first` on.
fn ids(first: usize, values: &[&str], context: serde_json::Value) -> Vec<String> {
    let host = values.join("\n");
    let regions = values
        .iter()
        .enumerate()
        .map(|(n, value)| {
            let pointer = format!("/children/{}/children/0", first + n);
            let start = host.find(value).unwrap();
            Region {
                id: format!("3:cel:4:a.go:{pointer}"),
                node_pointer: pointer,
                provider: "cel".to_owned(),
                syntax: None,
                context: context.clone(),
                text: (*value).to_owned(),
                source_range: [start as u32, (start + value.len()) as u32],
                text_map: None,
            }
        })
        .collect();
    let file = HostFile {
        file: File {
            path: PathBuf::from("a.go"),
            language: "go".to_owned(),
            ..Default::default()
        },
        text: host,
        regions,
    };
    let indexed = run(Source {
        file: &file.file,
        text: &file.text,
        regions: &file.regions,
    });
    assert!(indexed.incomplete.is_empty(), "{:?}", indexed.incomplete);
    let mut ids: Vec<_> = indexed
        .fragments
        .iter()
        .flat_map(|fragment| &fragment.symbols)
        .map(|symbol| format!("{:?}", symbol.id))
        .filter(|id| !id.contains("cel/stdlib"))
        .collect();
    ids.sort();
    ids
}

#[test]
fn a_region_of_no_named_document_is_named_by_its_count_among_those_of_its_file() {
    let values = ["1 + 1", "2 + 2"];

    let context = json!({"variable": {"name": "limit"}});

    let before = ids(0, &values, context.clone());
    let after = ids(5, &values, context);

    assert_eq!(before, after, "a statement above moves no name");
    assert_eq!(before.len(), 2);
    assert_ne!(before[0], before[1]);
}

#[test]
fn a_region_of_a_named_document_keeps_the_name_of_its_place() {
    let found = ids(
        0,
        &["1 + 1"],
        json!({"identity": {"kind": "Rule", "name": "a/b"}, "variable": {"name": "limit"}}),
    );

    assert!(
        found[0].contains("3:cel:4:a.go:/children/0/children/0"),
        "{found:?}"
    );
}
