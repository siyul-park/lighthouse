use std::{collections::BTreeMap, rc::Rc};

use lighthouse_model::{
    LineIndex, Span,
    ucm::{Reference, ReferenceKind, SymbolId, SymbolKind},
};

use lighthouse_plugin::RegionMap;

use super::*;
use crate::language::source::Part;

fn references_of(text: &str) -> Vec<Reference> {
    let program = cel::Env::stdlib().compile(text).unwrap();
    let mut external = BTreeMap::new();
    let from = SymbolId::new("cel", &["doc"], "expression", SymbolKind::Function);
    // `text` as an expression that starts at the first byte of its host file.
    let host = LineIndex::new(text);
    let range = [0, u32::try_from(text.len()).unwrap()];
    let part = Part {
        map: Rc::new(RegionMap::new("/doc", text, &host, range, None).unwrap()),
        host: &host,
        text,
        start: 0,
    };
    let (_, references) = Analysis::new(&[], &[], BTreeSet::new(), &mut external)
        .run(&program, &part, &from, ("doc", ""))
        .unwrap();
    references
}

/// The text a span covers on the first line of `text`.
fn covered(text: &str, span: Span) -> &str {
    assert_eq!(span.start.line, 1);
    assert_eq!(span.end.line, 1);
    &text[span.start.col as usize - 1..span.end.col as usize - 1]
}

fn site_texts(text: &str, kind: ReferenceKind) -> Vec<String> {
    references_of(text)
        .iter()
        .filter(|reference| reference.kind == kind)
        .map(|reference| covered(text, reference.span).to_owned())
        .collect()
}

#[test]
fn a_reference_site_covers_the_identifier_and_nothing_past_it() {
    assert_eq!(
        site_texts("alpha + beta", ReferenceKind::Read),
        ["alpha", "beta"]
    );
}

#[test]
fn a_call_site_is_the_name_of_the_function() {
    assert_eq!(site_texts("size(name)", ReferenceKind::Call), ["size"]);
    assert_eq!(
        site_texts("name.startsWith('a')", ReferenceKind::Call),
        ["startsWith"]
    );
}

#[test]
fn a_field_site_is_the_field_without_its_dot() {
    assert_eq!(
        site_texts("rec.name.first", ReferenceKind::Read),
        ["rec", "name", "first"]
    );
}

#[test]
fn a_site_after_non_ascii_text_stays_on_its_bytes() {
    let sites = site_texts("'é' == other", ReferenceKind::Read);
    assert_eq!(sites, ["other"]);
}

#[test]
fn the_namespaces_of_the_tables_are_those_of_the_environment() {
    let cel = lighthouse_spec::Env::standard().unwrap();
    for namespace in names::namespaces() {
        assert!(cel.is_namespace(namespace), "{namespace}");
    }
}

#[test]
fn only_the_roots_a_context_offers_are_read_from_no_declaration() {
    assert_eq!(
        site_texts(
            "object + params + item + symbol + node",
            ReferenceKind::Read
        ),
        ["symbol", "node"]
    );
}
