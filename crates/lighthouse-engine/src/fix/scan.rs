//! Which bracket a declaration sits in. Moving or reordering is only safe
//! between declarations of the same container: the same file level, the same
//! `impl` or class body. The scan reads brackets the way C-family and Rust
//! sources write them, skipping comments, strings and characters, so it needs
//! no parser; a language that does not bracket its bodies has one container,
//! and the re-check after the edit is what catches a wrong guess.

/// The innermost bracket pair around an offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Container {
    /// Offset of the opening bracket; `None` at file level.
    pub(crate) open: Option<usize>,
    /// The closing paren of a `(` group, such as Go's `const ( ... )` block:
    /// its members depend on their place and are never moved one by one. The
    /// declarations directly inside one are the specs of a grouped
    /// declaration; a language without such groups has none there.
    pub(crate) group: Option<usize>,
}

/// The bracket structure of one text.
pub(crate) struct Containers {
    frames: Vec<Frame>,
}

impl Containers {
    /// `language` decides what a comment or a string looks like: block
    /// comments nest and raw strings use `r#"..."#` only in Rust, a backtick
    /// quotes only in Go and the other languages that have raw strings; an
    /// unknown language is read like C.
    pub(crate) fn new(text: &str, language: &str) -> Self {
        let rust = language == "rust";
        let bytes = text.as_bytes();
        let mut frames = Vec::new();
        let mut stack: Vec<(usize, u8, usize)> = Vec::new();
        // Where the declaration being read began: the first code after the
        // last `;`, `{` or `}` at the level of a `{` or of the file.
        let mut head = None;
        let mut at = 0;
        while at < bytes.len() {
            let byte = bytes[at];
            let comment = byte == b'/' && matches!(bytes.get(at + 1), Some(b'/' | b'*'));
            if head.is_none() && !comment && !byte.is_ascii_whitespace() {
                head = Some(at);
            }
            let among = stack.last().is_none_or(|s| s.1 == b'{');
            at = match byte {
                b'/' if bytes.get(at + 1) == Some(&b'/') => line_end(bytes, at),
                b'/' if bytes.get(at + 1) == Some(&b'*') => block_end(bytes, at, rust),
                b'"' => quoted_end(bytes, at, b'"'),
                b'`' if !rust => quoted_end(bytes, at, b'`'),
                b'r' if rust => raw_string(bytes, at).unwrap_or(at + 1),
                b'\'' if rust || language == "go" => char_end(bytes, at),
                b'{' | b'(' | b'[' => {
                    stack.push((at, byte, head.unwrap_or(at)));
                    if byte == b'{' {
                        head = None;
                    }
                    at + 1
                }
                b'}' | b')' | b']' => {
                    if let Some((open, kind, head)) = stack.pop()
                        && closes(kind, byte)
                    {
                        frames.push(Frame {
                            open,
                            close: at,
                            group: kind == b'(',
                            head,
                            parent: None,
                        });
                    }
                    // A `}` ends a declaration, and so does the `]` of an
                    // inner attribute, `#![..]`.
                    let outer = stack.last().is_none_or(|s| s.1 == b'{');
                    let inner = head.is_some_and(|h| text[h..].starts_with("#!"));
                    if byte == b'}' || (byte == b']' && outer && inner) {
                        head = None;
                    }
                    at + 1
                }
                b';' if among => {
                    head = None;
                    at + 1
                }
                _ => at + 1,
            };
        }
        // In the order they open, a pair's parent is the nearest earlier pair
        // that is still open.
        frames.sort_by_key(|f| f.open);
        let mut around: Vec<usize> = Vec::new();
        for n in 0..frames.len() {
            while around
                .last()
                .is_some_and(|&p| frames[p].close < frames[n].open)
            {
                around.pop();
            }
            frames[n].parent = around.last().copied();
            around.push(n);
        }
        Self { frames }
    }

    /// Where the declaration whose bracket opens at `open` begins, and where
    /// the bracket closes.
    pub(crate) fn declaration(&self, open: usize) -> Option<(usize, usize)> {
        let at = self.frames.binary_search_by_key(&open, |f| f.open).ok()?;
        Some((self.frames[at].head, self.frames[at].close))
    }

    /// The bracket of the body of the declaration that begins at `head`: where
    /// it opens and closes.
    pub(crate) fn body(&self, text: &str, head: usize) -> Option<(usize, usize)> {
        let from = self.frames.partition_point(|f| f.open < head);
        self.frames[from..]
            .iter()
            .find(|f| f.head == head && text[f.open..].starts_with('{'))
            .map(|f| (f.open, f.close))
    }

    /// The innermost pair that has `offset` strictly between its brackets.
    pub(crate) fn at(&self, offset: usize) -> Container {
        // The last pair opened before the offset is inside the innermost pair
        // around it, or is it.
        let mut at = self
            .frames
            .partition_point(|f| f.open < offset)
            .checked_sub(1);
        while let Some(n) = at.filter(|&n| self.frames[n].close < offset) {
            at = self.frames[n].parent;
        }
        let inner = at.map(|n| &self.frames[n]);
        Container {
            open: inner.map(|f| f.open),
            group: inner.filter(|f| f.group).map(|f| f.close),
        }
    }
}

struct Frame {
    open: usize,
    close: usize,
    group: bool,
    /// Where the declaration it belongs to begins.
    head: usize,
    /// The pair around this one, by place in `frames`.
    parent: Option<usize>,
}

fn closes(open: u8, close: u8) -> bool {
    matches!((open, close), (b'{', b'}') | (b'(', b')') | (b'[', b']'))
}

fn line_end(bytes: &[u8], from: usize) -> usize {
    bytes[from..]
        .iter()
        .position(|&b| b == b'\n')
        .map_or(bytes.len(), |n| from + n)
}

/// The end of a block comment; Rust nests them, the others end at the first `*/`.
fn block_end(bytes: &[u8], from: usize, nested: bool) -> usize {
    let (mut depth, mut at) = (0usize, from);
    while at < bytes.len() {
        if bytes[at..].starts_with(b"/*") && (nested || depth == 0) {
            depth += 1;
            at += 2;
        } else if bytes[at..].starts_with(b"*/") {
            depth -= 1;
            at += 2;
            if depth == 0 {
                return at;
            }
        } else {
            at += 1;
        }
    }
    bytes.len()
}

fn quoted_end(bytes: &[u8], from: usize, quote: u8) -> usize {
    let mut at = from + 1;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' if quote == b'"' => at += 2,
            b if b == quote => return at + 1,
            _ => at += 1,
        }
    }
    bytes.len()
}

/// The end of a Rust raw string `r#"..."#` starting at `from`.
fn raw_string(bytes: &[u8], from: usize) -> Option<usize> {
    let hashes = bytes[from + 1..].iter().take_while(|&&b| b == b'#').count();
    if bytes.get(from + 1 + hashes) != Some(&b'"') {
        return None;
    }
    if from > 0 && (bytes[from - 1].is_ascii_alphanumeric() || bytes[from - 1] == b'_') {
        return None;
    }
    let mut close = vec![b'"'];
    close.extend(std::iter::repeat_n(b'#', hashes));
    let body = from + 2 + hashes;
    bytes[body..]
        .windows(close.len())
        .position(|w| w == close.as_slice())
        .map(|n| body + n + close.len())
}

/// The end of a character literal, or just past the quote when it is a
/// lifetime or a label.
fn char_end(bytes: &[u8], from: usize) -> usize {
    let rest = &bytes[from + 1..];
    let end = match rest.first() {
        Some(b'\\') => rest.iter().skip(1).position(|&b| b == b'\'').map(|n| n + 2),
        Some(_) => {
            let width = utf8_width(rest[0]);
            (rest.get(width) == Some(&b'\'')).then_some(width + 1)
        }
        None => None,
    };
    end.map_or(from + 1, |n| from + 1 + n)
}

fn utf8_width(first: u8) -> usize {
    match first {
        0xF0.. => 4,
        0xE0.. => 3,
        0xC0.. => 2,
        _ => 1,
    }
}
