use super::*;

fn slice(text: &str, span: Span) -> &str {
    &text[(span.start.col as usize - 1)..(span.end.col as usize - 1)]
}

#[test]
fn a_rule_claim_removes_only_its_id_from_a_multi_rule_directive() {
    let text = "// lighthouse:disable-next-line a/x, b/y -- reason";
    let comment = Comment {
        file: PathBuf::from("x.go"),
        span: Span {
            start: Position { line: 1, col: 1 },
            end: Position {
                line: 1,
                col: count(text.len()) + 1,
            },
        },
        text: text.to_owned(),
        attached_to: None,
    };
    let (index, directive) = annotation::directives(text, &slashes()).pop().unwrap();
    let at = Located {
        comment: &comment,
        index,
        line: 1,
        directive,
        judged: true,
    };

    assert_eq!(slice(text, rule_span(&at, Some(0))), "a/x, ");
    assert_eq!(slice(text, rule_span(&at, Some(1))), ", b/y");
}

#[test]
fn a_rule_that_did_not_finish_keeps_its_suppression_unsettled() {
    let file = PathBuf::from("x.go");
    let active = BTreeSet::from(["design/x".to_owned()]);
    let selected = active.clone();
    let unsettled = BTreeSet::from([("design/x".to_owned(), Some(file.clone()))]);
    let text = |_path: &Path| None;
    let gate = Gate {
        active: &active,
        selected: &selected,
        unsettled: &unsettled,
        text: &text,
        rules: &BTreeMap::new(),
        syntax: &|_| None,
    };

    assert!(!settled(&gate, "design/x", &file));
}

#[test]
fn non_ascii_code_before_a_comment_does_not_panic_when_finding_the_file_top() {
    let path = PathBuf::from("x.rs");
    let comment_text = "          // lighthouse:disable-next-line a/x -- reason";
    let project = lighthouse_model::ucm::Project::merge([lighthouse_model::ucm::Fragment {
        comments: vec![Comment {
            file: path.clone(),
            span: Span {
                start: Position { line: 2, col: 11 },
                end: Position {
                    line: 2,
                    col: count(comment_text.len()) + 1,
                },
            },
            text: comment_text.to_owned(),
            attached_to: None,
        }],
        ..Default::default()
    }]);
    let text =
        "let s = \"é\";\n          // lighthouse:disable-next-line a/x -- reason\nfn f() {}\n";
    assert_eq!(first_code_line(&project, &path, text), 1);
}

#[test]
fn a_multi_rule_enable_annotation_removes_only_the_unmatched_id() {
    let text = "// lighthouse:enable a/x, b/y";
    let comment = Comment {
        file: PathBuf::from("x.go"),
        span: Span {
            start: Position { line: 1, col: 1 },
            end: Position {
                line: 1,
                col: count(text.len()) + 1,
            },
        },
        text: text.to_owned(),
        attached_to: None,
    };
    let (index, directive) = annotation::directives(text, &slashes()).pop().unwrap();
    let at = Located {
        comment: &comment,
        index,
        line: 1,
        directive,
        judged: true,
    };
    let finding = directive_value(&at, "b/y", Some(false), Some(1), &BTreeMap::new());
    let span: Span = serde_json::from_value(finding["rule_extent"].clone()).unwrap();

    assert_eq!(slice(text, span), ", b/y");
}

#[test]
fn a_single_rule_claim_removes_the_whole_directive() {
    let text = "// lighthouse:disable-next-line a/x -- reason";
    let comment = Comment {
        file: PathBuf::from("x.go"),
        span: Span {
            start: Position { line: 1, col: 1 },
            end: Position {
                line: 1,
                col: count(text.len()) + 1,
            },
        },
        text: text.to_owned(),
        attached_to: None,
    };
    let (index, directive) = annotation::directives(text, &slashes()).pop().unwrap();
    let at = Located {
        comment: &comment,
        index,
        line: 1,
        directive,
        judged: true,
    };

    assert_eq!(slice(text, rule_span(&at, Some(0))), text);
}

#[test]
fn a_directive_has_exactly_the_natives_of_the_table() {
    let text = "// lighthouse:disable-next-line a/x -- reason";
    let comment = Comment {
        file: PathBuf::from("x.go"),
        span: Span {
            start: Position { line: 1, col: 1 },
            end: Position {
                line: 1,
                col: count(text.len()) + 1,
            },
        },
        text: text.to_owned(),
        attached_to: None,
    };
    let (index, directive) = annotation::directives(text, &slashes()).pop().unwrap();
    let at = Located {
        comment: &comment,
        index,
        line: 1,
        directive,
        judged: true,
    };
    let known = BTreeMap::from([("a/x".to_owned(), json!({"name": "a/x"}))]);
    let value = directive_value(&at, "a/x", None, Some(0), &known);
    let emitted: BTreeSet<String> = value.as_object().unwrap().keys().cloned().collect();
    let table: BTreeSet<String> = lighthouse_test_support::cel()
        .natives()
        .iter()
        .filter(|n| n.subject == lighthouse_spec::AttributeSubject::Directive)
        .map(|n| n.field.clone())
        .collect();

    assert_eq!(emitted, table);
}

/// The syntax of the languages with `//` and `/* */` comments.
fn slashes() -> lighthouse_protocol::Comments {
    lighthouse_protocol::Comments::line("//").with_block("/*", "*/")
}

#[test]
fn a_directive_that_names_no_rule_of_the_catalog_has_no_rule_node() {
    let text = "// lighthouse:disable-next-line a/x -- reason";
    let comment = Comment {
        file: PathBuf::from("x.go"),
        span: Span {
            start: Position { line: 1, col: 1 },
            end: Position {
                line: 1,
                col: count(text.len()) + 1,
            },
        },
        text: text.to_owned(),
        attached_to: None,
    };
    let (index, directive) = annotation::directives(text, &slashes()).pop().unwrap();
    let at = Located {
        comment: &comment,
        index,
        line: 1,
        directive,
        judged: true,
    };
    let catalog = BTreeMap::from([("b/y".to_owned(), json!({"name": "b/y"}))]);

    let value = directive_value(&at, "a/x", None, Some(0), &catalog);

    assert_eq!(value["rule_id"], "a/x");
    assert_eq!(value["rule_ids"], json!(["a/x"]));
    assert!(value.get("rule").is_none());
    let known = directive_value(
        &at,
        "a/x",
        None,
        Some(0),
        &BTreeMap::from([("a/x".to_owned(), json!({"name": "a/x"}))]),
    );
    assert_eq!(known["rule"]["name"], "a/x");
}
