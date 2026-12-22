use lighthouse_model::ucm::Model;
use lighthouse_model::{
    Position, Span,
    ucm::{
        File, Fragment, Node, Project, Reference, ReferenceKind, Resolution, Symbol, SymbolId,
        SymbolKind, Target, Visibility,
    },
};

fn span(line: u32, col: u32) -> Span {
    Span {
        start: Position { line, col },
        end: Position { line, col: col + 3 },
    }
}

fn symbol(name: &str, file: &str) -> Symbol {
    Symbol {
        id: SymbolId::new("m", &[], name, SymbolKind::Function),
        kind: SymbolKind::Function,
        visibility: Visibility::Private,
        owner: None,
        file: file.into(),
        name: name.to_owned(),
        role: None,
        optional: false,
        type_ref: None,
        embedded: false,
        implementation: false,
        implements: Vec::new(),
    }
}

fn call(from: &Symbol, to: &str, site: Option<Span>) -> Reference {
    Reference {
        kind: ReferenceKind::Call,
        from: Node::Symbol(from.id.clone()),
        to: Target::Path(format!("m::{to}")),
        resolution: Resolution::Semantic,
        span: site.unwrap_or_else(|| Span::at(1, 1)),
        when: Default::default(),
        external: false,
        arguments: Vec::new(),
    }
}

fn fragment(file: &str, symbols: Vec<Symbol>, references: Vec<Reference>) -> Fragment {
    Fragment {
        files: vec![File {
            path: file.into(),
            lang: "x".to_owned(),
            generated: false,
            test: false,
            attributes: Default::default(),
            ..Default::default()
        }],
        symbols,
        references,
        ..Fragment::default()
    }
}

#[test]
fn every_place_of_a_use_is_a_reference_and_a_site() {
    let (target, a, b) = (symbol("t", "t.x"), symbol("a", "a.x"), symbol("b", "b.x"));
    let project = Project::merge([
        fragment("t.x", vec![target.clone()], vec![]),
        fragment(
            "a.x",
            vec![a.clone()],
            vec![
                call(&a, "t", Some(span(3, 5))),
                call(&a, "t", Some(span(7, 9))),
            ],
        ),
        fragment(
            "b.x",
            vec![b.clone()],
            vec![call(&b, "t", Some(span(2, 2)))],
        ),
    ]);

    let sites = project.sites(&target.id);

    let at: Vec<_> = sites
        .iter()
        .map(|s| {
            (
                s.file.to_str().unwrap(),
                s.reference.span.start.line,
                s.reference.span.start.col,
            )
        })
        .collect();
    assert_eq!(at, [("a.x", 3, 5), ("a.x", 7, 9), ("b.x", 2, 2)]);
    assert!(
        sites
            .iter()
            .all(|s| s.reference.kind == ReferenceKind::Call)
    );
    assert_eq!(
        project.callers(&target.id).len(),
        2,
        "callers are distinct symbols"
    );
    let references = project
        .references
        .iter()
        .filter(|e| e.kind == ReferenceKind::Call && e.from == Node::Symbol(a.id.clone()))
        .count();
    assert_eq!(references, 2, "one reference for each place");
}

#[test]
fn a_reference_to_no_symbol_of_the_project_has_no_site() {
    let (target, a) = (symbol("t", "t.x"), symbol("a", "a.x"));
    let project = Project::merge([
        fragment("t.x", vec![target.clone()], vec![]),
        fragment(
            "a.x",
            vec![a.clone()],
            vec![call(&a, "missing", Some(span(1, 1)))],
        ),
    ]);

    assert!(project.sites(&target.id).is_empty());
}
