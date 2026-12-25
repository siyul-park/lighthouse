use super::*;
use crate::Position;

#[test]
fn coalescing_text_maps_keeps_non_linear_ranges_separate() {
    let text = "é\"b";
    let starts = [10, 10, 12, 14];
    let ends = [12, 12, 14, 15];
    let segments = coalesce_text_map(text, &starts, &ends).unwrap();
    assert_eq!(
        segments,
        vec![
            TextMapSegment {
                text_range: [0, 2],
                source_range: [10, 12],
            },
            TextMapSegment {
                text_range: [2, 3],
                source_range: [12, 14],
            },
            TextMapSegment {
                text_range: [3, 4],
                source_range: [14, 15],
            },
        ]
    );
    assert_eq!(coalesce_text_map("x", &[], &[]), None);
    assert_eq!(coalesce_text_map("x", &[2], &[1]), None);
}

#[test]
fn source_value_at_reads_the_canonical_pointer() {
    let source = Source {
        path: "sample.go".to_owned(),
        ast: serde_json::json!({"a/b": {"~key": "value"}}),
        mapping: BTreeMap::new(),
    };
    assert_eq!(
        source.value_at("/a~1b/~0key"),
        Some(&serde_json::json!("value"))
    );
}

#[test]
fn pointer_tokens_decodes_canonical_escapes() {
    assert_eq!(pointer_tokens("/a~1b/~0key").unwrap(), ["a/b", "~key"]);
    assert!(pointer_tokens("/bad~2token").is_none());
}

#[test]
fn pointer_value_resolves_an_array_element() {
    let value = serde_json::json!({"items": ["zero", "one"]});
    assert_eq!(
        pointer_value(&value, "/items/1"),
        Some(&serde_json::json!("one"))
    );
}

#[test]
fn pointer_child_escapes_pointer_tokens() {
    assert_eq!(pointer_child("/items", "a/b~c"), "/items/a~1b~0c");
}

#[test]
fn source_ast_validates_json_pointers_and_segment_maps() {
    let ast = Source {
        path: "config.yaml".to_owned(),
        ast: serde_json::json!({"a/b": {"~key": "éx"}}),
        mapping: BTreeMap::from([
            (
                "".to_owned(),
                Mapping {
                    range: Some([0, 3]),
                    ..Default::default()
                },
            ),
            (
                "/a~1b".to_owned(),
                Mapping {
                    range: Some([0, 3]),
                    text_pointer: Some("/a~1b/~0key".to_owned()),
                    ..Default::default()
                },
            ),
            (
                "/a~1b/~0key".to_owned(),
                Mapping {
                    range: Some([0, 3]),
                    text_map: Some(vec![
                        TextMapSegment {
                            text_range: [0, 2],
                            source_range: [0, 2],
                        },
                        TextMapSegment {
                            text_range: [2, 3],
                            source_range: [2, 3],
                        },
                    ]),
                    ..Default::default()
                },
            ),
        ]),
    };
    assert!(ast.validate("éx").is_ok());

    let mut malformed = ast.clone();
    malformed.mapping.get_mut("/a~1b/~0key").unwrap().text_map = Some(vec![TextMapSegment {
        text_range: [1, 2],
        source_range: [0, 1],
    }]);
    assert!(malformed.validate("éx").unwrap_err().contains("textMap"));

    let mut malformed = ast;
    malformed.mapping.get_mut("/a~1b").unwrap().text_pointer = Some("/missing".to_owned());
    assert!(
        malformed
            .validate("éx")
            .unwrap_err()
            .contains("textPointer")
    );
}

#[test]
fn text_map_requires_the_whole_source_scalar_range() {
    let source = Source {
        path: "host.yaml".to_owned(),
        ast: serde_json::json!({"source":"x"}),
        mapping: BTreeMap::from([(
            "/source".to_owned(),
            Mapping {
                text_map: Some(vec![TextMapSegment {
                    text_range: [0, 1],
                    source_range: [0, 1],
                }]),
                ..Default::default()
            },
        )]),
    };
    assert!(
        source
            .validate("x")
            .unwrap_err()
            .contains("textMap at /source has no source range")
    );
}

#[test]
fn text_pointer_requires_a_ranged_owner_that_contains_its_source_scalar() {
    let source = || Source {
        path: "host.go".to_owned(),
        ast: serde_json::json!({"expr":{"source":"abc"}}),
        mapping: BTreeMap::from([
            (
                "".to_owned(),
                Mapping {
                    range: Some([0, 5]),
                    ..Default::default()
                },
            ),
            (
                "/expr".to_owned(),
                Mapping {
                    range: Some([0, 3]),
                    text_pointer: Some("/expr/source".to_owned()),
                    ..Default::default()
                },
            ),
            (
                "/expr/source".to_owned(),
                Mapping {
                    range: Some([0, 3]),
                    ..Default::default()
                },
            ),
        ]),
    };

    assert!(source().validate("abcde").is_ok());

    let mut missing_owner_range = source();
    missing_owner_range.mapping.get_mut("/expr").unwrap().range = None;
    assert!(
        missing_owner_range
            .validate("abcde")
            .unwrap_err()
            .contains("source-bearing node /expr has no source range")
    );

    let mut outside_owner = source();
    outside_owner.mapping.get_mut("/expr/source").unwrap().range = Some([2, 5]);
    assert!(
        outside_owner
            .validate("abcde")
            .unwrap_err()
            .contains("range is outside the source-bearing node /expr")
    );
}

#[test]
fn source_ast_rejects_bad_pointer_escapes_and_missing_scalar_ranges() {
    let ast = Source {
        path: "host.yaml".to_owned(),
        ast: serde_json::json!({"source": "x"}),
        mapping: BTreeMap::from([(
            "/~2".to_owned(),
            Mapping {
                range: Some([0, 1]),
                ..Default::default()
            },
        )]),
    };
    assert!(
        ast.validate("x")
            .unwrap_err()
            .contains("non-canonical JSON Pointer")
    );

    let ast = Source {
        path: "host.yaml".to_owned(),
        ast: serde_json::json!({"source": "x"}),
        mapping: BTreeMap::from([
            (
                "".to_owned(),
                Mapping {
                    range: Some([0, 1]),
                    text_pointer: Some("/source".to_owned()),
                    ..Default::default()
                },
            ),
            ("/source".to_owned(), Mapping::default()),
        ]),
    };
    assert!(ast.validate("x").unwrap_err().contains("no source range"));
}

/// The region `a "b" c` + `d` of a host that writes its quotes as escapes and
/// its second line behind an indent: `"a \"b\" c\n  d"`.
const HOST: &str = "\"a \\\"b\\\" c\n  d\"";
const TEXT: &str = "a \"b\" c\nd";

fn segments() -> Vec<TextMapSegment> {
    [
        ([0, 2], [1, 3]),
        ([2, 3], [3, 5]),
        ([3, 4], [5, 6]),
        ([4, 5], [6, 8]),
        ([5, 8], [8, 11]),
        ([8, 9], [13, 14]),
    ]
    .map(|(text_range, source_range)| TextMapSegment {
        text_range,
        source_range,
    })
    .to_vec()
}

#[test]
fn a_range_of_the_text_of_a_region_lies_where_the_host_writes_it() {
    let host = LineIndex::new(HOST);
    let segments = segments();
    let map = RegionMap::new("/a", TEXT, &host, [1, 14], Some(&segments)).unwrap();
    let cases = [
        ("an equal segment is exact", (0, 1), [1, 2]),
        ("a changed segment is taken whole", (2, 3), [3, 5]),
        ("from a changed segment on", (2, 4), [3, 6]),
        ("up to a changed segment", (3, 5), [5, 8]),
        ("across segments takes the text between", (6, 9), [9, 14]),
        ("an empty range stays empty", (3, 3), [5, 5]),
        ("an empty range of a changed segment", (4, 4), [6, 6]),
        ("the end of the text", (9, 9), [14, 14]),
    ];

    for (case, (start, end), expected) in cases {
        assert_eq!(map.range(start, end), Ok(expected), "{case}");
    }
    assert!(map.range(2, 1).is_err(), "an end before the start");
    assert!(map.range(9, 10).is_err(), "past the end of the text");
}

#[test]
fn a_region_is_exact_to_the_byte_only_where_its_text_is_the_hosts() {
    let host = "key: value é";
    let lines = LineIndex::new(host);
    let segment = |text_range, source_range| {
        [TextMapSegment {
            text_range,
            source_range,
        }]
    };
    let same_length = segment([0, 2], [11, 13]);
    let empty: [TextMapSegment; 0] = [];
    type Case<'a> = (
        &'a str,
        &'a str,
        [u32; 2],
        Option<&'a [TextMapSegment]>,
        (usize, usize),
        [usize; 2],
    );
    let cases: [Case; 9] = [
        ("the host's text", "value", [5, 10], None, (1, 3), [6, 8]),
        (
            "empty in the host's text",
            "value",
            [5, 10],
            None,
            (2, 2),
            [7, 7],
        ),
        ("a shorter text", "val", [5, 10], None, (1, 2), [5, 10]),
        (
            "the end of a shorter text",
            "val",
            [5, 10],
            None,
            (3, 3),
            [10, 10],
        ),
        (
            "other text as long",
            "VALUE",
            [5, 10],
            None,
            (1, 3),
            [5, 10],
        ),
        (
            "empty in other text as long",
            "VALUE",
            [5, 10],
            None,
            (2, 2),
            [5, 5],
        ),
        ("no text", "", [5, 5], Some(&empty), (0, 0), [5, 5]),
        (
            "a segment of other text as long",
            "ab",
            [11, 13],
            Some(&same_length),
            (1, 2),
            [11, 13],
        ),
        (
            "no byte inside a host character",
            "ab",
            [11, 13],
            Some(&same_length),
            (1, 1),
            [11, 11],
        ),
    ];

    for (case, text, source_range, segments, (start, end), expected) in cases {
        let map = RegionMap::new("/key", text, &lines, source_range, segments).unwrap();

        assert_eq!(map.range(start, end), Ok(expected), "{case}");
    }
}

#[test]
fn a_span_of_the_text_of_a_region_is_a_span_of_the_host() {
    let host = LineIndex::new(HOST);
    let segments = segments();
    let map = RegionMap::new("/a", TEXT, &host, [1, 14], Some(&segments)).unwrap();
    let span = |from: (u32, u32), to: (u32, u32)| Span {
        start: Position {
            line: from.0,
            col: from.1,
        },
        end: Position {
            line: to.0,
            col: to.1,
        },
    };

    assert_eq!(map.span(span((1, 7), (2, 2))), Ok(span((1, 10), (2, 4))));
    assert!(map.span(span((3, 2), (3, 2))).is_err(), "no such line");
    assert!(map.span(span((1, 20), (1, 20))).is_err(), "no such column");
    assert!(map.span(span((2, 1), (1, 1))).is_err(), "reversed");
}

#[test]
fn a_map_the_host_or_the_text_does_not_bear_out_is_refused() {
    let host = LineIndex::new("key: value");
    let short = [TextMapSegment {
        text_range: [0, 3],
        source_range: [5, 8],
    }];

    let outside = RegionMap::new("/key", "value", &host, [5, 11], None);
    let gap = RegionMap::new("/key", "value", &host, [5, 10], Some(&short));
    let wide = LineIndex::new("a: '雪'");
    let split = RegionMap::new("/a", "x", &wide, [5, 6], None);
    let segment = |text_range, source_range| TextMapSegment {
        text_range,
        source_range,
    };
    let backwards = [segment([0, 2], [6, 8]), segment([2, 5], [5, 8])];
    let backwards = RegionMap::new("/key", "value", &host, [5, 10], Some(&backwards));

    assert!(outside.unwrap_err().contains("range at /key"));
    assert!(split.unwrap_err().contains("range at /a"));
    assert!(gap.unwrap_err().contains("textMap at /key"));
    assert!(backwards.unwrap_err().contains("textMap at /key"));
}

#[test]
fn a_string_with_no_range_points_to_the_string_that_holds_its_text() {
    let at = |range: Option<[u32; 2]>, text_pointer: Option<&str>| Mapping {
        range,
        text_pointer: text_pointer.map(str::to_owned),
        text_map: None,
    };
    let source = |alias: Mapping, anchor: Mapping| Source {
        path: "host.yaml".to_owned(),
        ast: serde_json::json!({"anchor": "x", "alias": "x", "other": "y", "one": 1}),
        mapping: BTreeMap::from([
            ("/anchor".to_owned(), anchor),
            ("/alias".to_owned(), alias),
            ("/other".to_owned(), at(Some([3, 4]), None)),
            ("/one".to_owned(), at(Some([3, 4]), None)),
        ]),
    };
    let held = || at(Some([0, 1]), None);
    let to = |target: &str| at(None, Some(target));

    assert_eq!(source(to("/anchor"), held()).validate("x *y"), Ok(()));
    for (alias, anchor, said) in [
        (at(None, None), held(), "has no mapping metadata"),
        (to("/gone"), held(), "does not resolve to a string"),
        (to("/one"), held(), "does not resolve to a string"),
        (to("/other"), held(), "another text"),
        (to("/anchor"), to("/other"), "has no source range"),
        (to("/alias"), held(), "has no source range"),
    ] {
        let refused = source(alias, anchor).validate("x *y").unwrap_err();
        assert!(refused.contains(said), "{refused}");
    }
}

#[test]
fn keeps_lines_tells_indented_lines_from_folded_and_escaped_ones() {
    let kept = |host: &str, text: &str, segments: &[([u32; 2], [u32; 2])]| {
        let segments: Vec<TextMapSegment> = segments
            .iter()
            .map(|&(text_range, source_range)| TextMapSegment {
                text_range,
                source_range,
            })
            .collect();
        let range = [
            segments[0].source_range[0],
            u32::try_from(host.len()).unwrap(),
        ];
        let host = LineIndex::new(host);
        RegionMap::new("/a", text, &host, range, Some(&segments))
            .unwrap()
            .keeps_lines()
    };

    // Indentation between the lines, and a CRLF read as a line feed.
    assert!(kept(
        "a\n  b",
        "a\nb",
        &[([0, 2], [0, 2]), ([2, 3], [4, 5])]
    ));
    assert!(kept(
        "a\r\nb",
        "a\nb",
        &[([0, 1], [0, 1]), ([1, 2], [1, 3]), ([2, 3], [3, 4])]
    ));
    // A fold, and a line the host writes that the text has not.
    assert!(!kept(
        "a\nb",
        "a b",
        &[([0, 1], [0, 1]), ([1, 2], [1, 2]), ([2, 3], [2, 3])]
    ));
    assert!(!kept("a\n\nb", "ab", &[([0, 1], [0, 1]), ([1, 2], [3, 4])]));
}

#[test]
fn a_text_without_a_text_map_is_the_bytes_of_its_range() {
    let source = |text: &str| Source {
        path: "a.go".to_owned(),
        ast: serde_json::json!({"text": text}),
        mapping: BTreeMap::from([
            (
                String::new(),
                Mapping {
                    range: Some([0, 3]),
                    text_pointer: Some("/text".to_owned()),
                    text_map: None,
                },
            ),
            (
                "/text".to_owned(),
                Mapping {
                    range: Some([1, 2]),
                    ..Mapping::default()
                },
            ),
        ]),
    };
    assert_eq!(source("a").validate("\"a\""), Ok(()));
    assert_eq!(
        source("b").validate("\"a\""),
        Err(
            "the text at /text is not what the host writes there, and it has no textMap".to_owned()
        )
    );
}
