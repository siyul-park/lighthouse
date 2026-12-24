//! The host bytes each byte of a decoded scalar stands for. The parser says how
//! each scalar is written and where: what is left is to step through its text.

use lighthouse_protocol::TextOffsets;
use saphyr_parser::ScalarStyle;

/// Where a walk through a flow scalar and its decoded text is.
struct Flow<'a> {
    bytes: &'a [u8],
    at: usize,
    chars: std::str::Chars<'a>,
    offsets: TextOffsets,
}

impl Flow<'_> {
    /// The next decoded character, which the bytes `from..to` stand for.
    fn map(&mut self, from: usize, to: usize) -> Result<char, String> {
        let ch = self
            .chars
            .next()
            .ok_or_else(|| "YAML scalar goes on past its decoded value".to_owned())?;
        self.offsets.push(ch, from, to);
        Ok(ch)
    }

    /// The next decoded character, written in the next `length` bytes.
    fn take(&mut self, length: usize) -> Result<(), String> {
        self.map(self.at, self.at + length)?;
        self.at += length;
        Ok(())
    }

    /// A character that stands for itself.
    fn literal(&mut self, host: &str) -> Result<(), String> {
        let written = host[self.at..].chars().next().unwrap_or_default();
        let decoded = self.map(self.at, self.at + written.len_utf8())?;
        self.at += written.len_utf8();
        if decoded == written {
            Ok(())
        } else {
            Err(format!("YAML scalar cannot be mapped at {decoded:?}"))
        }
    }

    /// A run of blanks, folded when it holds a line break.
    fn fold(&mut self) -> Result<(), String> {
        let from = self.at;
        match self.blanks()[..] {
            [] => {
                for at in from..self.at {
                    self.map(at, at + 1)?;
                }
            }
            [newline] => {
                self.map(newline, newline + 1)?;
            }
            [_, ref empty @ ..] => {
                for &newline in empty {
                    self.map(newline, newline + 1)?;
                }
            }
        }
        Ok(())
    }

    /// An escaped line break: it joins the lines, and only the empty lines
    /// after it are line breaks.
    fn join(&mut self) -> Result<(), String> {
        self.at += 1;
        let breaks = self.blanks();
        for &newline in breaks.iter().skip(1) {
            self.map(newline, newline + 1)?;
        }
        Ok(())
    }

    /// Moves past the blanks at `at` and gives the offsets of the line breaks
    /// among them.
    fn blanks(&mut self) -> Vec<usize> {
        let mut breaks = Vec::new();
        while let Some(&byte @ (b' ' | b'\t' | b'\r' | b'\n')) = self.bytes.get(self.at) {
            if byte == b'\n' {
                breaks.push(self.at);
            }
            self.at += 1;
        }
        breaks
    }
}

/// The offsets of `value`, the decoded text of the scalar written in `style` at
/// `start..end` of `host`.
pub(crate) fn map_scalar(
    host: &str,
    (start, end): (usize, usize),
    style: ScalarStyle,
    value: &str,
) -> Result<TextOffsets, String> {
    // A tag alone writes an empty string, whose span holds other syntax.
    if value.is_empty() {
        return Ok(TextOffsets::with_capacity(0));
    }
    match style {
        ScalarStyle::Literal | ScalarStyle::Folded => {
            block_map(host, (start, end), style == ScalarStyle::Folded, value)
        }
        // Without the quotes.
        ScalarStyle::SingleQuoted | ScalarStyle::DoubleQuoted => {
            flow_map(host, (start + 1, end.saturating_sub(1)), style, value)
        }
        ScalarStyle::Plain => flow_map(host, (start, end), style, value),
    }
}

/// How many bytes of `raw`, which starts with a quote, a quoted scalar takes:
/// up to its closing quote. The parser's span goes on to the next token.
pub(crate) fn quoted_length(raw: &str) -> Option<usize> {
    let mut chars = raw.char_indices();
    let (_, quote) = chars.next()?;
    while let Some((at, ch)) = chars.next() {
        match ch {
            '\\' if quote == '"' => {
                chars.next();
            }
            ch if ch == quote => {
                if quote == '\'' && raw[at + 1..].starts_with(quote) {
                    chars.next();
                } else {
                    return Some(at + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// A block scalar: after the indentation of each line, its text is the file's,
/// except for line breaks, which a folded one turns into spaces or drops.
fn block_map(
    host: &str,
    (start, end): (usize, usize),
    folded: bool,
    value: &str,
) -> Result<TextOffsets, String> {
    let mut offsets = TextOffsets::with_capacity(value.len());
    let leading = value.len() - value.trim_start_matches('\n').len();
    if leading == value.len() {
        // No text but line breaks: the last ones of the block.
        let mut breaks: Vec<_> = host[..end].rmatch_indices('\n').take(leading).collect();
        breaks.reverse();
        for (at, _) in breaks {
            offsets.push('\n', at, at + 1);
        }
        for _ in offsets.len()..leading {
            offsets.push('\n', end, end);
        }
        return Ok(offsets);
    }
    let line_start = |at: usize| host[..at].rfind('\n').map_or(0, |newline| newline + 1);
    // The parser's span starts at the first text, at the block's indentation,
    // after the blank lines the value begins with.
    let mut at = line_start(start);
    let indent = start - at;
    for _ in 0..leading {
        at = line_start(at.saturating_sub(1));
    }
    let indented = |at: usize| {
        let spaces = host[at..end].len() - host[at..end].trim_start_matches(' ').len();
        at + spaces.min(indent)
    };
    at = indented(at);
    for ch in value.chars() {
        loop {
            let rest = &host[at..end];
            let carriage = usize::from(rest.starts_with("\r\n"));
            if rest[carriage..].starts_with('\n') {
                let newline = at + carriage;
                at = indented(newline + 1);
                if ch == '\n' || (folded && ch == ' ') {
                    offsets.push(ch, newline, newline + 1);
                    break;
                }
                continue;
            }
            match rest.chars().next() {
                Some(found) if found == ch => {
                    offsets.push(ch, at, at + ch.len_utf8());
                    at += ch.len_utf8();
                }
                // The line break a value ends with and its file does not.
                None if ch == '\n' => offsets.push(ch, end, end),
                _ => return Err(format!("YAML block scalar cannot be mapped at {ch:?}")),
            }
            break;
        }
    }
    Ok(offsets)
}

/// A plain or quoted scalar, whose lines fold alike: the blanks around a line
/// break are dropped, a single break is a space, and each further one a line
/// break. A quoted one also has escapes.
fn flow_map(
    host: &str,
    (start, end): (usize, usize),
    style: ScalarStyle,
    value: &str,
) -> Result<TextOffsets, String> {
    let mut scan = Flow {
        bytes: host
            .get(..end)
            .ok_or_else(|| "invalid YAML source span".to_owned())?
            .as_bytes(),
        at: start,
        chars: value.chars(),
        offsets: TextOffsets::with_capacity(value.len()),
    };
    while scan.at < end {
        match (style, scan.bytes[scan.at], scan.bytes.get(scan.at + 1)) {
            (_, b' ' | b'\t' | b'\r' | b'\n', _) => scan.fold()?,
            (ScalarStyle::SingleQuoted, b'\'', _) => scan.take(2)?,
            (ScalarStyle::DoubleQuoted, b'\\', Some(b'\r' | b'\n')) => scan.join()?,
            (ScalarStyle::DoubleQuoted, b'\\', Some(escape)) => scan.take(match escape {
                b'x' => 4,
                b'u' => 6,
                b'U' => 10,
                _ => 2,
            })?,
            _ => scan.literal(host)?,
        }
    }
    if scan.chars.next().is_some() {
        return Err("YAML scalar ends before its decoded value".to_owned());
    }
    Ok(scan.offsets)
}
