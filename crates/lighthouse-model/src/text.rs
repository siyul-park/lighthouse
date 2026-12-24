use std::path::Path;

pub use lighthouse_protocol::{LineIndex, Position, Span};

/// The unit in which a SARIF run counts columns (`columnKind`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ColumnUnit {
    /// UTF-16 code units, the unit Lighthouse assumes for a log that does not
    /// say.
    #[default]
    Utf16,
    /// Unicode code points.
    CodePoints,
    /// Bytes, as the tools that do not process text as UTF-16 count.
    Bytes,
}

/// The dominant line ending of a text: CRLF when most of its lines end in it.
pub fn eol_of(text: &str) -> &'static str {
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count();
    if lf > 0 && crlf * 2 > lf {
        "\r\n"
    } else {
        "\n"
    }
}

/// `at` with its byte column turned into a count of UTF-16 code units of the
/// line in `text`; a position outside the text is returned as it is.
pub fn utf16_position(text: &str, at: Position) -> Position {
    let Some(line) = line_of(text, at.line) else {
        return at;
    };
    let end = (at.col.saturating_sub(1) as usize).min(line.len());
    let col = line.get(..end).map_or(at.col, |head| {
        u32::try_from(head.encode_utf16().count()).map_or(at.col, |n| n + 1)
    });
    Position { col, ..at }
}

/// `at` with its column, counted in `unit` on the line in `text`, turned into
/// a byte column: the reverse of [`utf16_position`]. A column past the end of
/// the line is clamped to it, and a position outside the text is returned as
/// it is.
pub fn byte_position(text: &str, at: Position, unit: ColumnUnit) -> Position {
    let Some(line) = line_of(text, at.line) else {
        return at;
    };
    let wanted = at.col.saturating_sub(1) as usize;
    let mut counted = 0;
    let mut bytes = line.len();
    for (offset, ch) in line.char_indices() {
        if counted >= wanted {
            bytes = offset;
            break;
        }
        counted += match unit {
            ColumnUnit::Utf16 => ch.len_utf16(),
            ColumnUnit::CodePoints => 1,
            ColumnUnit::Bytes => ch.len_utf8(),
        };
    }
    Position {
        col: u32::try_from(bytes).map_or(at.col, |n| n + 1),
        ..at
    }
}

/// `text` with every run of whitespace turned into one space and the ends
/// trimmed: what the text says, whatever its layout.
pub fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `path` with `/` as its separator, as documents and reports spell paths.
pub fn slashed(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// The 1-based line `number` of `text` as columns count it: a byte order mark
/// is no part of the first.
fn line_of(text: &str, number: u32) -> Option<&str> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    text.split('\n').nth(number.saturating_sub(1) as usize)
}
