use std::path::PathBuf;

use lighthouse_model::ucm::File;
use lighthouse_plugin::{Source, Workspace};
use serde_json::json;

use super::*;

#[test]
fn sibling_source_fields_share_their_logical_document_identity() {
    let context = json!({
        "identity": {"kind": "Rule", "name": "design/no-unused-symbol"}
    });
    let path = PathBuf::from("rules/design/no-unused-symbol.yaml");
    let document = "Rule:design/no-unused-symbol";
    assert_eq!(
        source_document(&context, &path, "/spec/check/where"),
        document
    );
    assert_eq!(
        source_document(&context, &path, "/spec/check/message"),
        document
    );
    assert_eq!(
        source_document(
            &json!({"identity": {"tenant": "test", "name": "example"}}),
            &path,
            "/where"
        ),
        r#"{"name":"example","tenant":"test"}"#
    );
    assert_eq!(
        source_document(&json!({"document": "explicit"}), &path, "/where"),
        "explicit"
    );
    assert_eq!(
        source_document(&json!({}), &path, "/where"),
        "rules/design/no-unused-symbol.yaml:/where"
    );
}

#[test]
fn undeclared_source_expressions_keep_edges_without_becoming_functions() {
    let host = "where: object.name != \"\"\n";
    let expression = "object.name != \"\"";
    let start = host.find(expression).unwrap();
    let file = File {
        path: PathBuf::from("rules/example.yaml"),
        lang: "yaml".to_owned(),
        generated: false,
        test: false,
        facts: Default::default(),
    };
    let embedded = EmbeddedFile {
        file,
        text: host.to_owned(),
        regions: vec![EmbeddedRegion {
            id: "rule-where:rules/example.yaml:0:$.where".to_owned(),
            injection_id: "rule-where".to_owned(),
            node_pointer: "/where".to_owned(),
            source_pointer: "/where".to_owned(),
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
            .any(|fragment| !fragment.edges.is_empty())
    );
}

#[test]
fn indexes_embedded_cel_at_original_host_coordinates() {
    let host = "where: object.name != \"\"\n";
    let expression = "object.name != \"\"";
    let start = host.find(expression).unwrap();
    let file = File {
        path: PathBuf::from("rules/example.yaml"),
        lang: "yaml".to_owned(),
        generated: false,
        test: false,
        facts: Default::default(),
    };
    let embedded = EmbeddedFile {
        file,
        text: host.to_owned(),
        regions: vec![EmbeddedRegion {
            id: "rule-where:rules/example.yaml:0:$.where".to_owned(),
            injection_id: "rule-where".to_owned(),
            node_pointer: "/where".to_owned(),
            source_pointer: "/where".to_owned(),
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
    assert_eq!(project.files[0].lang, "yaml");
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
        lang: "yaml".to_owned(),
        generated: false,
        test: false,
        facts: Default::default(),
    };
    let embedded = EmbeddedFile {
        file,
        text: host.to_owned(),
        regions: vec![EmbeddedRegion {
            id: "rule-variables:rules/example.yaml:0:$.expression".to_owned(),
            injection_id: "rule-variables".to_owned(),
            node_pointer: "/expression".to_owned(),
            source_pointer: "/expression".to_owned(),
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

/// What the language answered for one source, as one unit.
struct Answer {
    fragments: Vec<lighthouse_model::ucm::Fragment>,
    incomplete: Vec<lighthouse_model::Incomplete>,
}

fn run(source: Source) -> Answer {
    let no_imports = std::collections::BTreeMap::new();
    let unit = lighthouse_plugin::Unit {
        id: "unit",
        key: "",
        files: &[source],
        imports: &no_imports,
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
