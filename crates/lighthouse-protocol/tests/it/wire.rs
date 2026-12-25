//! The shapes of the wire messages that carry optional fields.

use lighthouse_protocol::{
    Comments, Fragment, Node, Position, Reference, ReferenceKind, Resolution, Span, When,
};

fn reference(when: When) -> Reference {
    let at = Position { line: 1, col: 1 };
    Reference {
        kind: ReferenceKind::Read,
        to: "m::a#function".to_owned(),
        resolution: Resolution::Semantic,
        span: Span { start: at, end: at },
        when,
        external: false,
        arguments: Vec::new(),
    }
}

#[test]
fn when_is_left_out_of_a_reference_unless_the_use_is_evaluated_at_load() {
    let call = serde_json::to_value(reference(When::Call)).unwrap();
    let load = serde_json::to_value(reference(When::Load)).unwrap();

    assert!(call.get("when").is_none());
    assert_eq!(load["when"], "load");
    let read: Reference = serde_json::from_value(call).unwrap();
    assert_eq!(read.when, When::Call);
}

#[test]
fn is_call_is_true_for_the_default_alone() {
    assert!(When::default().is_call());
    assert!(!When::Load.is_call());
}

#[test]
fn is_use_holds_for_a_read_a_write_and_a_type_alone() {
    let uses: Vec<&str> = ReferenceKind::ALL
        .iter()
        .filter(|kind| kind.is_use())
        .map(|kind| kind.as_str())
        .collect();

    assert_eq!(uses, ["read", "write", "type"]);
}

/// `comments`, with `directive` as the text written before a directive.
fn written(directive: &str, comments: Comments) -> Comments {
    Comments {
        directive: Some(directive.to_owned()),
        ..comments
    }
}

#[test]
fn comments_are_left_out_of_a_manifest_that_declares_none() {
    let plain = serde_json::to_value(Comments::default()).unwrap();
    let go = written("//", Comments::line("//").with_block("/*", "*/"));

    assert_eq!(plain, serde_json::json!({}));
    assert_eq!(
        serde_json::to_value(&go).unwrap(),
        serde_json::json!({ "lineComment": "//", "blockComment": ["/*", "*/"], "directive": "//" })
    );
    assert_eq!(
        serde_json::from_value::<Comments>(plain).unwrap(),
        Comments::default()
    );
}

#[test]
fn problem_names_an_empty_token_and_a_directive_without_a_token() {
    assert_eq!(Comments::line("#").problem(), None);
    assert_eq!(Comments::default().problem(), None);
    assert_eq!(
        Comments::line(" ").problem(),
        Some("`lineComment` is empty")
    );
    assert_eq!(
        Comments::default().with_block("<!--", "").problem(),
        Some("`blockComment` has an empty token")
    );
    assert_eq!(
        written("", Comments::line("#")).problem(),
        Some("`directive` is empty")
    );
    assert_eq!(
        written("# ", Comments::default()).problem(),
        Some("`directive` needs a comment token")
    );
}

#[test]
fn comment_of() {
    let spaced = Comments::line("#");
    assert_eq!(
        spaced.comment_of("lighthouse:disable x -- why").as_deref(),
        Some("# lighthouse:disable x -- why")
    );
    let tight = written("//", Comments::line("//"));
    assert_eq!(
        tight.comment_of("lighthouse:disable x -- why").as_deref(),
        Some("//lighthouse:disable x -- why")
    );
    let block = Comments::default().with_block("<!--", "-->");
    assert_eq!(
        block.comment_of("lighthouse:disable x -- why").as_deref(),
        Some("<!-- lighthouse:disable x -- why -->")
    );
    assert_eq!(Comments::default().comment_of("lighthouse:disable x"), None);
}

#[test]
fn a_fragment_states_the_holder_of_a_run_of_references_once() {
    let mut fragment = Fragment::default();
    let run = Node::Symbol("m::run#function".to_owned());
    fragment.hold(run.clone(), reference(When::Call));
    fragment.hold(run.clone(), reference(When::Call));
    fragment.hold(Node::Module("m".to_owned()), reference(When::Call));
    fragment.hold(run, reference(When::Call));

    let holders: Vec<usize> = fragment
        .references
        .iter()
        .map(|h| h.references.len())
        .collect();
    assert_eq!(
        holders,
        [2, 1, 1],
        "a holder returning later heads a new group"
    );
    let wire = serde_json::to_value(&fragment.references[0]).unwrap();
    assert_eq!(
        wire["from"],
        serde_json::json!({ "symbol": "m::run#function" })
    );
    assert!(wire["references"][0].get("from").is_none());
}
