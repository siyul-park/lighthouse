use std::path::Path;

use lighthouse_protocol::{self as wire, Comments, LineIndex, Span};
use serde_json::json;

use super::settle;

/// A source text, its declarations by name and own extent, and what the host
/// makes of them: the comments with the symbol each documents, and the extent
/// of each declaration.
struct Case {
    rule: &'static str,
    text: &'static str,
    symbols: &'static [(&'static str, &'static str)],
    comments: &'static [(&'static str, &'static str)],
    extents: &'static [&'static str],
}

fn syntax() -> Comments {
    Comments {
        line_comment: Some("//".to_owned()),
        block_comment: Some(["/*".to_owned(), "*/".to_owned()]),
        directive: None,
    }
}

/// The comments of `text` as a lexer gives them; the cases hold no literal
/// that looks like one.
fn lexed(text: &str) -> Vec<Span> {
    let lines = LineIndex::new(text);
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(start) = text[at..]
        .match_indices('/')
        .map(|(n, _)| at + n)
        .find(|&n| text[n..].starts_with("//") || text[n..].starts_with("/*"))
    {
        at = if text[start..].starts_with("/*") {
            start + text[start..].find("*/").unwrap() + 2
        } else {
            let line = text[start..].find('\n').map_or(text.len(), |n| start + n);
            start + text[start..line].trim_end_matches('\r').len()
        };
        found.push(Span {
            start: lines.position(start),
            end: lines.position(at),
        });
    }
    found
}

fn fragment(text: &str, symbols: &[(&str, &str)]) -> wire::Fragment {
    let lines = LineIndex::new(text);
    let span = |start: usize, len: usize| Span {
        start: lines.position(start),
        end: lines.position(start + len),
    };
    wire::Fragment {
        comments: lexed(text),
        symbols: symbols
            .iter()
            .map(|(name, own)| {
                let at = text.find(own).unwrap();
                let named = at + own.find(name).unwrap_or(0);
                // `_` names a declaration whose extent the provider does not say.
                let extent = (!name.starts_with(['<', '_'])).then(|| span(at, own.len()));
                serde_json::from_value(json!({
                    "id": format!("m::{name}#function"),
                    "kind": "function",
                    "visibility": "private",
                    "file": "f",
                    "name": name,
                    "span": span(named, name.len()),
                    "extent": extent,
                }))
                .unwrap()
            })
            .collect(),
        ..wire::Fragment::default()
    }
}

const CASES: &[Case] = &[
    Case {
        rule: "lines that stand alone are one comment",
        text: "// a\n  // b\nfn f",
        symbols: &[("f", "fn f")],
        comments: &[("// a\n  // b", "f")],
        extents: &["// a\n  // b\nfn f"],
    },
    Case {
        rule: "a blank line parts comments and ends the lead",
        text: "// a\n\n// b\n\nfn f",
        symbols: &[("f", "fn f")],
        comments: &[("// a", ""), ("// b", "")],
        extents: &["fn f"],
    },
    Case {
        rule: "a no-break space is a blank and U+2028 ends no line",
        text: "// a\u{a0}\n\u{2028}// b\nfn f",
        symbols: &[("f", "fn f")],
        comments: &[("// a\u{a0}\n\u{2028}// b", "f")],
        extents: &["// a\u{a0}\n\u{2028}// b\nfn f"],
    },
    Case {
        rule: "the text of a joined comment ends its lines with one byte",
        text: "// a\r\n// b\r\nfn f",
        symbols: &[("f", "fn f")],
        comments: &[("// a\n// b", "f")],
        extents: &["// a\r\n// b\r\nfn f"],
    },
    Case {
        rule: "outer and plain lines are two comments",
        text: "// a\n/// b\n// c\n//// d\nfn f",
        symbols: &[("f", "fn f")],
        comments: &[("// a", ""), ("/// b", ""), ("// c\n//// d", "f")],
        extents: &["// a\n/// b\n// c\n//// d\nfn f"],
    },
    Case {
        rule: "inner lines join each other and lead nothing",
        text: "//! a\n//! b\nfn f\n/*! c */\nfn g",
        symbols: &[("f", "fn f"), ("g", "fn g")],
        comments: &[("//! a\n//! b", ""), ("/*! c */", "")],
        extents: &["fn f", "fn g"],
    },
    Case {
        rule: "a block never joins",
        text: "/* a */\n/* b */\n// c\nfn f",
        symbols: &[("f", "fn f")],
        comments: &[("/* a */", ""), ("/* b */", ""), ("// c", "f")],
        extents: &["/* a */\n/* b */\n// c\nfn f"],
    },
    Case {
        rule: "a directive never joins, and prose before it is attached too",
        text: "// a\n// lighthouse:disable-next-line x/y -- why\n// b\nfn f\n// c\n// lighthouse:disable-next-line x/y -- why\nfn g",
        symbols: &[("f", "fn f"), ("g", "fn g")],
        comments: &[
            ("// a", ""),
            ("// lighthouse:disable-next-line x/y -- why", ""),
            ("// b", "f"),
            ("// c", "g"),
            ("// lighthouse:disable-next-line x/y -- why", "g"),
        ],
        extents: &[
            "// a\n// lighthouse:disable-next-line x/y -- why\n// b\nfn f",
            "// c\n// lighthouse:disable-next-line x/y -- why\nfn g",
        ],
    },
    Case {
        rule: "stacked directives stay apart, and the last is the declaration's",
        text: "// lighthouse:disable-next-line x/y -- why\n// lighthouse:disable-next-line x/z -- why\nfn f",
        symbols: &[("f", "fn f")],
        comments: &[
            ("// lighthouse:disable-next-line x/y -- why", ""),
            ("// lighthouse:disable-next-line x/z -- why", "f"),
        ],
        extents: &[
            "// lighthouse:disable-next-line x/y -- why\n// lighthouse:disable-next-line x/z -- why\nfn f",
        ],
    },
    Case {
        rule: "a trailing comment is no lead and joins nothing",
        text: "x // a\n// b\nfn f",
        symbols: &[("f", "fn f")],
        comments: &[("// a", ""), ("// b", "f")],
        extents: &["// b\nfn f"],
    },
    Case {
        rule: "comments on the last line trail the declaration",
        text: "fn f /* a */ // b\nfn g, // c",
        symbols: &[("f", "fn f"), ("g", "fn g")],
        comments: &[("/* a */", ""), ("// b", ""), ("// c", "")],
        extents: &["fn f /* a */ // b", "fn g"],
    },
    Case {
        rule: "what stands before the declaration on its line leads it",
        text: "/* a */ /* b */ fn f",
        symbols: &[("f", "fn f")],
        comments: &[("/* a */", ""), ("/* b */", "f")],
        extents: &["/* a */ /* b */ fn f"],
    },
    Case {
        rule: "a comment between the first token and the name is attached",
        text: "// a\n#[x(\n    y,\n)]\n// b\nfn f",
        symbols: &[("f", "#[x(\n    y,\n)]\n// b\nfn f")],
        comments: &[("// a", ""), ("// b", "f")],
        extents: &["// a\n#[x(\n    y,\n)]\n// b\nfn f"],
    },
    Case {
        rule: "the first declaration that asks keeps a comment",
        text: "// a\nstruct S { x }",
        symbols: &[("S", "struct S { x }"), ("x", "x")],
        comments: &[("// a", "S")],
        extents: &["// a\nstruct S { x }", "x"],
    },
    Case {
        rule: "a symbol without an extent leads from the start of its line, a module not at all",
        text: "// a\nx\n\n// b\n<module>",
        symbols: &[("x", "x"), ("<module>", "<module>")],
        comments: &[("// a", "x"), ("// b", "")],
        extents: &["// a\nx", ""],
    },
    Case {
        rule: "a symbol whose provider says no extent is attached all the same",
        text: "// a\n  let _y",
        symbols: &[("_y", "_y")],
        comments: &[("// a", "_y")],
        extents: &[""],
    },
    Case {
        rule: "a byte order mark is no part of the first line",
        text: "\u{feff}// a\nfn f",
        symbols: &[("f", "fn f")],
        comments: &[("// a", "f")],
        extents: &["// a\nfn f"],
    },
];

#[test]
fn settle_joins_attaches_and_draws_by_one_rule() {
    for case in CASES {
        let rule = case.rule;
        let mut fragment = fragment(case.text, case.symbols);
        let found = settle(
            Path::new("f"),
            (case.text, "the text"),
            &syntax(),
            &mut fragment,
        )
        .unwrap_or_else(|why| panic!("{rule}: {why}"));
        let comments: Vec<(&str, &str)> = found
            .iter()
            .map(|comment| {
                let to = comment.attached_to.as_ref().map(|id| id.as_str());
                (
                    comment.text.as_str(),
                    to.map_or("", |id| &id[3..id.len() - "#function".len()]),
                )
            })
            .collect();
        assert_eq!(comments, case.comments, "{rule}");
        let lines = LineIndex::new(case.text);
        let extents: Vec<&str> = fragment
            .symbols
            .iter()
            .map(|symbol| {
                symbol
                    .extent
                    .map_or("", |extent| &case.text[lines.range(extent).unwrap()])
            })
            .collect();
        assert_eq!(extents, case.extents, "{rule}");
        assert!(fragment.comments.is_empty(), "{rule}");
    }
}

#[test]
fn settle_names_what_lies_outside_the_text() {
    let text = "// a\nfn f\n";
    let at = |line, col, to| Span {
        start: wire::Position { line, col },
        end: wire::Position { line, col: to },
    };
    for (comments, symbol, expected) in [
        (
            vec![at(4, 2, 5)],
            None,
            "placed a comment at 4:2, outside the text",
        ),
        (
            vec![at(1, 1, 5), at(1, 3, 5)],
            None,
            "placed a comment at 1:3, inside another of the text",
        ),
        (
            Vec::new(),
            Some(at(2, 4, 9)),
            "placed a symbol at 2:4, outside the text",
        ),
    ] {
        let mut fragment = fragment(text, &[("f", "fn f")]);
        fragment.comments = comments;
        if let Some(span) = symbol {
            fragment.symbols[0].span = span;
        }
        let found = settle(Path::new("f"), (text, "the text"), &syntax(), &mut fragment);
        assert_eq!(found.unwrap_err(), expected);
    }
}
