//! The comments of a YAML stream. The parser drops them, so a comment is a
//! `#` that starts a line or follows a blank, outside every scalar the parser
//! read: a scalar's span holds its `#` (a block scalar's text, a quoted or
//! plain scalar's), and what lies between the scalars is syntax and comments.

use std::ops::Range;

use lighthouse_protocol::{LineIndex, Span};
use saphyr::{MarkedYaml, YamlData};

use crate::provider::Walk;

/// The comments of `text`, whose documents are `documents`: adjacent line
/// comments form one comment.
pub(crate) fn of(
    text: &str,
    walk: &Walk<'_>,
    documents: &[MarkedYaml<'_>],
) -> Result<Vec<Span>, String> {
    let mut scalars = Vec::new();
    for document in documents {
        collect(walk, document, &mut scalars)?;
    }
    scalars.sort_by_key(|range| range.start);
    let lines = LineIndex::new(text);
    let mut found = Vec::new();
    // A byte order mark is no text of the first line.
    let mut at = text.len() - text.trim_start_matches('\u{feff}').len();
    for line in text[at..].split_inclusive('\n') {
        if let Some(start) = comment_in(line, at, &scalars) {
            let end = at + line.trim_end_matches(['\n', '\r']).len();
            found.push(Span {
                start: lines.position(start),
                end: lines.position(end),
            });
        }
        at += line.len();
    }
    Ok(found)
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
        YamlData::Tagged(_, inner) => collect(walk, inner, out)?,
        _ => {
            let (start, end) = walk.scalar_range(node)?;
            out.push(start..end);
        }
    }
    Ok(())
}
