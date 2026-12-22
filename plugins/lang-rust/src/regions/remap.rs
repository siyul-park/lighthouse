//! A fence's fragment, read from the text the compiler reads, put where the
//! host file shows it: positions are the host's, and what the host does not
//! show (a hidden line, the wrapper) is analysed and never reported.

use std::collections::BTreeSet;

use lighthouse_protocol::{Argument, FileInfo, Fragment, Node, Position, ReferenceKind, Span};

use super::text::Text;
use crate::project::SourceFile;

/// Where the spans of one fence's file lie in its host file.
pub(super) struct Remap<'a> {
    pub(super) text: &'a Text,
    pub(super) source: &'a SourceFile,
    pub(super) lines: &'a Lines,
}

impl Remap<'_> {
    /// The host span of a span of the fence's file; `None` where the host shows
    /// nothing of it.
    fn span(&self, span: Span) -> Option<Span> {
        let [from, to] = [span.start, span.end].map(|at| self.offset(at));
        let [start, end] = self.text.host(from?, to?)?;
        Some(Span {
            start: self.lines.position(start),
            end: self.lines.position(end),
        })
    }

    /// Where a position of the fence stands in the host.
    fn position(&self, at: Position) -> Option<Position> {
        self.span(Span { start: at, end: at })
            .map(|span| span.start)
    }

    /// The empty span at the first byte of the fence that the host shows.
    fn start(&self) -> Option<Span> {
        let at = self.lines.position(self.text.first_shown()?);
        Some(Span { start: at, end: at })
    }

    fn offset(&self, at: Position) -> Option<usize> {
        let line = self
            .source
            .line_starts
            .get((at.line as usize).checked_sub(1)?)?;
        Some(line + (at.col as usize).checked_sub(1)?)
    }

    /// `fragment` as the host file shows it, with the file `path` as its own.
    /// A symbol the host does not show is dropped, with what is about it; what
    /// it declared or called is the module's, and a call, a use or a
    /// declaration keeps its place only where the host shows it.
    ///
    /// A reference stands where the code is written, a hidden line included.
    /// The second value counts those that stand where nothing is written
    /// (only the wrapper has such text): the caller says so in a notice.
    pub(super) fn fragment(&self, mut fragment: Fragment, path: &str) -> (Fragment, usize) {
        let module = fragment
            .modules
            .first()
            .map(|module| module.path.clone())
            .unwrap_or_default();
        let mut dropped = BTreeSet::new();
        let mut symbols = Vec::new();
        for mut symbol in std::mem::take(&mut fragment.symbols) {
            match self.span(symbol.span) {
                Some(span) => {
                    symbol.span = span;
                    symbol.file = path.to_owned();
                    symbol.extent = symbol.extent.and_then(|extent| self.span(extent));
                    // A body ends where its declaration does.
                    symbol.body = symbol.body.and_then(|start| self.position(start));
                    symbols.push(symbol);
                }
                None => {
                    dropped.insert(symbol.id);
                }
            }
        }
        for symbol in &mut symbols {
            if symbol
                .owner
                .as_ref()
                .is_some_and(|owner| dropped.contains(owner))
            {
                symbol.owner = None;
            }
        }
        fragment.symbols = symbols;
        fragment.functions.retain_mut(|function| {
            if dropped.contains(&function.symbol) {
                return false;
            }
            function.events.retain_mut(|event| {
                self.span(event.span)
                    .map(|span| event.span = span)
                    .is_some()
            });
            true
        });
        let mut lost = 0;
        for holder in &mut fragment.references {
            if matches!(&holder.from, Node::Symbol(id) if dropped.contains(id)) {
                holder.from = Node::Module(module.clone());
            }
            holder.references.retain_mut(|reference| {
                // An import the fence lacks is made up around it: it stands at
                // the start of the fence.
                let span = self.written(reference.span).or_else(|| {
                    (reference.kind == ReferenceKind::Import)
                        .then(|| self.start())
                        .flatten()
                });
                let span = span.filter(|_| self.arguments(&mut reference.arguments));
                if span.is_none() && !dropped.contains(&reference.to) {
                    lost += 1;
                }
                span.map(|span| reference.span = span).is_some()
            });
            holder
                .references
                .retain(|reference| !dropped.contains(&reference.to));
        }
        fragment
            .references
            .retain(|holder| !holder.references.is_empty());
        // The comments the host shows, at their place; the text is the
        // fence's, without the indentation of a list item.
        fragment.comments.retain_mut(|comment| {
            let Some(span) = self.span(comment.span) else {
                return false;
            };
            comment.span = span;
            if comment
                .attached_to
                .as_ref()
                .is_some_and(|id| dropped.contains(id))
            {
                comment.attached_to = None;
            }
            true
        });
        fragment.file = FileInfo {
            path: path.to_owned(),
            stem: None,
            syntactic: false,
            attributes: Default::default(),
        };
        (fragment, lost)
    }

    /// Puts each closure of the arguments of a call at its place in the host;
    /// false where nothing is written of one.
    fn arguments(&self, arguments: &mut [Argument]) -> bool {
        arguments.iter_mut().all(|argument| {
            let Some(span) = argument.function else {
                return true;
            };
            argument.function = self.written(span);
            argument.function.is_some()
        })
    }

    /// The host span of a span of the fence's file where the code is written,
    /// a hidden line included; `None` for the wrapper alone.
    fn written(&self, span: Span) -> Option<Span> {
        let [from, to] = [span.start, span.end].map(|at| self.offset(at));
        let [start, end] = self.text.written(from?, to?)?;
        Some(Span {
            start: self.lines.position(start),
            end: self.lines.position(end),
        })
    }
}

/// The lines of a host file, to turn the byte offsets of a mapping into
/// positions.
pub(super) struct Lines {
    starts: Vec<usize>,
}

impl Lines {
    pub(super) fn of(text: &str) -> Self {
        let starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(at, _)| at + 1))
            .collect();
        Self { starts }
    }

    pub(super) fn position(&self, offset: usize) -> Position {
        let line = self.starts.partition_point(|start| *start <= offset);
        let start = self.starts.get(line.wrapping_sub(1)).copied().unwrap_or(0);
        Position {
            line: u32::try_from(line).unwrap_or(u32::MAX),
            col: u32::try_from(offset - start + 1).unwrap_or(u32::MAX),
        }
    }
}
