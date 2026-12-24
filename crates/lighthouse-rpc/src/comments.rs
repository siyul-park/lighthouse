//! What the host makes of the comments a provider lexed, by one rule for every
//! language: which lines are one comment, which declaration a comment
//! documents, and how far a declaration reaches over the comments around it.

use std::{ops::Range, path::Path};

use lighthouse_model::{
    Span, annotation,
    ucm::{Comment, MODULE_BODY, SymbolId},
};
use lighthouse_protocol::{Comments, Fragment, LineIndex};

/// A comment, or the lines of one, as it stands in the text.
struct Found {
    at: Range<usize>,
    kind: Kind,
    /// Only blanks and other such comments stand before it on its line.
    alone: bool,
    documents: Option<SymbolId>,
}

impl Found {
    /// Whether `next` is a further line of this comment.
    fn continues(&self, next: &Self, text: &str) -> bool {
        self.alone
            && next.alone
            && self.kind == next.kind
            && !matches!(self.kind, Kind::Block | Kind::Directive)
            && adjacent(&text[self.at.end..next.at.start])
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Line,
    /// `///`, which documents what follows.
    Outer,
    /// `//!` or `/*!`, which speaks of what holds it.
    Inner,
    /// A line comment that holds a suppression directive.
    Directive,
    Block,
}

impl Kind {
    fn of(comment: &str, syntax: &Comments) -> Self {
        let line = syntax.line_comment.as_deref();
        if Comment::is_inner(comment) {
            Self::Inner
        } else if !line.is_some_and(|token| comment.starts_with(token)) {
            Self::Block
        } else if comment.starts_with("///") && !comment.starts_with("////") {
            Self::Outer
        } else if annotation::directives(comment, syntax).is_empty() {
            Self::Line
        } else {
            Self::Directive
        }
    }
}

/// Takes the comments of `fragment`, whose text is `text`, joins the lines of
/// one comment, attaches what documents a symbol to it, and draws the extents
/// over the comments that lead and trail them. `Err` says which span of the
/// provider's is none of `within`, which names the text.
pub(crate) fn settle(
    file: &Path,
    (text, within): (&str, &str),
    syntax: &Comments,
    fragment: &mut Fragment,
) -> Result<Vec<Comment>, String> {
    let lines = LineIndex::new(text);
    let range = |what: &str, span: Span| {
        let at = span.start;
        lines
            .range(span)
            .ok_or_else(|| format!("placed {what} at {}:{}, outside {within}", at.line, at.col))
    };
    let mut spans = std::mem::take(&mut fragment.comments);
    spans.sort_unstable();
    let mut found: Vec<Found> = Vec::with_capacity(spans.len());
    for span in spans {
        let at = range("a comment", span)?;
        if found.last().is_some_and(|last| at.start < last.at.end) {
            let at = span.start;
            return Err(format!(
                "placed a comment at {}:{}, inside another of {within}",
                at.line, at.col
            ));
        }
        let line = lines.line_start(at.start);
        let beside = found.last().filter(|last| last.at.end > line);
        let before = beside.map_or(line, |last| last.at.end);
        let next = Found {
            alone: beside.is_none_or(|last| last.alone) && blank(&text[before..at.start]),
            kind: Kind::of(&text[at.clone()], syntax),
            documents: None,
            at,
        };
        match found.last_mut() {
            Some(last) if last.continues(&next, text) => last.at.end = next.at.end,
            _ => found.push(next),
        }
    }
    for symbol in &mut fragment.symbols {
        let name = range("a symbol", symbol.span)?.start;
        let own = match symbol.extent {
            Some(extent) => range("a symbol", extent)?,
            None => lines.line_start(name)..name,
        };
        let lead = leading(&found, text, own.start);
        let until = found.partition_point(|c| c.at.end <= name);
        if lead < until && symbol.name != MODULE_BODY {
            let id = SymbolId::parse(&symbol.id)
                .ok_or_else(|| format!("gave a malformed symbol id `{}`", symbol.id))?;
            attach(&mut found[lead..until], &id);
        }
        if let Some(extent) = &mut symbol.extent {
            if let Some(first) = found.get(lead)
                && first.at.start < own.start
            {
                extent.start = lines.position(first.at.start);
            }
            extent.end = lines.position(trailing(&found, text, own.end));
        }
    }
    Ok(found
        .into_iter()
        .map(|comment| Comment {
            file: file.to_owned(),
            span: Span {
                start: lines.position(comment.at.start),
                end: lines.position(comment.at.end),
            },
            text: text[comment.at].replace("\r\n", "\n"),
            attached_to: comment.documents,
        })
        .collect())
}

/// The index of the first comment that leads what starts at `at`: each stands
/// alone, on the line of the next or the one above it.
fn leading(found: &[Found], text: &str, mut at: usize) -> usize {
    let mut first = found.partition_point(|c| c.at.end <= at);
    while let Some(comment) = first.checked_sub(1).map(|n| &found[n])
        && comment.alone
        && comment.kind != Kind::Inner
        && adjacent(&text[comment.at.end..at])
    {
        at = comment.at.start;
        first -= 1;
    }
    first
}

/// The end of what ends at `at`, with the comments that follow it on its line.
fn trailing(found: &[Found], text: &str, mut at: usize) -> usize {
    for comment in &found[found.partition_point(|c| c.at.start < at)..] {
        let between = &text[at..comment.at.start];
        if between.contains('\n') || !blank(between) {
            break;
        }
        at = comment.at.end;
    }
    at
}

/// Attaches to `id` the last comment above where its span starts that stands alone; when
/// that is a directive, the last that is not one as well. A comment stays with
/// the first declaration that asks for it.
fn attach(above: &mut [Found], id: &SymbolId) {
    let last = above.iter().rposition(|c| c.alone);
    let prose = above
        .iter()
        .rposition(|c| c.alone && c.kind != Kind::Directive);
    for at in [last, prose].into_iter().flatten() {
        above[at].documents.get_or_insert_with(|| id.clone());
    }
}

/// Whether only blanks stand between two places on one line or on two that
/// follow each other.
fn adjacent(between: &str) -> bool {
    blank(between) && between.matches('\n').count() < 2
}

fn blank(text: &str) -> bool {
    text.chars().all(char::is_whitespace)
}

#[cfg(test)]
mod tests;
