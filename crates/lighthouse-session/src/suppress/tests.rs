use lighthouse_protocol::Comments;

use super::*;

fn lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

fn markdown() -> Comments {
    Comments::default().with_block("<!--", "-->")
}

#[test]
fn in_fence_is_true_after_the_opening_fence_up_to_and_with_the_closing_one() {
    let text = lines("# T\n\n```go\nfunc a() {}\n```\n\nprose\n~~~~\n```\n~~~~\nend\n");
    let inside: Vec<usize> = (1..=11).filter(|n| in_fence(&text, *n)).collect();

    assert_eq!(inside, [4, 5, 9, 10]);
}

#[test]
fn first_code_skips_blank_lines_and_comments_of_every_kind() {
    let hash = Comments::line("#");
    let text = lines("\n# a\n\n# b\nkey: 1\n");
    assert_eq!(first_code(&text, &hash), 4);

    let block = Comments::line("//").with_block("/*", "*/");
    let text = lines("/* a\n b */\n// c\npackage p\n");
    assert_eq!(first_code(&text, &block), 3);

    assert_eq!(first_code(&lines("# only\n"), &hash), 1);
}

#[test]
fn first_code_of_a_document_is_after_its_front_matter() {
    let text = lines("---\ntitle: A\n---\n# Title\n");
    assert_eq!(first_code(&text, &markdown()), 3);

    let yaml = lines("---\na: 1\n");
    assert_eq!(
        first_code(&yaml, &Comments::line("#")),
        0,
        "a YAML document marker is code, and a comment may precede it"
    );
}

#[test]
fn a_block_starts_after_a_blank_line_or_at_a_heading_or_a_list_item() {
    let text = lines("intro\nmore\n\nnext\n# Head\n- item\n1. first\n");
    assert!(starts_block(&text, 0).is_ok());
    assert!(starts_block(&text, 1).is_err(), "inside a paragraph");
    assert!(starts_block(&text, 3).is_ok(), "after a blank line");
    assert!(starts_block(&text, 4).is_ok(), "a heading");
    assert!(starts_block(&text, 5).is_ok(), "a list item");
    assert!(starts_block(&text, 6).is_ok(), "a numbered item");
}

#[test]
fn a_doc_comment_wants_a_blank_line_unless_it_ends_in_directives() {
    let doc = lines("// Foo does it.\n");
    assert!(wants_blank(&doc, "//"));

    let ends_in_directive = lines("// Foo does it.\n//\n//go:noinline\n");
    assert!(!wants_blank(&ends_in_directive, "//"));

    let only_directive = lines("//go:noinline\n");
    assert!(!wants_blank(&only_directive, "//"));

    let none = lines("package p\n\n");
    assert!(!wants_blank(&none, "//"));

    let blank_already = lines("// Foo does it.\n//\n");
    assert!(
        wants_blank(&blank_already, "//"),
        "the last line of the group is not a directive"
    );
}

#[test]
fn a_target_writes_its_comment_with_the_indentation_of_the_line() {
    let target = Target {
        file: "a.rs".to_owned(),
        text: "mod m {\n    fn f() {}\n}\n".to_owned(),
        line_end: "\n",
        comment: "// lighthouse:disable-next-line x/y -- why".to_owned(),
        at: 1,
        indent: "    ".to_owned(),
        tight: None,
    };

    let written = write(&[target]).unwrap();

    assert_eq!(
        written.text,
        "mod m {\n    // lighthouse:disable-next-line x/y -- why\n    fn f() {}\n}\n"
    );
    assert_eq!((written.line, written.moves.as_slice()), (2, &[(2, 1)][..]));
}

#[test]
fn a_tight_comment_after_a_doc_adds_a_blank_comment_line() {
    let target = Target {
        file: "a.go".to_owned(),
        text: "package p\r\n\r\n// F does.\r\nfunc F() {}\r\n".to_owned(),
        line_end: "\r\n",
        comment: "//lighthouse:disable-next-line x/y -- why".to_owned(),
        at: 3,
        indent: String::new(),
        tight: Some("//".to_owned()),
    };

    let written = write(&[target]).unwrap();

    assert_eq!(
        written.text,
        "package p\r\n\r\n// F does.\r\n//\r\n//lighthouse:disable-next-line x/y -- why\r\nfunc F() {}\r\n"
    );
    assert_eq!((written.line, written.moves.as_slice()), (5, &[(4, 2)][..]));
}

#[test]
fn placed() {
    let written = Placed::written("a.go", 3, 2);

    assert_eq!(written.kind, SuppressionKind::InSource);
    assert_eq!(written.file.as_deref(), Some("a.go"));
    assert_eq!((written.line, written.also_allowed), (Some(3), 2));
    assert_eq!(
        serde_json::to_value(Placed::external(None)).unwrap(),
        serde_json::json!({ "kind": "external", "status": "accepted" }),
        "what is absent is left out"
    );
}

#[test]
fn placed_external() {
    let refused = Placed::external(Some("generated".to_owned()));

    assert_eq!(refused.kind, SuppressionKind::External);
    assert_eq!(refused.refused.as_deref(), Some("generated"));
    assert_eq!((refused.file, refused.line), (None, None));
}

#[test]
fn placed_proposal() {
    let proposed = Placed::proposal();

    assert_eq!(proposed.kind, SuppressionKind::External);
    assert_eq!(proposed.status, SuppressionStatus::UnderReview);
    assert_eq!(proposed.refused, None);
}

#[test]
fn several_directives_are_written_in_one_text_and_two_before_one_line_are_refused() {
    let at = |at: usize, comment: &str| Target {
        file: "a.rs".to_owned(),
        text: "fn a() {}\nfn b() {}\nfn c() {}\n".to_owned(),
        line_end: "\n",
        comment: comment.to_owned(),
        at,
        indent: String::new(),
        tight: None,
    };

    let written = write(&[at(2, "// two"), at(0, "// zero")]).unwrap();

    assert_eq!(
        written.text,
        "// zero\nfn a() {}\nfn b() {}\n// two\nfn c() {}\n"
    );
    assert_eq!(written.moves, [(1, 1), (3, 1)]);
    assert_eq!(written.line, 1);
    assert!(write(&[at(1, "// x"), at(1, "// y")]).is_err());
}
