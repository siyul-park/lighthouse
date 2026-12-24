use lighthouse_protocol::{
    LineIndex, Source, coalesce_text_map,
    language::{HostError, HostTree},
};
use serde_json::{Value, json};

use crate::provider;

/// The tree of one YAML document, as the host sees it.
fn tree_of(host: &str) -> HostTree {
    provider::parse(host).unwrap()
}

fn document(host: &str) -> Value {
    tree_of(host).ast["documents"][0].clone()
}

#[test]
fn serialized_ast_keeps_decoded_scalar_and_json_pointer_source_map() {
    let host = "where: \"x > 1\"\nlimit: 10\n";
    let tree = tree_of(host);
    let root = &tree.ast["documents"][0];
    assert_eq!(root.pointer("/where").unwrap(), "x > 1");
    let entry = tree.mapping.get("/documents/0/where").unwrap();
    let start = host.find("x > 1").unwrap();
    assert_eq!(entry.range, Some([7, 14]));
    let map = entry.text_map.as_ref().unwrap();
    assert_eq!(map.first().unwrap().source_range[0] as usize, start);
    assert_eq!(
        map.last().unwrap().source_range[1] as usize,
        start + "x > 1".len()
    );
    assert_eq!(root.pointer("/limit").unwrap(), 10);
}

#[test]
fn a_comment_after_a_quoted_scalar_is_not_part_of_it() {
    let host = "model:\n  prompt: \"Rename, do not delete.\"   # optional: added\n  rpc: {}\n";
    let tree = tree_of(host);
    let entry = tree.mapping.get("/documents/0/model/prompt").unwrap();
    let segments = entry.text_map.as_ref().unwrap();
    let end = segments.last().unwrap().source_range[1] as usize;
    assert_eq!(&host[..end], &host[..host.find("\"   #").unwrap()]);
    assert_eq!(
        tree.ast["documents"][0]["model"]["prompt"],
        "Rename, do not delete."
    );
}

#[test]
fn escaped_unicode_keeps_a_non_linear_segment_separate() {
    let text = "雪x";
    let starts = [1, 1, 1, 7];
    let ends = [7, 7, 7, 8];
    let segments = coalesce_text_map(text, &starts, &ends).unwrap();

    assert_eq!(segments.len(), 2);
    assert_eq!(segments[0].text_range, [0, 3]);
    assert_eq!(segments[0].source_range, [1, 7]);
    assert_eq!(segments[1].text_range, [3, 4]);
    assert_eq!(segments[1].source_range, [7, 8]);
}

#[test]
fn unicode_before_a_scalar_keeps_every_range_in_utf8_bytes() {
    let host = "label: 雪\nnote: Cross-reference to a minivm document.\n";
    let tree = tree_of(host);
    let entry = tree.mapping.get("/documents/0/note").unwrap();
    let [start, end] = entry.range.unwrap().map(|value| value as usize);
    assert_eq!(&host[start..end], "Cross-reference to a minivm document.");
    let segments = entry.text_map.as_ref().unwrap();
    assert_eq!(segments.first().unwrap().source_range[0] as usize, start);
    assert_eq!(segments.last().unwrap().source_range[1] as usize, end);

    let source = Source {
        path: "unicode.yaml".to_owned(),
        ast: tree.ast,
        mapping: tree.mapping,
    };
    source.validate(host).unwrap();
}

#[test]
fn plain_scalars_resolve_as_the_core_schema_of_yaml_1_2() {
    let root = document(
        "plus: +12\noctal: 0o17\nhex: 0xff\nfloat: 1e3\nnothing: ~\nword: Null\nflag: TRUE\ntext: 0b11\n",
    );
    assert_eq!(root["plus"], 12);
    assert_eq!(root["octal"], 15);
    assert_eq!(root["hex"], 255);
    assert_eq!(root["float"], json!(1000.0));
    assert_eq!(root["nothing"], Value::Null);
    assert_eq!(root["word"], Value::Null);
    assert_eq!(root["flag"], true);
    assert_eq!(root["text"], "0b11");
}

#[test]
fn a_float_json_cannot_hold_stays_its_text() {
    let root = document("big: .inf\nnone: .nan\n");
    assert_eq!(root["big"], ".inf");
    assert_eq!(root["none"], ".nan");
}

#[test]
fn block_scalars_map_each_decoded_byte_to_its_line() {
    let host = "literal: |\n  one\n  two\nfolded: >-\n  three\n  four\nlast: 1\n";
    let tree = tree_of(host);
    let root = &tree.ast["documents"][0];
    assert_eq!(root["literal"], "one\ntwo\n");
    assert_eq!(root["folded"], "three four");
    for (name, text) in [("literal", "one"), ("folded", "three")] {
        let entry = &tree.mapping[&format!("/documents/0/{name}")];
        let first = entry.text_map.as_ref().unwrap()[0];
        let at = first.source_range[0] as usize;
        assert_eq!(&host[at..at + text.len()], text, "{name}");
    }
    let source = Source {
        path: "block.yaml".to_owned(),
        ast: tree.ast.clone(),
        mapping: tree.mapping.clone(),
    };
    source.validate(host).unwrap();
}

#[test]
fn a_block_scalar_whose_text_is_quoted_is_still_a_block_scalar() {
    // The text of the folded scalar starts and ends with a quote; its header
    // decides the style, not the first and last character of its span.
    for host in [
        "where: >-\n  'move' in kinds && level != 'owner'\nnext: 1\n",
        "where: |\n  \"move\" in kinds && level != \"owner\"\nnext: 1\n",
    ] {
        let tree = tree_of(host);
        let entry = &tree.mapping["/documents/0/where"];
        let first = entry.text_map.as_ref().unwrap()[0];
        let at = first.source_range[0] as usize;
        let value = tree.ast["documents"][0]["where"].as_str().unwrap();
        assert_eq!(&host[at..at + 6], &value[..6], "{host}");
        let source = Source {
            path: "quoted.yaml".to_owned(),
            ast: tree.ast.clone(),
            mapping: tree.mapping.clone(),
        };
        source.validate(host).unwrap();
    }
}

#[test]
fn a_quoted_scalar_with_escapes_is_mapped_in_several_segments() {
    let host = "name: \"a\\u00e9b\\n\"\n";
    let tree = tree_of(host);
    assert_eq!(tree.ast["documents"][0]["name"], "aéb\n");
    let segments = tree.mapping["/documents/0/name"].text_map.as_ref().unwrap();
    assert!(segments.len() > 1, "{segments:?}");
    assert_eq!(
        segments.last().unwrap().text_range[1] as usize,
        "aéb\n".len()
    );
}

#[test]
fn an_escape_that_is_cut_short_is_a_gap_and_no_panic() {
    let host = "name: \"a\\u00\"\n";
    assert!(provider::parse(host).is_err());
}

#[test]
fn invalid_documents_and_non_string_keys_are_not_trees() {
    assert!(matches!(
        provider::parse("a: 1\na: 2\n"),
        Err(HostError::Syntax(_))
    ));
    assert!(matches!(
        provider::parse("? [a]\n: 1\n"),
        Err(HostError::Tree(_))
    ));
    assert!(matches!(
        provider::parse("a: [1\n"),
        Err(HostError::Syntax(_))
    ));
}

#[test]
fn the_language_declares_its_comment_syntax() {
    use lighthouse_protocol::{
        Comments,
        language::{HostProvider, LanguageProvider},
    };

    let manifest = HostProvider::new(provider::Yaml).manifest();
    assert_eq!(manifest[0].comments, Comments::line("#"));
    assert!(manifest[0].capabilities.iter().all(|c| c != "comments"));
}

/// Where each comment of `host` starts, and its text.
fn comments_of(host: &str) -> Vec<(u32, u32, String)> {
    let lines = LineIndex::new(host);
    tree_of(host)
        .comments
        .into_iter()
        .map(|span| {
            let text = host[lines.range(span).unwrap()].to_owned();
            (span.start.line, span.start.col, text)
        })
        .collect()
}

#[test]
fn a_hash_after_a_blank_outside_every_scalar_is_a_comment() {
    let host = "# top\nkey: value # trailing\nlist:\n  # inside\n  - a\n";

    assert_eq!(
        comments_of(host),
        [
            (1, 1, "# top".to_owned()),
            (2, 12, "# trailing".to_owned()),
            (4, 3, "# inside".to_owned()),
        ]
    );
}

#[test]
fn every_line_is_a_comment_of_its_own() {
    let found = comments_of("# one\n# two\nkey: 1\n");

    assert_eq!(
        found,
        [(1, 1, "# one".to_owned()), (2, 1, "# two".to_owned())]
    );
}

#[test]
fn a_hash_in_a_block_scalar_is_its_text() {
    let host = "script: |\n  # not a comment\n  echo hi\nafter: 1 # yes\n";

    assert_eq!(comments_of(host), [(4, 10, "# yes".to_owned())]);
}

#[test]
fn a_hash_in_a_quoted_or_flow_scalar_is_its_text() {
    let host = "a: \"x # y\"\nb: 'x # y'\nc: [\"p # q\", r] # real\n";

    assert_eq!(comments_of(host), [(3, 17, "# real".to_owned())]);
}

#[test]
fn a_hash_inside_a_plain_scalar_is_its_text_but_one_after_a_blank_is_a_comment() {
    let host = "a: b#c\nd: e #f\n";

    assert_eq!(comments_of(host), [(2, 6, "#f".to_owned())]);
}

#[test]
fn comments_before_the_document_start_and_a_directive_are_read() {
    let host = "# first\n%YAML 1.2 # version\n---\nkey: 1\n";

    let found: Vec<String> = comments_of(host).into_iter().map(|c| c.2).collect();

    assert_eq!(found, ["# first", "# version"]);
}

#[test]
fn a_byte_order_mark_is_no_text_before_a_comment() {
    assert_eq!(comments_of("\u{feff}# a\n"), [(1, 1, "# a".to_owned())]);
    assert_eq!(
        comments_of("\u{feff}k: [\"x # y\", v] # z\n"),
        [(1, 17, "# z".to_owned())]
    );
}

/// The texts of the comments of `host`.
fn comment_texts(host: &str) -> Vec<String> {
    comments_of(host).into_iter().map(|c| c.2).collect()
}

#[test]
fn a_comment_after_a_quoted_scalar_is_read() {
    let cases = [
        "k: \"x\" # z\n",
        "k: 'x' # z\n",
        "k: \"x # y\" # z\n",
        "k: 'it''s # y' # z\n",
        "k: \"a \\\" # y\" # z\n",
        "- \"x\" # z\n- y\n",
        "\"k\" : # z\n  1\n",
        "\"k\": \"v\" # z\nl: 1\n",
        "k: \"a\n  b\" # z\n",
        "[\"x\", 'y'] # z\n",
        "{\"a\": \"b\"} # z\n",
        "k: [\"x\" # z\n  , y]\n",
        "k: &a \"x\" # z\nl: 1\n",
        "k: !t \"x\" # z\n",
    ];

    for host in cases {
        assert_eq!(comment_texts(host), ["# z"], "{host:?}");
    }
}

#[test]
fn a_comment_beside_a_block_or_flow_collection_is_read() {
    let cases = [
        "k: | # z\n  text\n",
        "k: |\n  text\n# z\nl: 1\n",
        "a:\n  k: >\n    text\n # z\n",
        "k: # z\n",
        "k: !t {a: 1, # z\n  b: 2}\n",
        "k: !t [a, # z\n  b]\n",
        "k: &a [a, # z\n  b]\n",
    ];

    for host in cases {
        assert_eq!(comment_texts(host), ["# z"], "{host:?}");
    }
}

#[test]
fn the_range_of_a_quoted_scalar_ends_at_its_quote() {
    let host = "k: \"x\" # z\nl: 'y' # w\n";
    let tree = tree_of(host);

    for (pointer, text) in [("/documents/0/k", "\"x\""), ("/documents/0/l", "'y'")] {
        let [start, end] = tree.mapping[pointer].range.unwrap();
        assert_eq!(&host[start as usize..end as usize], text);
    }
}

#[test]
fn a_block_scalar_that_starts_with_a_quote_keeps_its_whole_text() {
    let host = "k: |\n  \"x\" # y\n";

    assert_eq!(document(host)["k"], "\"x\" # y\n");
    assert!(comment_texts(host).is_empty());
}

/// Where the text of the string at `pointer` is, when it has none of its own.
fn held_at<'t>(tree: &'t HostTree, pointer: &str) -> Option<&'t str> {
    let entry = &tree.mapping[pointer];
    assert_eq!(
        entry.range.is_none(),
        entry.text_pointer.is_some(),
        "{pointer}"
    );
    entry.text_pointer.as_deref()
}

#[test]
fn the_text_of_a_block_scalar_that_starts_with_a_star_is_no_alias() {
    for host in [
        "a: |\n  *x\n",
        "a: |\n\n  *x\n",
        "a: >\n\n\n  *x\n",
        "a: !!str |2\n  *x\n",
        "a: |\t# why\n  *x\n",
        "a: >- \t# why\n  *x\n",
    ] {
        assert_eq!(held_at(&tree_of(host), "/documents/0/a"), None, "{host:?}");
    }
}

#[test]
fn an_alias_to_a_scalar_points_to_its_anchor() {
    for (anchored, value) in [
        ("x", "x"),
        ("\"x y\"", "x y"),
        ("!!str x", "x"),
        ("|\n  *x\n  y\n", "*x\ny\n"),
        ("|\n\n\n  x\n", "\n\nx\n"),
        (">- # why\n  x\n  y\n", "x y"),
        ("\n  # why\n  x", "x"),
    ] {
        let host = format!(
            "a: &a {}\nb: *a\nc: [*a]\n",
            anchored.trim_end_matches('\n')
        );
        let tree = tree_of(&host);
        let root = &tree.ast["documents"][0];

        assert_eq!(root["a"], root["b"], "{host:?}");
        assert!(
            root["a"].as_str().unwrap().starts_with(&value[..1]),
            "{host:?}"
        );
        assert_eq!(held_at(&tree, "/documents/0/a"), None, "{host:?}");
        for alias in ["/documents/0/b", "/documents/0/c/0"] {
            assert_eq!(held_at(&tree, alias), Some("/documents/0/a"), "{host:?}");
        }
    }
}

#[test]
fn an_alias_points_to_the_anchor_that_was_defined_last() {
    let host = "m: &m {k: &x old}\nn: &x new\no: *m\np: *x\nq: [&x third, *x]\n";
    let tree = tree_of(host);

    assert_eq!(held_at(&tree, "/documents/0/p"), Some("/documents/0/n"));
    assert_eq!(held_at(&tree, "/documents/0/q/1"), Some("/documents/0/q/0"));
    assert_eq!(held_at(&tree, "/documents/0/o/k"), None);
}

#[test]
fn an_alias_whose_anchor_is_no_value_of_the_tree_is_an_error() {
    let refused = provider::parse("&k key: 1\nb: *k\n").unwrap_err();

    assert!(
        matches!(&refused, HostError::Tree(reason) if reason.contains("anchor of the alias")),
        "{refused:?}"
    );
}

#[test]
fn a_block_scalar_that_begins_with_blank_lines_is_mapped_to_them() {
    for (host, value) in [
        ("a: |\n\n  x\nb: 1\n", "\nx\n"),
        ("a: |-\n\n  *x\n", "\n*x"),
        ("a: |\n\n  \"x\" y\n", "\n\"x\" y\n"),
        ("a: >\n\n\n  x\n  y\n", "\n\nx y\n"),
        ("m:\n  a: | # why\n   \n\n    x\n  b: 1\n", "\n\nx\n"),
        ("a: |\r\n\r\n  x\r\n", "\nx\n"),
    ] {
        let tree = tree_of(host);

        let pointer = if host.starts_with('m') { "/m/a" } else { "/a" };
        let at = format!("/documents/0{pointer}");
        assert_eq!(tree.ast.pointer(&at).unwrap(), value, "{host:?}");
        let map = tree.mapping[&at].text_map.as_ref().unwrap();
        let text = value.find(|ch| ch != '\n').unwrap();
        let segment = map
            .iter()
            .find(|segment| segment.text_range[1] as usize > text)
            .unwrap();
        let into = text - segment.text_range[0] as usize;
        let from = segment.source_range[0] as usize + into;
        assert_eq!(host.as_bytes()[from], value.as_bytes()[text], "{host:?}");
        // The map begins with the first blank line, the one after the header.
        let header = host.find(['|', '>']).unwrap();
        let blank = header + host[header..].find('\n').unwrap() + 1;
        let first = blank + host[blank..].find('\n').unwrap();
        assert_eq!(map[0].source_range[0] as usize, first, "{host:?}");
    }
}

/// The host takes the tree only when every range and map fits the file.
#[test]
fn every_shape_of_scalar_yields_a_source_the_host_takes() {
    let bodies = [
        "x\n",
        "\n  x\n",
        "\n\n  x\n",
        "  x\n\n",
        "\n  x\n\n\n",
        "   \n\n    x\n",
        "  x\n  # y\n",
        "\n",
        "\n\n",
        "",
    ];
    let mut hosts = Vec::new();
    for header in ["|", "|-", "|+", ">", ">-", ">+", "|2", "| # why"] {
        for body in bodies {
            for (before, after) in [
                ("a: ", ""),
                ("a: ", "b: 1\n"),
                ("- ", "- 2\n"),
                ("a: &n ", "b: *n\n"),
                ("", ""),
            ] {
                hosts.push(format!("{before}{header}\n{body}{after}"));
                hosts.push(format!("{before}{header}\n{body}{after}").replace('\n', "\r\n"));
            }
        }
    }
    hosts.extend(
        [
            "a: '\n  x\n\n  '\nb: 1\n",
            "a: x\n\n  y\n\nb: 1\n",
            "a:\n\n  x\n",
            "a: \"\"\nb: ''\nc:\nd: |\n",
            "\u{feff}a: |\n\n  x\n",
        ]
        .map(str::to_owned),
    );
    let refused: Vec<_> = hosts
        .iter()
        .filter_map(|host| {
            // A shape the parser does not take is no case.
            let tree = match provider::parse(host) {
                Ok(tree) => tree,
                Err(HostError::Syntax(_)) => return None,
                Err(e) => return Some(format!("{host:?}: {e:?}")),
            };
            let source = Source {
                path: "a.yaml".to_owned(),
                ast: tree.ast,
                mapping: tree.mapping,
            };
            let reason = source.validate(host).err()?;
            Some(format!("{host:?}: {reason}"))
        })
        .collect();
    assert!(refused.is_empty(), "{refused:#?}");
}

/// What the source of each string holds, as far as its text is not decoded: the
/// characters that are not white space.
fn source_of(host: &str, tree: &HostTree, pointer: &str) -> Option<(String, String)> {
    let value = tree.ast.pointer(pointer)?.as_str()?;
    let map = tree.mapping.get(pointer)?.text_map.as_ref()?;
    let source: String = map
        .iter()
        .map(|segment| {
            let [from, to] = segment.source_range.map(|at| at as usize);
            &host[from..to]
        })
        .collect();
    let dense = |text: &str| text.chars().filter(|ch| !ch.is_whitespace()).collect();
    Some((dense(value), dense(&source)))
}

/// Every style of scalar, crossed with what can stand between and after its
/// words: the host takes the whole tree of every one the parser reads.
#[test]
fn every_string_of_every_style_is_mapped() {
    let contents: [&[&str]; 14] = [
        &["one two"],
        &["one", "two"],
        &["one", "", "two"],
        &["one", "", "", "two"],
        &["one  ", "two"],
        &["one\t", "two"],
        &["one", "\ttwo"],
        &["one", "  two", "three"],
        &["one\ttwo"],
        &["é 雪", "x 𝛼"],
        &["", "one"],
        &["one", ""],
        &["one", "  ", "two"],
        &["# not a comment", "| nor a header"],
    ];
    let styles = [
        ("", ""),
        ("'", "'"),
        ("\"", "\""),
        ("|", ""),
        ("|-", ""),
        ("|+", ""),
        (">", ""),
        (">-", ""),
        (">+", ""),
    ];
    let mut hosts = Vec::new();
    for lines in contents {
        for (open, close) in styles {
            let block = open.starts_with(['|', '>']);
            let body = if block {
                let lines: Vec<_> = lines.iter().map(|line| format!("  {line}")).collect();
                format!("{open}\n{}", lines.join("\n"))
            } else {
                format!("{open}{}{close}", lines.join("\n  "))
            };
            for after in [
                "", "\n", "\n\n", "  ", "  \n", " # why\n", "\nb: 1\n", "\n\nb: 1",
            ] {
                if block && after.starts_with([' ']) {
                    continue;
                }
                for host in [
                    format!("a: {body}{after}"),
                    format!("k:\n  - {}{after}", body.replace('\n', "\n  ")),
                ] {
                    hosts.push(host.replace('\n', "\r\n"));
                    hosts.push(host);
                }
            }
        }
    }
    hosts.extend(
        [
            "a: \"one \\\n  two\"\n",
            "a: \"one \\\n\n  two\"\n",
            "a: \"one\\ \n  two\"\n",
            "a: \"one\\t\n  two\"\n",
            "a: \"one \\\r\n  two\"\r\n",
            "a: |2\n    more\n  one",
            "a: |\n  one\n \n",
            "a: |\n  one\n  ",
            "a: |+\n  one\n\n  ",
            "\u{feff}a: \"one\n\n  two\"",
            "{\"a\":one, b : 'two',\"c\":\"three\"}\n",
            "[\"a\":'b', ? c : d]\n",
            "? a\n: |\n  one\n",
            "a: !!str |\n  one\nb: !t \"two\"\nc: !!str   three\n",
            "a: &x !!str \"one\"\nb: *x\n",
            "a:\n\"b\": >\n  one\nc: [d,\n  e\n  f]\n",
            "a: !!str\nb: 1\n",
            "a: !!str # why\n",
            "a: &x !!str\nb: *x\n",
            "- !!str\n- &y !!str\n- *y\n",
            "{a: !!str, b: !!str}\n",
        ]
        .map(str::to_owned),
    );
    let mut refused = Vec::new();
    let mut read = 0;
    for host in &hosts {
        let tree = match provider::parse(host) {
            Ok(tree) => tree,
            Err(HostError::Syntax(_)) => continue,
            Err(error) => {
                refused.push(format!("{host:?}: {error:?}"));
                continue;
            }
        };
        read += 1;
        let source = Source {
            path: "a.yaml".to_owned(),
            ast: tree.ast.clone(),
            mapping: tree.mapping.clone(),
        };
        if let Err(reason) = source.validate(host) {
            refused.push(format!("{host:?}: {reason}"));
        }
        for pointer in ["/documents/0/a", "/documents/0/k/0"] {
            if let Some((value, source)) = source_of(host, &tree, pointer)
                && !host.contains('\\')
                && !host.contains("''")
                && value != source
            {
                refused.push(format!("{host:?}: {value:?} is mapped to {source:?}"));
            }
        }
    }
    assert!(read > 2000, "{read} of {} read", hosts.len());
    assert!(
        refused.is_empty(),
        "{} of {read} refused: {:#?}",
        refused.len(),
        &refused[..refused.len().min(12)]
    );
}
