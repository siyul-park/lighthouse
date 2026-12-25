//! Lowering: moves, deletes, reorders, renames and the refusals around them.

use std::fs;

use lighthouse_model::{
    Position, Span,
    ucm::{
        Comment, File, Fragment, Place, Project, Reference, ReferenceKind, Resolution, SymbolKind,
        Target, Visibility,
    },
};

use super::{rename::name_in, *};
use crate::fix::edits::apply;

mod deletes;
mod guards;
mod load_order;
mod moves;
mod rename;
mod reorder;
mod scope;
mod spacing;

const FILE: &str = "a.src";

const THREE: &str = "fn a() {}\n\nfn b() {}\n\nfn c() {}\n";

fn span(from: (u32, u32), to: (u32, u32)) -> Span {
    Span {
        start: Position {
            line: from.0,
            col: from.1,
        },
        end: Position {
            line: to.0,
            col: to.1,
        },
    }
}

/// A declaration that fills whole lines `from..=to` of `text`.
fn symbol(text: &str, name: &str, from: u32, to: u32) -> (Symbol, Place) {
    let last = text.lines().nth(to as usize - 1).unwrap_or_default();
    let extent = span((from, 1), (to, u32::try_from(last.len()).unwrap() + 1));
    let id = SymbolId::new("m", &[], name, SymbolKind::Function);
    let place = Place {
        extent: Some(extent),
        ..Place::new(id.clone(), extent)
    };
    let symbol = Symbol {
        id,
        kind: SymbolKind::Function,
        visibility: Visibility::Private,
        // `Type.method` is a member of `Type`.
        owner: name
            .split_once('.')
            .map(|(owner, _)| SymbolId::new("m", &[], owner, SymbolKind::Function)),
        file: FILE.into(),
        name: name.to_owned(),
        optional: false,
        type_ref: None,
        embedded: false,
        implementation: false,
        implements: Vec::new(),
    };
    (symbol, place)
}

fn id(name: &str) -> Node {
    Node::Symbol(SymbolId::new("m", &[], name, SymbolKind::Function))
}

struct Case {
    dir: tempfile::TempDir,
    project: Project,
}

fn case(text: &str, symbols: &[(&str, u32, u32)], references: Vec<Reference>) -> Case {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(FILE), text).unwrap();
    let declared: Vec<(Symbol, Place)> = symbols
        .iter()
        .map(|(name, from, to)| symbol(text, name, *from, *to))
        .collect();
    let project = Project::merge([Fragment {
        files: vec![File {
            path: FILE.into(),
            language: "src".to_owned(),
            generated: false,
            test: false,
            attributes: Default::default(),
            ..Default::default()
        }],
        symbols: declared.iter().map(|(symbol, _)| symbol.clone()).collect(),
        places: declared.into_iter().map(|(_, place)| place).collect(),
        references,
        comments: comments(text),
        ..Fragment::default()
    }]);
    Case { dir, project }
}

/// The comments of `text`: its `/* */` blocks, and the `//` and `# ` lines
/// that start a line.
fn comments(text: &str) -> Vec<Comment> {
    let index = LineIndex::new(text);
    let blocks = text
        .match_indices("/*")
        .filter_map(|(start, _)| Some((start, start + text[start..].find("*/")? + 2)));
    let lines = LineIndex::starts_of(text).into_iter().filter_map(|from| {
        let line = text[from..].split('\n').next()?;
        let start = from + line.len() - line.trim_start().len();
        let comment = line.trim();
        (comment.starts_with("//") || comment.starts_with("# "))
            .then_some((start, start + comment.len()))
    });
    let mut found: Vec<(usize, usize)> = blocks.chain(lines).collect();
    found.sort_unstable();
    found
        .into_iter()
        .map(|(start, end)| Comment {
            file: FILE.into(),
            span: Span {
                start: index.position(start),
                end: index.position(end),
            },
            text: text[start..end].to_owned(),
            attached_to: None,
        })
        .collect()
}

impl Case {
    /// The file after lowering and applying `ops`, or why they were refused.
    fn run(&self, ops: &[EditOp]) -> Result<String, String> {
        self.holding(ops, &[]).map(|(text, _)| text)
    }

    /// The same with `held` hidden, and why each declaration that was to move
    /// and stayed did.
    fn holding(&self, ops: &[EditOp], held: &[&str]) -> Result<(String, Vec<String>), String> {
        let overlays = Overlays::new();
        let sources = Sources::new(self.dir.path(), &self.project, &overlays);
        let complete = |_: &str| true;
        let held: Vec<SymbolId> = held
            .iter()
            .map(|name| SymbolId::new("m", &[], name, SymbolKind::Function))
            .collect();
        let lowerer = Lowerer::new(&self.project, &sources, &complete).holding(&held);
        let edits = lowerer.lower(ops)?;
        if crate::fix::edits::self_overlap(&edits) {
            return Err("the edits of the fix overlap each other".to_owned());
        }
        let text = sources.text(Path::new(FILE))?;
        let applied = apply(&text, &edits.iter().collect::<Vec<_>>())?;
        Ok((applied, lowerer.into_left().into_values().collect()))
    }
}

fn after(node: &str, target: &str) -> EditOp {
    EditOp::Move {
        node: id(node),
        after: id(target),
    }
}
