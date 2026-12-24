//! Comments of a source file. syn drops everything but doc comments, so the
//! text is scanned directly: strings, raw strings and character literals are
//! skipped so that `"//"` in a literal is no comment.

use lighthouse_protocol::{Position, Span};

struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
    line: u32,
    line_start: usize,
}

impl Iterator for Cursor<'_> {
    type Item = Span;

    fn next(&mut self) -> Option<Span> {
        while self.at < self.bytes.len() {
            match (self.bytes[self.at], self.peek(1)) {
                (b'/', Some(b'/')) => return Some(self.line_comment()),
                (b'/', Some(b'*')) => return Some(self.block_comment()),
                (b'"', _) => self.string(),
                (b'r' | b'b', _) if self.raw_string_start().is_some() => self.raw_string(),
                (b'\'', _) => self.quote(),
                _ => self.bump(),
            }
        }
        None
    }
}

impl Cursor<'_> {
    fn peek(&self, ahead: usize) -> Option<u8> {
        self.bytes.get(self.at + ahead).copied()
    }

    /// A `'` starts a character literal or a lifetime; only the literal can hide
    /// a `/`.
    fn quote(&mut self) {
        self.bump();
        match (self.peek(0), self.peek(1)) {
            (Some(b'\\'), _) => {
                while self.at < self.bytes.len() && self.bytes[self.at] != b'\'' {
                    self.bump();
                }
                if self.at < self.bytes.len() {
                    self.bump();
                }
            }
            (Some(c), Some(b'\'')) if c != b'\n' => {
                self.bump();
                self.bump();
            }
            _ => {}
        }
    }

    /// Moves one byte, tracking lines.
    fn bump(&mut self) {
        if self.bytes[self.at] == b'\n' {
            self.line += 1;
            self.line_start = self.at + 1;
        }
        self.at += 1;
    }

    /// Number of `#` of a raw string starting at the cursor (`r"`, `r#"`, `br"`),
    /// and the length of its prefix, when one starts here and is not the tail of
    /// an identifier.
    fn raw_string_start(&self) -> Option<(usize, usize)> {
        let before = self.at.checked_sub(1).and_then(|i| self.bytes.get(i));
        if before.is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_') {
            return None;
        }
        let mut at = 0;
        if self.peek(at) == Some(b'b') {
            at += 1;
        }
        if self.peek(at) != Some(b'r') {
            return None;
        }
        at += 1;
        let mut hashes = 0;
        while self.peek(at + hashes) == Some(b'#') {
            hashes += 1;
        }
        (self.peek(at + hashes) == Some(b'"')).then_some((hashes, at + hashes + 1))
    }

    fn line_comment(&mut self) -> Span {
        let start = self.location();
        while self.at < self.bytes.len()
            && self.bytes[self.at] != b'\n'
            && !self.bytes[self.at..].starts_with(b"\r\n")
        {
            self.bump();
        }
        Span {
            start,
            end: self.location(),
        }
    }

    fn location(&self) -> Position {
        let col = self.at - self.line_start + 1;
        Position {
            line: self.line,
            col: u32::try_from(col).unwrap_or(u32::MAX),
        }
    }

    fn block_comment(&mut self) -> Span {
        let start = self.location();
        let mut depth = 0usize;
        while self.at < self.bytes.len() {
            match (self.bytes[self.at], self.peek(1)) {
                (b'/', Some(b'*')) => {
                    depth += 1;
                    self.bump();
                    self.bump();
                }
                (b'*', Some(b'/')) => {
                    depth -= 1;
                    self.bump();
                    self.bump();
                    if depth == 0 {
                        break;
                    }
                }
                _ => self.bump(),
            }
        }
        Span {
            start,
            end: self.location(),
        }
    }

    fn string(&mut self) {
        self.bump();
        while self.at < self.bytes.len() {
            match self.bytes[self.at] {
                b'\\' => {
                    self.bump();
                    if self.at < self.bytes.len() {
                        self.bump();
                    }
                }
                b'"' => {
                    self.bump();
                    return;
                }
                _ => self.bump(),
            }
        }
    }

    fn raw_string(&mut self) {
        let Some((hashes, prefix)) = self.raw_string_start() else {
            self.bump();
            return;
        };
        for _ in 0..prefix {
            self.bump();
        }
        while self.at < self.bytes.len() {
            if self.bytes[self.at] == b'"' && (1..=hashes).all(|i| self.peek(i) == Some(b'#')) {
                for _ in 0..=hashes {
                    self.bump();
                }
                return;
            }
            self.bump();
        }
    }
}

/// The comments of `text` in source order.
pub(crate) fn scan(text: &str) -> Vec<Span> {
    Cursor {
        bytes: text.as_bytes(),
        at: 0,
        line: 1,
        line_start: text.len() - text.trim_start_matches('\u{feff}').len(),
    }
    .collect()
}

#[cfg(test)]
mod tests;
