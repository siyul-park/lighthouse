use lighthouse_model::{Position, Span, ucm::Comment};

#[test]
fn is_inner_holds_for_the_doc_of_what_holds_the_comment() {
    let at = Position { line: 1, col: 1 };
    for (text, inner) in [
        ("//! module", true),
        ("/*! module */", true),
        ("/// item", false),
        ("// note", false),
        ("#!/usr/bin/env python", false),
    ] {
        let comment = Comment {
            file: "a.rs".into(),
            span: Span { start: at, end: at },
            text: text.to_owned(),
            attached_to: None,
        };
        assert_eq!(comment.is_inner(), inner, "{text}");
    }
}
