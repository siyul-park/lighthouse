use lighthouse_protocol::LineIndex;

use super::*;

fn texts(source: &str) -> Vec<&str> {
    let lines = LineIndex::new(source);
    scan(source)
        .into_iter()
        .map(|span| &source[lines.range(span).unwrap()])
        .collect()
}

#[test]
fn every_line_comment_is_its_own_and_ends_before_its_line_end() {
    assert_eq!(
        texts("// a\r\n// b\nfn f() {} // c\rd\r\n"),
        ["// a", "// b", "// c\rd"]
    );
}

#[test]
fn literals_hide_comment_markers() {
    let source = "let a = \"// no\"; let b = r#\"/* no\"#; let c = '/'; let d: &'a str; // yes\n";
    assert_eq!(texts(source), ["// yes"]);
}

#[test]
fn block_comments_nest() {
    assert_eq!(texts("x\n/* a /* b */ c */\n"), ["/* a /* b */ c */"]);
}

#[test]
fn a_byte_order_mark_is_no_part_of_the_first_line() {
    assert_eq!(
        scan("\u{feff}// a\n")[0].start,
        Position { line: 1, col: 1 }
    );
}
