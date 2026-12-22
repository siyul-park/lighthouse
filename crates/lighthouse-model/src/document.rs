use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use serde_json::Value;

use crate::{API_VERSION, Error, Format, Position, documents};

/// A document of the project that is not code, such as a rule of a
/// catalog: a thing with a kind, a name and labels, written at a line of a
/// file. It is the first subject of the model that no language provider
/// states; the engine finds the documents itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    pub file: PathBuf,
    /// Where the name is written.
    pub at: Position,
    /// The document's `kind`, such as `Rule`.
    pub kind: String,
    /// The document's `metadata.name`.
    pub name: String,
    /// The document's `metadata.uid`, when it has one.
    pub uid: Option<String>,
    pub labels: BTreeMap<String, String>,
}

impl Document {
    /// The Lighthouse documents of `text`, the text of `file` (those of this
    /// model's `apiVersion`) with the place each name is written, and the
    /// errors of the parts of the text that could not be read: a part that
    /// fails does not hide the others. A name that cannot be found in its part
    /// stays at the top of the file and is reported as [`Error::Unplaced`].
    pub fn list(format: Format, file: &Path, text: &str) -> (Vec<Self>, Vec<Error>) {
        let label = file.display().to_string();
        let (mut found, mut errors) = (Vec::new(), Vec::new());
        for (first_line, part) in parts(format, text) {
            match documents(format, &label, part) {
                Ok(docs) => {
                    for mut document in docs.iter().filter_map(listing) {
                        document.file = file.to_owned();
                        match locate(format, part, &document.name) {
                            Some(at) => {
                                document.at = Position {
                                    line: first_line + at.line,
                                    col: at.col,
                                };
                            }
                            None => errors.push(Error::Unplaced {
                                path: label.clone(),
                                name: document.name.clone(),
                            }),
                        }
                        found.push(document);
                    }
                }
                Err(e) => errors.push(e),
            }
        }
        (found, errors)
    }
}

/// The text split into its documents, with the number of lines before each:
/// YAML documents are separated by `---`, the other formats hold one.
fn parts(format: Format, text: &str) -> Vec<(u32, &str)> {
    if format != Format::Yaml {
        return vec![(0, text)];
    }
    let mut starts = vec![(0usize, 0u32)];
    let (mut offset, mut line) = (0usize, 0u32);
    for content in text.split_inclusive('\n') {
        if offset > 0 && content.trim_end() == "---" {
            starts.push((offset, line));
        }
        offset += content.len();
        line += 1;
    }
    starts.push((text.len(), line));
    starts
        .windows(2)
        .map(|w| (w[0].1, &text[w[0].0..w[1].0]))
        .collect()
}

/// The identity `doc` declares, if it is a Lighthouse document; the file and
/// place are the caller's to fill in.
fn listing(doc: &Value) -> Option<Document> {
    if doc.get("apiVersion")?.as_str()? != API_VERSION {
        return None;
    }
    let metadata = doc.get("metadata")?;
    let labels = metadata
        .get("labels")
        .and_then(Value::as_object)
        .map(|labels| {
            labels
                .iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                .collect()
        })
        .unwrap_or_default();
    Some(Document {
        file: PathBuf::new(),
        at: Position { line: 1, col: 1 },
        kind: doc.get("kind")?.as_str()?.to_owned(),
        name: metadata.get("name")?.as_str()?.to_owned(),
        uid: metadata
            .get("uid")
            .and_then(Value::as_str)
            .map(str::to_owned),
        labels,
    })
}

/// Where the `name` of the `metadata` of the document in `part` is written,
/// as a line (0-based within the part, plus one) and column: the value of the
/// `name` key of the `metadata` mapping itself, however the mapping is written.
fn locate(format: Format, part: &str, name: &str) -> Option<Position> {
    let after_key = match inline_metadata(format, part) {
        Some(open) => inline_name(part, open)?,
        None => block_name(format, part)?,
    };
    let at = part[after_key..]
        .find(name)
        .map_or(after_key, |at| after_key + at);
    let before = &part[..at];
    Some(Position {
        line: u32::try_from(before.matches('\n').count() + 1).ok()?,
        col: u32::try_from(at - before.rfind('\n').map_or(0, |end| end + 1) + 1).unwrap_or(1),
    })
}

/// The offset of the `{` of a `metadata` written as an inline mapping: in
/// YAML and TOML the key starts its line.
fn inline_metadata(format: Format, part: &str) -> Option<usize> {
    let opens = |text: &str| {
        let value = after_key(text, "metadata")?.trim_start();
        value.starts_with('{').then(|| part.len() - value.len())
    };
    match format {
        Format::Json => part
            .match_indices("\"metadata\"")
            .find_map(|(at, _)| opens(&part[at..])),
        Format::Yaml => offsets(part)
            .filter(|(_, line)| line.starts_with("metadata"))
            .find_map(|(at, _)| opens(&part[at..])),
        Format::Toml => offsets(part)
            .find_map(|(at, line)| opens(&part[at + line.len() - line.trim_start().len()..])),
    }
}

/// The offset past the `name` key of the inline mapping that opens at `open`,
/// not of a mapping nested in it.
fn inline_name(part: &str, open: usize) -> Option<usize> {
    let mut chars = part[open..].char_indices();
    let (mut depth, mut quote) = (0u32, None);
    // Whether the next character starts a key or a value, and which.
    let (mut starts, mut key, mut spaced) = (false, false, false);
    while let Some((at, c)) = chars.next() {
        let after_space = std::mem::replace(&mut spaced, c.is_whitespace());
        if let Some(open) = quote {
            if c == '\\' && open == '"' {
                chars.next();
            } else if c == open {
                quote = None;
            }
            continue;
        }
        if c.is_whitespace() {
            continue;
        }
        if c == '#' && after_space {
            chars.by_ref().find(|(_, c)| *c == '\n');
            continue;
        }
        if key
            && depth == 1
            && let Some(value) = after_key(&part[open + at..], "name")
        {
            return Some(part.len() - value.len());
        }
        let token = std::mem::replace(&mut starts, false);
        key = false;
        match c {
            '{' | '[' => {
                depth += 1;
                (starts, key) = (true, c == '{');
            }
            '}' | ']' => {
                depth = depth.checked_sub(1).filter(|depth| *depth > 0)?;
            }
            ',' => (starts, key) = (true, true),
            ':' | '=' => starts = true,
            '"' | '\'' if token => quote = Some(c),
            _ => {}
        }
    }
    None
}

/// The offset past the `name` key of a `metadata` written as a block: a
/// `metadata:` at the left margin of YAML, where the key is one at the indent
/// of the first, or a `[metadata]` table or a `metadata.name` key of TOML.
fn block_name(format: Format, part: &str) -> Option<usize> {
    let header = match format {
        Format::Yaml => "metadata:",
        Format::Toml => "[metadata]",
        Format::Json => return None,
    };
    let indent = |line: &str| line.len() - line.trim_start().len();
    let dotted = offsets(part).find_map(|(at, line)| {
        let value = after_key(line.trim_start(), "metadata.name")?;
        Some(at + line.len() - value.len())
    });
    if format == Format::Toml && dotted.is_some() {
        return dotted;
    }
    let mut depth = None;
    offsets(part)
        .skip_while(|(_, line)| match format {
            Format::Yaml => line.trim_end() != header,
            _ => line.trim() != header,
        })
        .skip(1)
        .filter(|(_, line)| !matches!(line.trim_start().chars().next(), None | Some('#')))
        .take_while(|(_, line)| match format {
            Format::Yaml => indent(line) > 0,
            _ => !line.trim_start().starts_with('['),
        })
        .find_map(|(at, line)| {
            let here = indent(line);
            let of_metadata = format != Format::Yaml || here == *depth.get_or_insert(here);
            let value = of_metadata.then(|| after_key(&line[here..], "name"))??;
            Some(at + line.len() - value.len())
        })
}

/// What follows the key `key`, quoted or not, and its `:` or `=` when `text`
/// starts with them.
fn after_key<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let rest = match text.chars().next()? {
        quote @ ('"' | '\'') => text[1..].strip_prefix(key)?.strip_prefix(quote)?,
        _ => text.strip_prefix(key)?,
    };
    rest.trim_start().strip_prefix([':', '='])
}

/// Each line of `text` with the offset it starts at.
fn offsets(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.split_inclusive('\n').scan(0, |next, line| {
        let at = *next;
        *next += line.len();
        Some((at, line))
    })
}
