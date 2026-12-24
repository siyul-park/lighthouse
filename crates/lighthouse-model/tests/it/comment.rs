use lighthouse_model::ucm::Comment;

#[test]
fn is_inner_holds_for_the_doc_of_what_holds_the_comment() {
    for (text, inner) in [
        ("//! module", true),
        ("/*! module */", true),
        ("/// item", false),
        ("// note", false),
        ("#!/usr/bin/env python", false),
    ] {
        assert_eq!(Comment::is_inner(text), inner, "{text}");
    }
}
