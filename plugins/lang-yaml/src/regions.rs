//! The text of a string scalar, and the host bytes each of its bytes stands
//! for: plain, quoted (with escapes and line folding) and block scalars.

use lighthouse_protocol::TextOffsets;
/// The decoded text of a scalar, with where each byte came from.
pub(crate) struct MappedScalar {
    pub(crate) text: String,
    pub(crate) offsets: TextOffsets,
}

pub(crate) fn map_scalar(
    host: &str,
    raw: &str,
    start: usize,
    value: &str,
) -> Result<MappedScalar, String> {
    let leading = raw.len() - raw.trim_start().len();
    let trim = raw.trim();
    let at = start + leading;
    // The span of a block scalar starts at its text, after the header: its
    // style is the header's, whatever the first character of the text is.
    if follows_block_header(host, at) {
        // The span starts at the first text, after the blank lines the value
        // begins with: those are read from the line after the header.
        if value.starts_with('\n') {
            let from = after_header(host, at);
            return body_map(&host[from..start + raw.len()], from, value);
        }
        return body_map(raw, start, value);
    }
    if trim == value {
        let mut offsets = TextOffsets::with_capacity(value.len());
        for (offset, ch) in trim.char_indices() {
            offsets.push(ch, at + offset, at + offset + ch.len_utf8());
        }
        return Ok(mapped(value, offsets));
    }
    if (trim.starts_with('"') && trim.ends_with('"'))
        || (trim.starts_with('\'') && trim.ends_with('\''))
    {
        return quoted_map(trim, at, value);
    }
    if value.contains('\n') || raw.contains('\n') {
        return body_map(raw, start, value);
    }
    Err(format!(
        "cannot map decoded scalar to exact host bytes: raw={trim:?}, value={value:?}, span={start}..{}",
        start + raw.len()
    ))
}

/// Whether the scalar written as `raw` at `at` is an alias: one `*name`, which
/// no plain scalar starts with, and not the text of a block scalar.
pub(crate) fn is_alias(host: &str, raw: &str, at: usize) -> bool {
    let trim = raw.trim();
    let leading = raw.len() - raw.trim_start().len();
    trim.starts_with('*')
        && !trim.contains(char::is_whitespace)
        && !follows_block_header(host, at + leading)
}

/// Whether the text at `at` is the body of a block scalar: it starts its line,
/// and the last line before that is not blank ends with a block header (`|`, `>-`, `|2+`, optionally
/// followed by a comment).
fn follows_block_header(host: &str, at: usize) -> bool {
    let line = host[..at].rfind('\n').map_or(0, |newline| newline + 1);
    if !host[line..at].trim().is_empty() || line == 0 {
        return false;
    }
    let before = host[..line - 1]
        .rsplit('\n')
        .find(|before| !before.trim().is_empty())
        .unwrap_or_default();
    // A comment starts at a `#` after white space, a tab as well.
    let comment = before
        .match_indices('#')
        .find(|(at, _)| before[..*at].ends_with([' ', '\t']));
    let code = comment.map_or(before, |(at, _)| &before[..at]).trim();
    let token = code.rsplit(char::is_whitespace).next().unwrap_or(code);
    token.starts_with(['|', '>'])
        && token.len() <= 3
        && token[1..]
            .chars()
            .all(|ch| ch.is_ascii_digit() || matches!(ch, '+' | '-'))
}

/// Where the line after the block header starts, for a body whose text is at
/// `at`: after the last line before it that is not blank.
fn after_header(host: &str, at: usize) -> usize {
    let line = host[..at].rfind('\n').map_or(0, |newline| newline + 1);
    let header = host[..line].trim_end().len();
    host[header..]
        .find('\n')
        .map_or(line, |end| header + end + 1)
}

/// How many bytes of `raw`, which starts at `at`, a quoted scalar takes: up
/// to its closing quote. `None` for any other scalar, a block scalar whose text
/// starts with a quote among them.
pub(crate) fn quoted_length(host: &str, raw: &str, at: usize) -> Option<usize> {
    let leading = raw.len() - raw.trim_start().len();
    let trim = &raw[leading..];
    let quote = trim.chars().next().filter(|ch| matches!(ch, '"' | '\''))?;
    if follows_block_header(host, at + leading) {
        return None;
    }
    let mut chars = trim.char_indices().skip(1);
    while let Some((at, ch)) = chars.next() {
        match ch {
            '\\' if quote == '"' => {
                chars.next();
            }
            ch if ch == quote => {
                let next = trim[at + 1..].chars().next();
                if quote == '\'' && next == Some('\'') {
                    chars.next();
                } else {
                    return Some(leading + at + 1);
                }
            }
            _ => {}
        }
    }
    None
}

fn mapped(text: &str, offsets: TextOffsets) -> MappedScalar {
    MappedScalar {
        text: text.to_owned(),
        offsets,
    }
}

fn quoted_map(raw: &str, start: usize, value: &str) -> Result<MappedScalar, String> {
    let bytes = raw.as_bytes();
    let quote = bytes[0];
    let mut offsets = TextOffsets::with_capacity(value.len());
    let mut raw_at = 1;
    let raw_end = raw.len() - 1;
    for ch in value.chars() {
        if raw_at >= raw_end {
            return Err("quoted scalar ends before its decoded value".to_owned());
        }
        let from = raw_at;
        if quote == b'\'' && bytes.get(raw_at..raw_at + 2) == Some(b"''") {
            raw_at += 2;
        } else if quote == b'"' && bytes[raw_at] == b'\\' {
            if !quoted_escape(raw, &mut raw_at, raw_end)? {
                continue;
            }
        } else if matches!(bytes[raw_at], b'\n' | b'\r') {
            quoted_fold(raw, &mut raw_at, raw_end, ch)?;
        } else {
            let raw_char = raw
                .get(raw_at..)
                .and_then(|tail| tail.chars().next())
                .ok_or_else(|| "invalid UTF-8 in scalar".to_owned())?;
            if raw_char != ch {
                return Err("quoted scalar source map does not match decoded value".to_owned());
            }
            raw_at += raw_char.len_utf8();
        }
        offsets.push(ch, start + from, start + raw_at);
    }
    if raw_at != raw_end {
        let remaining = raw
            .get(raw_at..raw_end)
            .ok_or_else(|| "quoted scalar has unmapped trailing source bytes".to_owned())?;
        if !remaining.chars().all(char::is_whitespace) {
            return Err("quoted scalar has unmapped trailing source bytes".to_owned());
        }
    }
    Ok(mapped(value, offsets))
}

fn quoted_fold(raw: &str, raw_at: &mut usize, raw_end: usize, ch: char) -> Result<(), String> {
    let bytes = raw.as_bytes();
    let newline = *bytes
        .get(*raw_at)
        .ok_or_else(|| "quoted scalar ends before its decoded value".to_owned())?;
    *raw_at += 1;
    if newline == b'\r' && bytes.get(*raw_at) == Some(&b'\n') {
        *raw_at += 1;
    }
    while *raw_at < raw_end && matches!(bytes[*raw_at], b' ' | b'\t') {
        *raw_at += 1;
    }
    if !matches!(ch, ' ' | '\n') {
        return Err("quoted scalar folding does not match decoded value".to_owned());
    }
    Ok(())
}

/// Moves `raw_at` past the escape sequence it stands at. False when the
/// sequence decodes to no character (an escaped line break).
fn quoted_escape(raw: &str, raw_at: &mut usize, raw_end: usize) -> Result<bool, String> {
    let bytes = raw.as_bytes();
    *raw_at += 1;
    let escape = *bytes
        .get(*raw_at)
        .ok_or_else(|| "unfinished YAML escape".to_owned())?;
    *raw_at += 1;
    let digits = match escape {
        b'0' | b'a' | b'b' | b't' | b'\t' | b'v' | b'n' | b'f' | b'r' | b'e' | b' ' | b'"'
        | b'/' | b'\\' | b'N' | b'_' | b'L' | b'P' => 0,
        b'x' => 2,
        b'u' => 4,
        b'U' => 8,
        b'\n' | b'\r' => {
            if escape == b'\r' && bytes.get(*raw_at) == Some(&b'\n') {
                *raw_at += 1;
            }
            while *raw_at < raw_end && bytes[*raw_at].is_ascii_whitespace() {
                *raw_at += 1;
            }
            return Ok(false);
        }
        _ => return Err("unknown YAML escape sequence".to_owned()),
    };
    let hex = raw
        .get(*raw_at..*raw_at + digits)
        .filter(|hex| hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or_else(|| "invalid YAML escape digits".to_owned())?;
    *raw_at += hex.len();
    Ok(true)
}

/// A multi-line plain scalar, whose line breaks fold into spaces: each decoded
/// character is the next one of the source that equals it, or the next white
/// space for white space.
fn body_map(raw: &str, start: usize, value: &str) -> Result<MappedScalar, String> {
    let mut cursor = 0;
    let mut offsets = TextOffsets::with_capacity(value.len());
    for ch in value.chars() {
        let rest = &raw[cursor..];
        let exact = rest.char_indices().find(|(_, candidate)| *candidate == ch);
        let found = exact.or_else(|| {
            ch.is_whitespace()
                .then(|| {
                    rest.char_indices()
                        .find(|(_, candidate)| candidate.is_whitespace())
                })
                .flatten()
        });
        let Some((relative, source_char)) = found else {
            return Err(format!("YAML decoded scalar cannot be mapped at {ch:?}"));
        };
        let from = cursor + relative;
        let to = from + source_char.len_utf8();
        offsets.push(ch, start + from, start + to);
        cursor = to;
    }
    Ok(mapped(value, offsets))
}
