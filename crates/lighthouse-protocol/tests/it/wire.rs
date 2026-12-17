//! The shapes of the wire messages that carry optional fields.

use lighthouse_protocol::{Comments, Edge, EdgeKind, Node, Resolution, When};

fn edge(when: When) -> Edge {
    Edge {
        kind: EdgeKind::References,
        from: Node::Module("m".to_owned()),
        to: "m::a#function".to_owned(),
        resolution: Resolution::Semantic,
        site: None,
        when,
    }
}

#[test]
fn when_is_left_out_of_an_edge_unless_the_use_is_evaluated_at_load() {
    let call = serde_json::to_value(edge(When::Call)).unwrap();
    let load = serde_json::to_value(edge(When::Load)).unwrap();

    assert!(call.get("when").is_none());
    assert_eq!(load["when"], "load");
    let read: Edge = serde_json::from_value(call).unwrap();
    assert_eq!(read.when, When::Call);
}

#[test]
fn is_call_is_true_for_the_default_alone() {
    assert!(When::default().is_call());
    assert!(!When::Load.is_call());
}

#[test]
fn comments_are_left_out_of_a_manifest_that_declares_none() {
    let plain = serde_json::to_value(Comments::default()).unwrap();
    let go = Comments::line("//")
        .with_block("/*", "*/")
        .with_directive("//");

    assert_eq!(plain, serde_json::json!({}));
    assert_eq!(
        serde_json::to_value(&go).unwrap(),
        serde_json::json!({ "line_comment": "//", "block_comment": ["/*", "*/"], "directive": "//" })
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
        Some("`line_comment` is empty")
    );
    assert_eq!(
        Comments::default().with_block("<!--", "").problem(),
        Some("`block_comment` has an empty token")
    );
    assert_eq!(
        Comments::line("#").with_directive("").problem(),
        Some("`directive` is empty")
    );
    assert_eq!(
        Comments::default().with_directive("# ").problem(),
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
    let tight = Comments::line("//").with_directive("//");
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
