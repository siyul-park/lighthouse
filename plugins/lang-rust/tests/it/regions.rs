//! The Rust fences of a Markdown file: units of their own that use the crate
//! around the file, reported where the file shows them.

use std::path::Path;

use lighthouse_protocol::{
    EmbeddedFile, EmbeddedRegion, Fragment, Node, ReferenceKind, TextMapSegment, UnitRef,
};
use serde_json::{Value, json};

use super::index::{Answer, exchange, placed, project};

const MANIFEST: &str = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n";
const LIB: &str = "pub fn greet() {}\n";
const GREET: &str = "demo::greet#function";
const CALLER: &str = "use demo::greet;\n\npub fn run() { greet(); }\n";
const HIDDEN: &str = "# use demo::greet;\n\npub fn run() { greet(); }\n";
const UNKNOWN: &str = "use other::thing;\n\npub fn run() { thing(1); }\n";

#[test]
fn a_fence_that_uses_the_crate_around_it_reaches_its_public_symbols() {
    let dir = crate_with(LIB);

    let result = fences(dir.path(), &[(CALLER, json!({}))]);

    let fragment = fragment(&result);
    let call = reference(fragment, ReferenceKind::Call, GREET);
    assert_eq!(Some(call.span.start.line), Some(4));
    assert_eq!(Some(call.span.start.col), Some(16));
    assert_eq!(
        reference(fragment, ReferenceKind::Import, "demo")
            .span
            .start
            .line,
        2
    );
    assert!(result.incomplete.is_empty(), "{:?}", result.incomplete);
}

#[test]
fn the_wrapper_of_statements_is_no_symbol_and_no_place() {
    let dir = crate_with(LIB);

    let result = fences(dir.path(), &[("let _ = 1;\ndemo::greet();\n", json!({}))]);

    let fragment = fragment(&result);
    assert!(fragment.symbols.iter().all(|symbol| symbol.name != "main"));
    let call = reference(fragment, ReferenceKind::Call, GREET);
    let holder = fragment
        .references
        .iter()
        .find(|holder| holder.references.iter().any(|r| std::ptr::eq(r, call)))
        .unwrap();
    assert!(matches!(&holder.from, Node::Module(module) if module == "README.md#1"));
    assert_eq!(Some(call.span.start.line), Some(3));
}

#[test]
fn a_function_argument_of_a_call_in_a_fence_is_placed_in_the_host() {
    let dir = crate_with(LIB);
    let code = "fn run(f: fn()) {}\nfn main() {\n    run(|| {\n    });\n}\n";

    let result = fences(dir.path(), &[(code, json!({}))]);

    let fragment = fragment(&result);
    let call = fragment
        .references
        .iter()
        .flat_map(|holder| &holder.references)
        .find(|r| r.kind == ReferenceKind::Call && r.to.contains("run"))
        .unwrap();
    let literal = call.arguments[0].function.unwrap();
    assert_eq!(literal.start.line, call.span.start.line);
    assert_eq!(literal.end.line, call.span.start.line + 1);
}

#[test]
fn items_in_a_fence_are_symbols_at_their_place() {
    let dir = crate_with(LIB);

    let result = fences(dir.path(), &[("pub struct Sample;\n", json!({}))]);

    let fragment = fragment(&result);
    let symbol = fragment
        .symbols
        .iter()
        .find(|symbol| symbol.name == "Sample")
        .expect("the declared type");
    assert_eq!(symbol.span.start.line, 2);
    assert_eq!(symbol.file, "README.md");
}

#[test]
fn a_hidden_line_is_read_and_not_placed() {
    let dir = crate_with(LIB);

    let result = fences(dir.path(), &[(HIDDEN, json!({}))]);

    let fragment = fragment(&result);
    let hidden = reference(fragment, ReferenceKind::Import, "demo");
    assert_eq!(
        (hidden.span.start.line, hidden.span.start.col),
        (2, 3),
        "it stands where the host holds the hidden line"
    );
    assert_eq!(
        reference(fragment, ReferenceKind::Call, GREET)
            .span
            .start
            .line,
        4
    );
}

#[test]
fn a_call_on_a_hidden_line_stands_at_its_host_bytes_and_is_no_gap() {
    let dir = crate_with(LIB);

    let result = fences(
        dir.path(),
        &[(
            "# fn setup() { demo::greet(); }\n\npub fn run() { demo::greet(); }\n",
            json!({}),
        )],
    );

    let fragment = fragment(&result);
    let mut calls: Vec<(u32, u32)> = placed(fragment)
        .filter(|(_, r)| r.kind == ReferenceKind::Call && r.to == GREET)
        .map(|(_, r)| (r.span.start.line, r.span.start.col))
        .collect();
    calls.sort();
    assert_eq!(calls, [(2, 22), (4, 22)]);
    assert!(
        !result.notices.iter().any(|n| n.contains("left out")),
        "{:?}",
        result.notices
    );
}

#[test]
fn identical_fences_are_distinct_units() {
    let dir = crate_with(LIB);

    let result = fences(
        dir.path(),
        &[
            ("pub struct Same;\n", json!({})),
            ("pub struct Same;\n", json!({})),
        ],
    );

    let fragment = fragment(&result);
    let modules: Vec<&str> = fragment.modules.iter().map(|m| m.path.as_str()).collect();
    assert_eq!(modules, ["README.md#1", "README.md#2"]);
    let ids: Vec<&str> = fragment.symbols.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["README.md#1::Same#type", "README.md#2::Same#type"]);
}

#[test]
fn a_fragment_that_names_what_the_prose_defines_is_not_a_gap() {
    let dir = crate_with(LIB);

    let result = fences(dir.path(), &[(UNKNOWN, json!({}))]);

    assert!(result.incomplete.is_empty(), "{:?}", result.incomplete);
    assert!(result.notices.iter().any(|n| n.contains("syntactic")));
}

#[test]
fn a_fence_that_is_not_rust_is_a_notice() {
    let dir = crate_with(LIB);

    let result = fences(dir.path(), &[("this is { not rust\n", json!({}))]);

    assert!(result.incomplete.is_empty(), "{:?}", result.incomplete);
    assert!(
        result
            .notices
            .iter()
            .any(|n| n.starts_with("README.md:2:") && n.contains("not valid Rust")),
        "{:?}",
        result.notices
    );
}

#[test]
fn a_fence_without_a_crate_around_it_uses_nothing_but_the_standard_library() {
    let dir = project(&[]);

    let result = fences(dir.path(), &[("use std::fmt;\nlet _ = 1;\n", json!({}))]);

    assert!(result.incomplete.is_empty(), "{:?}", result.incomplete);
    assert!(result.notices.is_empty(), "{:?}", result.notices);
}

#[test]
fn a_fence_in_a_module_sees_its_crate_and_super() {
    let dir = crate_with(LIB);

    let result = fences(
        dir.path(),
        &[("crate::greet();\n", json!({ "crate": "src/lib.rs" }))],
    );

    let fragment = fragment(&result);
    let call = reference(fragment, ReferenceKind::Call, GREET);
    assert_eq!(Some(call.span.start.line), Some(2));
    assert!(result.incomplete.is_empty(), "{:?}", result.incomplete);
}

#[test]
fn a_module_the_package_does_not_have_is_a_gap() {
    let dir = crate_with(LIB);

    let result = fences(
        dir.path(),
        &[("crate::greet();\n", json!({ "crate": "src/none.rs" }))],
    );

    assert_eq!(result.incomplete.len(), 1);
    assert!(result.incomplete[0].reason.contains("src/none.rs"));
}

#[test]
fn places_are_bytes_of_the_host_whatever_the_line_endings_and_letters() {
    let dir = crate_with(LIB);

    let result = fences(
        dir.path(),
        &[("// \u{c548}\u{b155}\r\ndemo::greet();\r\n", json!({}))],
    );

    let call = reference(fragment(&result), ReferenceKind::Call, GREET);
    assert_eq!(Some(call.span.start.line), Some(3));
    assert_eq!(Some(call.span.start.col), Some(7));
}

fn crate_with(lib: &str) -> tempfile::TempDir {
    project(&[("Cargo.toml", MANIFEST), ("src/lib.rs", lib)])
}

/// The fences of `README.md`, each with the context its injection gives.
fn fences(dir: &Path, bodies: &[(&str, Value)]) -> Answer {
    let mut host = String::new();
    let mut sources = Vec::new();
    for (at, (body, context)) in bodies.iter().enumerate() {
        host.push_str("```rust\n");
        let from = host.len();
        host.push_str(body);
        sources.push(source(at, body, from, context));
        host.push_str("```\n\n");
    }
    let file = EmbeddedFile {
        path: "README.md".to_owned(),
        hash: String::new(),
        text: host,
        test: false,
        analysis_language: None,
        ordered: false,
        attributes: Default::default(),
        regions: sources,
    };
    let root = dir.canonicalize().unwrap();
    let unit = UnitRef {
        id: "#regions".to_owned(),
        key: String::new(),
        files: Vec::new(),
        regions: vec![file],
        imports: Default::default(),
    };
    exchange(&root, unit, Vec::new(), json!({}))
}

fn source(at: usize, body: &str, from: usize, context: &Value) -> EmbeddedRegion {
    let to = from + body.len();
    EmbeddedRegion {
        id: format!("fence-{at}"),
        injection_id: "markdown-rust".to_owned(),
        node_pointer: format!("/children/{at}"),
        source_pointer: format!("/children/{at}/text"),
        provider: "rust".to_owned(),
        syntax: None,
        context: context.clone(),
        text: body.to_owned(),
        source_range: [from as u32, to as u32],
        text_map: Some(vec![TextMapSegment {
            text_range: [0, body.len() as u32],
            source_range: [from as u32, to as u32],
        }]),
    }
}

fn fragment(result: &Answer) -> &Fragment {
    assert_eq!(result.fragments.len(), 1, "{:?}", result.notices);
    &result.fragments[0]
}

fn reference<'a>(
    fragment: &'a Fragment,
    kind: ReferenceKind,
    to: &str,
) -> &'a lighthouse_protocol::Reference {
    placed(fragment)
        .map(|(_, reference)| reference)
        .find(|reference| reference.kind == kind && reference.to == to)
        .unwrap_or_else(|| panic!("no {kind:?} reference to {to}: {:?}", fragment.references))
}

#[test]
fn the_comments_of_a_fence_are_the_hosts_and_the_hidden_ones_are_not_shown() {
    let dir = crate_with(LIB);

    let result = fences(
        dir.path(),
        &[(
            "# // hidden note\npub fn a() {}\n// shown note\npub fn run() { demo::greet(); }\n",
            json!({}),
        )],
    );

    let comments = &fragment(&result).comments;
    assert_eq!(comments.len(), 1, "{comments:?}");
    assert_eq!(comments[0].text, "// shown note");
    assert_eq!(comments[0].span.start.line, 4);
    assert_eq!(comments[0].span.start.col, 1);
}

#[test]
fn the_edition_a_fence_asks_for_is_the_fact_of_its_file() {
    let dir = crate_with(LIB);

    let asked = fences(
        dir.path(),
        &[("pub struct A;\n", json!({"info": "rust,edition2018"}))],
    );
    let plain = fences(dir.path(), &[("pub struct A;\n", json!({"info": "rust"}))]);
    let split = fences(
        dir.path(),
        &[
            ("pub struct A;\n", json!({"info": "rust edition2018"})),
            ("pub struct B;\n", json!({"info": "rust,edition2021"})),
        ],
    );

    assert_eq!(fragment(&asked).file.attributes["edition"], "2018");
    assert_eq!(
        fragment(&plain).file.attributes["edition"],
        "2015",
        "the crate sets none, and Cargo's default is the file's"
    );
    assert!(!fragment(&split).file.attributes.contains_key("edition"));
    assert!(
        split
            .notices
            .iter()
            .any(|n| n.contains("different editions"))
    );
}
