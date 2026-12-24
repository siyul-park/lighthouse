use std::rc::Rc;

use lighthouse_model::{
    LineIndex, Span,
    ucm::{File, Fragment, Module, Place, Symbol, SymbolId, SymbolKind, Visibility},
};
use lighthouse_plugin::{RegionMap, Source};

pub(super) const MODULE: &str = "cel";

#[derive(Clone)]
pub(super) struct FileDraft<'a> {
    pub(super) file: File,
    pub(super) module: String,
    pub(super) fragment: Fragment,
    /// The lines of the host file, which every expression of the file shares.
    pub(super) host: &'a LineIndex<'a>,
    pub(super) variables: Vec<VariableDecl>,
    pub(super) expressions: Vec<RegionExpression<'a>>,
}

impl<'a> FileDraft<'a> {
    pub(super) fn empty(source: &Source, host: &'a LineIndex<'a>) -> Self {
        let module = MODULE.to_owned();
        Self {
            file: source.file.clone(),
            module: module.clone(),
            fragment: Fragment {
                files: vec![source.file.clone()],
                modules: vec![Module {
                    path: module.clone(),
                    name: Some(MODULE.to_owned()),
                    test_of: None,
                    language: None,
                    example: false,
                }],
                ..Fragment::default()
            },
            host,
            variables: Vec::new(),
            expressions: Vec::new(),
        }
    }
}

#[derive(Clone)]
pub(super) struct VariableDecl {
    pub(super) doc_id: String,
    /// The block of the document that declares it (see [`block_scope`]): a
    /// value variable is read only in the block it is declared in.
    pub(super) scope: String,
    pub(super) name: String,
    /// `Var` for a value variable, `Const` for a params key, `Field` for an
    /// attribute field.
    pub(super) kind: SymbolKind,
    pub(super) id: SymbolId,
    pub(super) span: Span,
    pub(super) extent: Span,
}

impl VariableDecl {
    pub(super) fn symbol(&self, file: &File) -> (Symbol, Place) {
        let symbol = Symbol::new(
            self.id.clone(),
            self.kind,
            Visibility::Private,
            file.path.clone(),
            &self.name,
        );
        let place = Place {
            extent: Some(self.extent),
            ..Place::new(self.id.clone(), self.span)
        };
        (symbol, place)
    }
}

#[derive(Clone)]
pub(super) struct RegionExpression<'a> {
    pub(super) doc_id: String,
    /// The block of the document the expression is in.
    pub(super) scope: String,
    pub(super) id: SymbolId,
    pub(super) source: Part<'a>,
    pub(super) name: String,
    pub(super) declared: bool,
    pub(super) summarized: bool,
}

impl RegionExpression<'_> {
    pub(super) fn symbol(&self, file: &File) -> Result<(Symbol, Place), String> {
        let span = self.source.span(0, self.source.text.len())?;
        let symbol = Symbol::new(
            self.id.clone(),
            SymbolKind::Function,
            Visibility::Public,
            file.path.clone(),
            &self.name,
        );
        let place = Place {
            extent: Some(span),
            body: Some(span),
            ..Place::new(self.id.clone(), span)
        };
        Ok((symbol, place))
    }
}

/// The text of one expression: a region, or a part of a template from `start`
/// on, and where the host writes it.
#[derive(Clone)]
pub(super) struct Part<'a> {
    /// The region's, which every part of a template shares.
    pub(super) map: Rc<RegionMap<'a>>,
    pub(super) host: &'a LineIndex<'a>,
    pub(super) text: &'a str,
    pub(super) start: usize,
}

impl Part<'_> {
    /// The span in the host file of the bytes `start..end` of the text.
    pub(super) fn span(&self, start: usize, end: usize) -> Result<Span, String> {
        let [from, to] = self.map.range(self.start + start, self.start + end)?;
        Ok(Span {
            start: self.host.position(from),
            end: self.host.position(to),
        })
    }
}

/// The span of the bytes `start..end` of the host file, clamped to it: offsets
/// an injection's context states of the document, not of a region.
pub(super) fn host_span(host: &LineIndex, start: usize, end: usize) -> Span {
    // The line of an offset past the end ends where the file does.
    let start = start.min(host.line_end(start));
    Span {
        start: host.position(start),
        end: host.position(end.min(host.line_end(end)).max(start)),
    }
}
