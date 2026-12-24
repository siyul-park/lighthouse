//! The documents of a YAML stream as JSON, and where each value lies.

use std::collections::BTreeMap;

use lighthouse_protocol::{
    Comments, Mapping, TextMapSegment, TextOffsets,
    language::{HostError, HostLanguage, HostParser, HostTree},
    pointer_child,
};
use saphyr::{MarkedYaml, Scalar, YamlData, YamlLoader};
use saphyr_parser::{Event, Parser, ScalarStyle, ScanError, Span, SpannedEventReceiver};
use serde_json::{Number, Value, json};

use crate::{comments, regions};

/// A walk over the nodes of a document, which records where each lies.
pub(crate) struct Yaml;

impl HostParser for Yaml {
    fn language(&self) -> HostLanguage {
        HostLanguage {
            name: "lang-yaml",
            version: env!("CARGO_PKG_VERSION"),
            id: "yaml",
            title: "YAML",
            aliases: &["yaml", "yml"],
            globs: &["**/*.yaml", "**/*.yml"],
        }
    }

    fn parse(&self, text: &str) -> Result<HostTree, HostError> {
        parse(text)
    }

    fn comments(&self) -> Comments {
        Comments::line("#")
    }
}

pub(crate) struct Walk<'h> {
    host: &'h str,
    /// The byte offset of each character index the parser reports.
    byte_offsets: Vec<usize>,
    written: Written,
    /// The pointer of each string read so far, by the character index it is
    /// written at. A node an alias repeats is read again after its own place.
    strings: BTreeMap<usize, String>,
    pub(crate) mapping: BTreeMap<String, Mapping>,
}

impl<'h> Walk<'h> {
    pub(crate) fn new(host: &'h str) -> Self {
        // The parser counts the characters of the stream, which a byte order
        // mark is no part of.
        let byte_offsets = host
            .char_indices()
            .skip(usize::from(host.starts_with('\u{feff}')))
            .map(|(offset, _)| offset)
            .chain(std::iter::once(host.len()))
            .collect();
        Self {
            host,
            byte_offsets,
            written: Written::default(),
            strings: BTreeMap::new(),
            mapping: BTreeMap::new(),
        }
    }

    /// The JSON value of `node` at `pointer`, with its place in the mapping.
    pub(crate) fn value(&mut self, node: &MarkedYaml<'_>, pointer: &str) -> Result<Value, String> {
        let (start, end) = match node.data {
            YamlData::Mapping(_) | YamlData::Sequence(_) => self.range(node),
            _ => self.scalar_range(node),
        }
        .map_err(|reason| format!("{reason} at {pointer}"))?;
        let mut entry = range_entry(start, end);
        let value = match &node.data {
            YamlData::Mapping(mapping) => {
                let mut object = serde_json::Map::new();
                for (raw_key, child) in mapping {
                    let key = key_value(raw_key)?;
                    let value = self.value(child, &pointer_child(pointer, &key))?;
                    object.insert(key, value);
                }
                Value::Object(object)
            }
            YamlData::Sequence(sequence) => {
                let mut values = Vec::with_capacity(sequence.len());
                for (index, child) in sequence.iter().enumerate() {
                    values.push(self.value(child, &pointer_child(pointer, &index.to_string()))?);
                }
                Value::Array(values)
            }
            // An alias repeats its anchor's value: its text is there.
            // An empty string written as nothing lies where the next node
            // does, an alias maybe; as an alias it has no text to find.
            YamlData::Value(Scalar::String(text))
                if !text.is_empty()
                    && self.written.aliases.contains_key(&node.span.start.index()) =>
            {
                entry = Mapping {
                    range: None,
                    text_pointer: Some(self.anchored(node, pointer)?),
                    text_map: None,
                };
                Value::String(text.to_string())
            }
            YamlData::Value(Scalar::String(text)) => {
                let map = self
                    .offsets(node, text)?
                    .text_map(text)
                    .ok_or_else(|| format!("invalid YAML text map at {pointer}"))?;
                entry = covering(start, end, map);
                self.strings
                    .entry(node.span.start.index())
                    .or_insert_with(|| pointer.to_owned());
                Value::String(text.to_string())
            }
            YamlData::Value(scalar) => self.plain(scalar, start, end, pointer)?,
            _ => self.raw(start, end, pointer)?,
        };
        self.mapping.insert(pointer.to_owned(), entry);
        Ok(value)
    }

    /// The pointer of the anchored string the alias `node` stands for.
    fn anchored(&self, node: &MarkedYaml<'_>, pointer: &str) -> Result<String, String> {
        self.written
            .aliases
            .get(&node.span.start.index())
            .copied()
            .flatten()
            .and_then(|anchor| self.strings.get(&anchor))
            .cloned()
            .ok_or_else(|| format!("the anchor of the alias at {pointer} is no value of the tree"))
    }

    /// Where each byte of `text`, the string scalar `node`, came from.
    fn offsets(&self, node: &MarkedYaml<'_>, text: &str) -> Result<TextOffsets, String> {
        let at = self.scalar_range(node)?;
        regions::map_scalar(self.host, at, self.style(node), text)
    }

    /// How the scalar `node` is written.
    fn style(&self, node: &MarkedYaml<'_>) -> ScalarStyle {
        self.written
            .styles
            .get(&node.span.start.index())
            .copied()
            .unwrap_or(ScalarStyle::Plain)
    }

    /// The bytes of the scalar `node`. The parser's span ends a quoted scalar
    /// at the next token, past the comments before it.
    pub(crate) fn scalar_range(&self, node: &MarkedYaml<'_>) -> Result<(usize, usize), String> {
        let (start, mut end) = self.range(node)?;
        let quoted = matches!(
            self.style(node),
            ScalarStyle::SingleQuoted | ScalarStyle::DoubleQuoted
        );
        if quoted && let Some(length) = regions::quoted_length(&self.host[start..end]) {
            end = start + length;
        }
        Ok((start, end))
    }

    /// A scalar the parser resolved, as the core schema of YAML 1.2 has it. A
    /// float that JSON cannot hold (`.inf`, `.nan`) stays the text it is.
    fn plain(
        &self,
        scalar: &Scalar<'_>,
        start: usize,
        end: usize,
        pointer: &str,
    ) -> Result<Value, String> {
        Ok(match scalar {
            Scalar::Null => Value::Null,
            Scalar::Boolean(flag) => Value::Bool(*flag),
            Scalar::Integer(number) => Value::from(*number),
            Scalar::FloatingPoint(number) => match Number::from_f64(number.into_inner()) {
                Some(number) => Value::Number(number),
                None => self.raw(start, end, pointer)?,
            },
            Scalar::String(text) => Value::String(text.to_string()),
        })
    }

    /// The source text of a node with no resolved value, as a string.
    fn raw(&self, start: usize, end: usize, pointer: &str) -> Result<Value, String> {
        let text = self
            .host
            .get(start..end)
            .ok_or_else(|| format!("invalid YAML scalar range at {pointer}"))?;
        Ok(Value::String(text.trim().to_owned()))
    }

    /// The byte range of `node` in the host text.
    pub(crate) fn range(&self, node: &MarkedYaml<'_>) -> Result<(usize, usize), String> {
        let at = |index: usize| {
            self.byte_offsets
                .get(index)
                .copied()
                .ok_or_else(|| format!("invalid YAML position {index}"))
        };
        let (start, end) = (at(node.span.start.index())?, at(node.span.end.index())?);
        if start > end || !self.host.is_char_boundary(start) || !self.host.is_char_boundary(end) {
            return Err(format!("invalid YAML node span {start}..{end}"));
        }
        Ok((start, end))
    }
}

/// What the tree does not say of its nodes, by the character index each is
/// written at.
#[derive(Default)]
struct Written {
    styles: BTreeMap<usize, ScalarStyle>,
    /// The index of the scalar each alias stands for, none for the alias of a
    /// collection.
    aliases: BTreeMap<usize, Option<usize>>,
}

/// The loader of the tree, which notes on the way how each node is written.
#[derive(Default)]
struct Noting<'input> {
    tree: YamlLoader<'input, MarkedYaml<'input>>,
    /// Where each anchored scalar is written, by the parser's anchor.
    anchored: BTreeMap<usize, usize>,
    written: Written,
}

impl<'input> SpannedEventReceiver<'input> for Noting<'input> {
    fn on_event(&mut self, event: Event<'input>, span: Span) {
        let at = span.start.index();
        match &event {
            Event::Scalar(text, style, anchor, _) => {
                // A null written as nothing lies where the next token does, and
                // a block with no text where the next scalar does.
                if !(text.is_empty() && *style == ScalarStyle::Plain) {
                    self.written.styles.entry(at).or_insert(*style);
                }
                if *anchor > 0 {
                    self.anchored.insert(*anchor, at);
                }
            }
            Event::Alias(anchor) => {
                let scalar = self.anchored.get(anchor).copied();
                self.written.aliases.insert(at, scalar);
            }
            _ => {}
        }
        self.tree.on_event(event, span);
    }
}

fn key_value(key: &MarkedYaml<'_>) -> Result<String, String> {
    key.data
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "YAML selector keys must be strings".to_owned())
}

/// The tree of `text`: `{"kind": "Stream", "documents": [...]}`.
pub(crate) fn parse(text: &str) -> Result<HostTree, HostError> {
    let stream = text.trim_start_matches('\u{feff}');
    let (documents, written) =
        load(stream).map_err(|error| HostError::Syntax(error.to_string()))?;
    let whole = range_entry(0, text.len());
    let mut walk = Walk::new(text);
    walk.written = written;
    walk.mapping.insert(String::new(), whole.clone());
    walk.mapping.insert("/documents".to_owned(), whole);
    let mut values = Vec::with_capacity(documents.len());
    for (index, root) in documents.iter().enumerate() {
        let pointer = pointer_child("/documents", &index.to_string());
        values.push(walk.value(root, &pointer).map_err(HostError::Tree)?);
    }
    let comments = comments::of(text, &walk, &documents).map_err(HostError::Tree)?;
    Ok(HostTree {
        ast: json!({"kind": "Stream", "documents": values}),
        mapping: walk.mapping,
        comments,
    })
}

/// The documents of `stream`, and how their nodes are written.
fn load(stream: &str) -> Result<(Vec<MarkedYaml<'_>>, Written), ScanError> {
    let mut noting = Noting::default();
    Parser::new_from_str(stream).load(&mut noting, true)?;
    match noting.tree.error() {
        Some(error) => Err(error.clone()),
        None => Ok((noting.tree.into_documents(), noting.written)),
    }
}

/// The entry of a string at `start..end` whose bytes `map` places: the range
/// covers the map, which starts before the parser's span in a block scalar that
/// begins with blank lines.
fn covering(start: usize, end: usize, map: Vec<TextMapSegment>) -> Mapping {
    let mut entry = range_entry(start, end);
    if let (Some(first), Some(last), Some(range)) = (map.first(), map.last(), &mut entry.range) {
        *range = [
            range[0].min(first.source_range[0]),
            range[1].max(last.source_range[1]),
        ];
    }
    entry.text_map = Some(map);
    entry
}

fn range_entry(start: usize, end: usize) -> Mapping {
    Mapping {
        range: Some([start as u32, end as u32]),
        text_pointer: None,
        text_map: None,
    }
}
