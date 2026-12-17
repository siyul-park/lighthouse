//! The comments of a YAML stream. The parser drops them, so a comment is a
//! `#` that starts a line or follows a blank, outside every scalar the parser
//! read: a scalar's span holds its `#` (a block scalar's text, a quoted or
//! plain scalar's), and what lies between the scalars is syntax and comments.

use std::ops::Range;

use lighthouse_protocol::{Comment, Position, Span};
use saphyr::{MarkedYaml, YamlData};

use crate::provider::Walk;

/// The comments of `text`, whose documents are `documents`: adjacent line
/// comments form one comment.
pub(crate) fn of(
    text: &str,
    walk: &Walk<'_>,
    documents: &[MarkedYaml<'_>],
) -> Result<Vec<Comment>, String> {
    let mut scalars = Vec::new();
    for document in documents {
        collect(walk, document, &mut scalars)?;
    }
    scalars.sort_by_key(|range| range.start);
    let mut found: Vec<Range<usize>> = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        if let Some(start) = comment_in(line, at, &scalars) {
            let end = at + line.trim_end_matches(['\n', '\r']).len();
            match found.last_mut() {
                Some(last)
                    if text[last.end..start].trim() == "" && lines_between(text, last, start) =>
                {
                    last.end = end;
                }
                _ => found.push(start..end),
            }
        }
        at += line.len();
    }
    Ok(found
        .into_iter()
        .map(|range| Comment {
            span: Span {
                start: position(text, range.start),
                end: position(text, range.end),
            },
            text: text[range].to_owned(),
            attached_to: None,
        })
        .collect())
}

/// Whether the comment that starts at `start` is on the line after `last`.
fn lines_between(text: &str, last: &Range<usize>, start: usize) -> bool {
    text[last.end..start]
        .bytes()
        .filter(|b| *b == b'\n')
        .count()
        == 1
}

/// The offset of the first `#` of `line` (which starts at `at`) that starts a
/// comment: at the line's start or after a blank, and in no scalar.
fn comment_in(line: &str, at: usize, scalars: &[Range<usize>]) -> Option<usize> {
    let mut previous = None;
    for (offset, ch) in line.char_indices() {
        let blank_before = previous.is_none_or(|p: char| p.is_whitespace());
        previous = Some(ch);
        if ch == '#' && blank_before && !inside(scalars, at + offset) {
            return Some(at + offset);
        }
    }
    None
}

/// Whether `offset` lies in one of `scalars`, ordered by their starts.
fn inside(scalars: &[Range<usize>], offset: usize) -> bool {
    let after = scalars.partition_point(|range| range.start <= offset);
    scalars[..after]
        .iter()
        .rev()
        .any(|range| offset < range.end)
}

/// The byte ranges of the scalars below `node`: its leaves, keys included.
fn collect(
    walk: &Walk<'_>,
    node: &MarkedYaml<'_>,
    out: &mut Vec<Range<usize>>,
) -> Result<(), String> {
    match &node.data {
        YamlData::Mapping(mapping) => {
            for (key, value) in mapping {
                collect(walk, key, out)?;
                collect(walk, value, out)?;
            }
        }
        YamlData::Sequence(sequence) => {
            for item in sequence {
                collect(walk, item, out)?;
            }
        }
        _ => {
            let (start, end) = walk.range(node)?;
            out.push(start..end);
        }
    }
    Ok(())
}

fn position(text: &str, offset: usize) -> Position {
    let before = &text[..offset];
    let line = before.bytes().filter(|byte| *byte == b'\n').count() as u32 + 1;
    let column = before
        .rfind('\n')
        .map_or(before.len(), |start| before.len() - start - 1) as u32
        + 1;
    Position { line, col: column }
}
