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
    assert_eq!(first_code_line(&project, &path, text, None), 1);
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

/// A comment of `file` from the start of `line` to the end of `end`.
fn comment_on(file: &str, (line, end): (u32, u32), text: &str) -> Comment {
    Comment {
        file: PathBuf::from(file),
        span: Span {
            start: Position { line, col: 1 },
            end: Position {
                line: end,
                col: count(text.len()) + 1,
            },
        },
        text: text.to_owned(),
        attached_to: None,
    }
}

#[test]
fn first_code_is_below_blank_lines_comments_and_the_front_matter_of_a_document() {
    let hash = lighthouse_protocol::Comments::line("#");
    let slashes = slashes();
    let markdown = lighthouse_protocol::Comments::default().with_block("<!--", "-->");
    let cases = [
        ("\n# a\n\n# b\nkey: 1\n", &hash, vec![(2, 2), (4, 4)], 5),
        (
            "/* a\n b */\n// c\npackage p\n",
            &slashes,
            vec![(1, 2), (3, 3)],
            4,
        ),
        ("# only\n", &hash, vec![(1, 1)], u32::MAX),
        ("---\ntitle: A\n---\n# Title\n", &markdown, Vec::new(), 4),
        (
            "---\r\na: 1\r\n---\r\n\r\n<!-- c -->\r\ntext\r\n",
            &markdown,
            vec![(5, 5)],
            6,
        ),
        ("---\nnever closed\n", &markdown, Vec::new(), 1),
        // A YAML document marker is code, and a comment may precede it.
        ("---\na: 1\n---\n", &hash, Vec::new(), 1),
    ];
    for (text, syntax, comments, expected) in cases {
        let project = lighthouse_model::ucm::Project::merge([lighthouse_model::ucm::Fragment {
            comments: comments
                .iter()
                .map(|&lines| comment_on("x", lines, "#"))
                .collect(),
            ..Default::default()
        }]);

        let found = first_code_line(&project, &PathBuf::from("x"), text, Some(syntax));

        assert_eq!(found, expected, "{text:?}");
    }
}
