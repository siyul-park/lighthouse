use std::{borrow::Cow, collections::BTreeMap};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, value::RawValue};

use super::{lines::LineIndex, wire::Span};

/// A provider-specific AST and its independent source-map sidecar.
//
// The tree travels as raw JSON, so that the message around it is read however
// deep it nests; whoever reads the tree decodes it into a `Value`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "Source")]
pub struct Source<T = Box<RawValue>> {
    /// Project-relative physical file path.
    pub path: String,
    /// Structurally faithful, provider-defined serialization of its parser AST.
    #[schemars(with = "Value")]
    pub ast: T,
    /// Original host locations keyed by canonical JSON Pointer into `ast`.
    pub mapping: BTreeMap<String, Mapping>,
}

/// Location metadata for one AST value. Missing fields are meaningful only for
/// synthetic AST values and for a string with no text of its own in the file, as
/// a YAML alias: its entry has no range and a `textPointer` to the string that
/// holds its text. Every other source-bearing scalar must have a range.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Mapping {
    /// Original host UTF-8 byte extent, half-open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<[u32; 2]>,
    /// JSON Pointer to a source-text string scalar: inside this node's subtree,
    /// or, for a string with no range of its own, the string that holds its
    /// text, which has a range.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_pointer: Option<String>,
    /// Optional mapping from extracted UTF-8 bytes to original host bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_map: Option<Vec<TextMapSegment>>,
}

/// One half-open UTF-8 byte range in the extracted source and its original text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextMapSegment {
    pub text_range: [u32; 2],
    pub source_range: [u32; 2],
}

impl PartialEq for Source {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
            && self.mapping == other.mapping
            && self.ast.get() == other.ast.get()
    }
}

impl Eq for Source {}

impl Source<Value> {
    /// Looks up a logical AST value using its canonical RFC 6901 pointer.
    pub fn value_at(&self, pointer: &str) -> Option<&Value> {
        pointer_value(&self.ast, pointer)
    }

    /// Validates pointer resolution and all supplied source ranges against the
    /// original host text. Source extraction still validates the selected
    /// scalar has a usable range.
    pub fn validate(&self, host: &str) -> Result<(), String> {
        for (pointer, entry) in &self.mapping {
            let tokens = pointer_tokens(pointer)
                .ok_or_else(|| format!("non-canonical JSON Pointer {pointer}"))?;
            let value = pointer_value(&self.ast, pointer)
                .ok_or_else(|| format!("source-map pointer {pointer} does not resolve in AST"))?;
            let range = entry
                .range
                .map(|range| validate_source_range(range, host, pointer))
                .transpose()?;

            if entry.text_pointer.is_none() && entry.text_map.is_none() && entry.range.is_none() {
                return Err(format!(
                    "source-map entry {pointer} has no mapping metadata"
                ));
            }

            if let Some(segments) = &entry.text_map {
                let range =
                    range.ok_or_else(|| format!("textMap at {pointer} has no source range"))?;
                let text = value
                    .as_str()
                    .ok_or_else(|| format!("textMap at {pointer} must address a string scalar"))?;
                validate_text_map(segments, text, host, Some(range), pointer)?;
            }

            // A string that states no other map of itself is what the host
            // writes in its range.
            if entry.text_map.is_none()
                && entry.text_pointer.is_none()
                && let (Some([from, to]), Some(text)) = (entry.range, value.as_str())
                && host.get(from as usize..to as usize) != Some(text)
            {
                return Err(format!(
                    "the text at {pointer} is not what the host writes there, and it has no textMap"
                ));
            }

            // A string with no range of its own: its text is where another is.
            if range.is_none()
                && entry.text_map.is_none()
                && value.is_string()
                && let Some(target) = &entry.text_pointer
            {
                self.validate_text_of(pointer, value, target)?;
                continue;
            }

            if let Some(target) = &entry.text_pointer {
                let owner_range = range
                    .ok_or_else(|| format!("source-bearing node {pointer} has no source range"))?;
                let target_tokens = pointer_tokens(target)
                    .ok_or_else(|| format!("non-canonical textPointer {target} at {pointer}"))?;
                if !pointer_tokens_below(&target_tokens, &tokens) {
                    return Err(format!(
                        "textPointer {target} is not inside the subtree at {pointer}"
                    ));
                }
                if pointer_value(&self.ast, target)
                    .and_then(Value::as_str)
                    .is_none()
                {
                    return Err(format!(
                        "textPointer {target} does not resolve to a string scalar"
                    ));
                }
                let target_entry = self
                    .mapping
                    .get(target)
                    .ok_or_else(|| format!("textPointer {target} has no source-map entry"))?;
                let target_range = target_entry
                    .range
                    .ok_or_else(|| format!("textPointer {target} has no source range"))?;
                let target_range = validate_source_range(target_range, host, target)?;
                if target_range[0] < owner_range[0] || target_range[1] > owner_range[1] {
                    return Err(format!(
                        "textPointer {target} range is outside the source-bearing node {pointer}"
                    ));
                }
            }
        }
        Ok(())
    }

    /// Checks that `target` holds the text of the string `value` at `pointer`,
    /// which has none of its own.
    fn validate_text_of(&self, pointer: &str, value: &Value, target: &str) -> Result<(), String> {
        let held = self
            .value_at(target)
            .filter(|held| held.is_string())
            .ok_or_else(|| format!("textPointer {target} does not resolve to a string scalar"))?;
        if held != value {
            return Err(format!(
                "textPointer {target} holds another text than {pointer}"
            ));
        }
        self.mapping
            .get(target)
            .and_then(|entry| entry.range)
            .map(|_| ())
            .ok_or_else(|| format!("textPointer {target} has no source range"))
    }
}

/// Where each byte of a decoded text came from: the offsets in the original
/// source of the start and end of the bytes that stand for it, one entry for
/// each byte of the text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextOffsets {
    starts: Vec<u32>,
    ends: Vec<u32>,
}

impl TextOffsets {
    /// The offsets of a text of `len` bytes.
    pub fn with_capacity(len: usize) -> Self {
        Self {
            starts: Vec::with_capacity(len),
            ends: Vec::with_capacity(len),
        }
    }

    /// Adds the character `ch`, decoded from the source bytes `from..to`.
    pub fn push(&mut self, ch: char, from: usize, to: usize) {
        self.starts
            .extend(std::iter::repeat_n(from as u32, ch.len_utf8()));
        self.ends
            .extend(std::iter::repeat_n(to as u32, ch.len_utf8()));
    }

    /// How many bytes of the text have an offset.
    pub fn len(&self) -> usize {
        self.starts.len()
    }

    /// Whether no byte has an offset.
    pub fn is_empty(&self) -> bool {
        self.starts.is_empty()
    }

    /// Removes the offset of the last byte.
    pub fn pop(&mut self) {
        self.starts.pop();
        self.ends.pop();
    }

    /// The map of `text`, which these offsets belong to, in segments.
    pub fn text_map(&self, text: &str) -> Option<Vec<TextMapSegment>> {
        coalesce_text_map(text, &self.starts, &self.ends)
    }
}

/// Where the text of a region lies in its host file: the one mapping from what
/// a provider reads to what the host writes.
///
/// A segment that holds the text its source holds is exact to the byte; another
/// (an escape, a fold) is taken whole, also when the two are as long. A range that ends in another segment
/// than it starts in holds the host text between them.
#[derive(Debug, Clone)]
pub struct RegionMap<'a> {
    text: LineIndex<'a>,
    host: &'a LineIndex<'a>,
    /// Ordered, covering the text; at least one.
    segments: Cow<'a, [TextMapSegment]>,
    /// The indices, ordered, of the segments that hold other text than their
    /// source: compared once, as a lookup must not.
    changed: Vec<usize>,
}

impl<'a> RegionMap<'a> {
    /// The map of `text`, the region `at` names in errors, which the host
    /// writes within `source_range`: by `segments`, or without them as one
    /// segment over that range. Refused when the host or the text does not
    /// bear out the range or the segments.
    pub fn new(
        at: &str,
        text: &'a str,
        host: &'a LineIndex<'a>,
        source_range: [u32; 2],
        segments: Option<&'a [TextMapSegment]>,
    ) -> Result<Self, String> {
        let range = validate_source_range(source_range, host.text, at)?;
        if let Some(segments) = segments {
            validate_text_map(segments, text, host.text, Some(range), at)?;
        }
        let segments = match segments {
            Some(segments) if !segments.is_empty() => Cow::Borrowed(segments),
            _ => {
                let len = u32::try_from(text.len())
                    .map_err(|_| format!("the text at {at} is too long to map"))?;
                Cow::Owned(vec![TextMapSegment {
                    text_range: [0, len],
                    source_range,
                }])
            }
        };
        let bytes = |[from, to]: [u32; 2]| from as usize..to as usize;
        let changed = segments
            .iter()
            .enumerate()
            .filter(|(_, segment)| {
                text.get(bytes(segment.text_range)) != host.text.get(bytes(segment.source_range))
            })
            .map(|(index, _)| index)
            .collect();
        Ok(Self {
            text: LineIndex::new(text),
            host,
            segments,
            changed,
        })
    }

    /// Whether a line of the text is a line of the host and the reverse: every
    /// segment holds the text of its source, and the host writes nothing but
    /// indentation and marks between two. A host that folds lines or escapes
    /// does not.
    pub fn keeps_lines(&self) -> bool {
        let host = |from: u32, to: u32| &self.host.text[from as usize..to as usize];
        self.changed.iter().all(|&index| {
            let TextMapSegment {
                text_range: [from, to],
                source_range: [start, end],
            } = self.segments[index];
            let text = &self.text.text[from as usize..to as usize];
            text.replace('\r', "") == host(start, end).replace('\r', "")
        }) && self
            .segments
            .windows(2)
            .all(|pair| !host(pair[0].source_range[1], pair[1].source_range[0]).contains('\n'))
    }

    /// The bytes of the host file of the bytes `start..end` of the text. An
    /// empty range stays empty, where it starts.
    pub fn range(&self, start: usize, end: usize) -> Result<[usize; 2], String> {
        if start > end || end > self.text.text.len() {
            return Err(format!(
                "bytes {start}..{end} are no range of the {} bytes of the region",
                self.text.text.len()
            ));
        }
        let from = match self.segment(start) {
            Some((index, segment)) => self
                .host_byte(index, start)
                .unwrap_or(segment.source_range[0] as usize),
            None => self.segments[self.segments.len() - 1].source_range[1] as usize,
        };
        let to = match end.checked_sub(1).and_then(|last| self.segment(last)) {
            Some((index, segment)) if start < end => self
                .host_byte(index, end)
                .unwrap_or(segment.source_range[1] as usize),
            _ => from,
        };
        Ok([from, to.max(from)])
    }

    /// The span of the host file of a span of the text.
    pub fn span(&self, span: Span) -> Result<Span, String> {
        let range = self.text.range(span).ok_or_else(|| {
            format!(
                "{}:{}..{}:{} is no span of the region",
                span.start.line, span.start.col, span.end.line, span.end.col
            )
        })?;
        let [start, end] = self.range(range.start, range.end)?;
        Ok(Span {
            start: self.host.position(start),
            end: self.host.position(end),
        })
    }

    /// The segment that holds the byte at `at` of the text, and its index.
    fn segment(&self, at: usize) -> Option<(usize, &TextMapSegment)> {
        let index = self
            .segments
            .partition_point(|segment| segment.text_range[1] as usize <= at);
        self.segments.get(index).map(|segment| (index, segment))
    }

    /// The host byte that stands for the byte `at` of the text, in a segment
    /// that holds the text of its source.
    fn host_byte(&self, segment: usize, at: usize) -> Option<usize> {
        let TextMapSegment {
            text_range,
            source_range,
        } = self.segments[segment];
        self.changed
            .binary_search(&segment)
            .is_err()
            .then(|| source_range[0] as usize + at - text_range[0] as usize)
    }
}

/// Coalesces adjacent byte mappings when both extents are one-to-one.
/// `starts` and `ends` contain one original-source offset per byte of `text`.
pub fn coalesce_text_map(text: &str, starts: &[u32], ends: &[u32]) -> Option<Vec<TextMapSegment>> {
    if text.len() != starts.len() || text.len() != ends.len() {
        return None;
    }
    let mut segments: Vec<TextMapSegment> = Vec::new();
    for (offset, ch) in text.char_indices() {
        let byte_end = offset + ch.len_utf8();
        let text_start = u32::try_from(offset).ok()?;
        let text_end = u32::try_from(byte_end).ok()?;
        let source_start = starts[offset];
        let source_end = ends[byte_end - 1];
        let source_width = source_end.checked_sub(source_start)?;
        if let Some(last) = segments.last_mut()
            && last.text_range[1] == text_start
            && last.source_range[1] == source_start
            && last.text_range[1].checked_sub(last.text_range[0])?
                == last.source_range[1].checked_sub(last.source_range[0])?
            && text_end.checked_sub(text_start)? == source_width
        {
            last.text_range[1] = text_end;
            last.source_range[1] = source_end;
        } else {
            segments.push(TextMapSegment {
                text_range: [text_start, text_end],
                source_range: [source_start, source_end],
            });
        }
    }
    Some(segments)
}

/// Parses a canonical JSON Pointer into its decoded path tokens.
pub fn pointer_tokens(pointer: &str) -> Option<Vec<String>> {
    if pointer.is_empty() {
        return Some(Vec::new());
    }
    if !pointer.starts_with('/') {
        return None;
    }
    pointer
        .split('/')
        .skip(1)
        .map(decode_pointer_token)
        .collect()
}

/// Resolves a canonical JSON Pointer against a JSON-compatible value.
pub fn pointer_value<'a>(root: &'a Value, pointer: &str) -> Option<&'a Value> {
    let tokens = pointer_tokens(pointer)?;
    let mut value = root;
    for token in tokens {
        value = match value {
            Value::Object(object) => object.get(&token)?,
            Value::Array(array) => {
                if token.is_empty() || (token.len() > 1 && token.starts_with('0')) {
                    return None;
                }
                array.get(token.parse::<usize>().ok()?)?
            }
            _ => return None,
        };
    }
    Some(value)
}

/// Appends one decoded object key or array index to a canonical JSON Pointer.
pub fn pointer_child(parent: &str, token: &str) -> String {
    format!("{parent}/{}", token.replace('~', "~0").replace('/', "~1"))
}

fn validate_source_range(range: [u32; 2], host: &str, pointer: &str) -> Result<[usize; 2], String> {
    let [start, end] = range.map(|value| value as usize);
    if start > end
        || end > host.len()
        || !host.is_char_boundary(start)
        || !host.is_char_boundary(end)
    {
        return Err(format!(
            "range at {pointer} is outside host text or splits UTF-8"
        ));
    }
    Ok([start, end])
}

fn validate_text_map(
    segments: &[TextMapSegment],
    text: &str,
    host: &str,
    enclosing_range: Option<[usize; 2]>,
    pointer: &str,
) -> Result<(), String> {
    let mut text_offset = 0usize;
    let mut prior_source_end = None;
    for segment in segments {
        let [text_start, text_end] = segment.text_range.map(|value| value as usize);
        let [source_start, source_end] = segment.source_range.map(|value| value as usize);
        if text_start != text_offset
            || text_start > text_end
            || text_end > text.len()
            || !text.is_char_boundary(text_start)
            || !text.is_char_boundary(text_end)
        {
            return Err(format!(
                "textMap at {pointer} has a gap, overlap, invalid range, or UTF-8 split"
            ));
        }
        if source_start > source_end
            || source_end > host.len()
            || !host.is_char_boundary(source_start)
            || !host.is_char_boundary(source_end)
            || prior_source_end.is_some_and(|previous| source_start < previous)
            || enclosing_range.is_some_and(|[start, end]| source_start < start || source_end > end)
        {
            return Err(format!(
                "textMap at {pointer} has invalid source range {source_start}..{source_end} (previous end {prior_source_end:?}, enclosing range {enclosing_range:?}, host length {})",
                host.len()
            ));
        }
        text_offset = text_end;
        prior_source_end = Some(source_end);
    }
    if text_offset != text.len() {
        return Err(format!(
            "textMap at {pointer} covers {text_offset} of {} UTF-8 bytes",
            text.len()
        ));
    }
    Ok(())
}

/// Whether `child` is strictly nested below `parent` in JSON Pointer space.
fn pointer_tokens_below(child: &[String], parent: &[String]) -> bool {
    child.len() > parent.len() && child.starts_with(parent)
}

fn decode_pointer_token(token: &str) -> Option<String> {
    let mut decoded = String::with_capacity(token.len());
    let mut chars = token.chars();
    while let Some(ch) = chars.next() {
        if ch != '~' {
            decoded.push(ch);
            continue;
        }
        match chars.next()? {
            '0' => decoded.push('~'),
            '1' => decoded.push('/'),
            _ => return None,
        }
    }
    let canonical = decoded.replace('~', "~0").replace('/', "~1");
    (canonical == token).then_some(decoded)
}

#[cfg(test)]
mod tests;
