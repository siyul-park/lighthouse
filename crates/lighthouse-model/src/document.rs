use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use saphyr::{LoadableYamlNode, MarkedYaml};
use serde::Deserialize;
use serde_json::{Value, value::RawValue};

use crate::{API_VERSION, Error, Format, Position, documents};

/// A document of the project that is not code, such as a rule of a
/// catalog: a thing with a kind, a name and labels, written at a line of a
/// file. It is the first subject of the model that no language provider
/// states; the engine finds the documents itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    pub file: PathBuf,
    /// Where the value of the name starts, its quote included.
    pub at: Position,
    /// The document's `kind`, such as `Rule`.
    pub kind: String,
    /// The document's `metadata.name`.
    pub name: String,
    /// The document's `metadata.uid`, when it has one.
    pub uid: Option<String>,
    pub labels: BTreeMap<String, String>,
}

/// The part of a document that says where its name is written.
#[derive(Deserialize)]
struct Named<N> {
    metadata: Metadata<N>,
}

#[derive(Deserialize)]
struct Metadata<N> {
    name: N,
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
                    let listed = docs.iter().enumerate();
                    for (index, mut document) in
                        listed.filter_map(|(index, doc)| Some((index, Self::listing(doc)?)))
                    {
                        document.file = file.to_owned();
                        match locate(format, part, index) {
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

    /// The identity `doc` declares, if it is a Lighthouse document; the file and
    /// place are the caller's to fill in.
    fn listing(doc: &Value) -> Option<Self> {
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
        Some(Self {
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

/// Where the value of `metadata.name` starts, its quote included, in the
/// document `index` of `part`: a line (from 1 within the part) and a column.
fn locate(format: Format, part: &str, index: usize) -> Option<Position> {
    let at = match format {
        Format::Yaml => yaml_name(part, index),
        Format::Toml => toml_name(part),
        Format::Json => json_name(part, index),
    }?;
    let before = part.get(..at)?;
    Some(Position {
        line: u32::try_from(before.matches('\n').count() + 1).ok()?,
        col: u32::try_from(at - before.rfind('\n').map_or(0, |end| end + 1) + 1).ok()?,
    })
}

/// The byte offset of the name in the document `index` of `part`, not counting
/// the empty documents, which [`documents`] leaves out.
fn yaml_name(part: &str, index: usize) -> Option<usize> {
    let all = MarkedYaml::load_from_str(part).ok()?;
    let document = all
        .iter()
        .filter(|document| !document.data.is_null())
        .nth(index)?;
    let name = document
        .data
        .as_mapping_get("metadata")?
        .data
        .as_mapping_get("name")?;
    // The marker counts characters, not bytes.
    part.char_indices()
        .nth(name.span.start.index())
        .map(|(at, _)| at)
}

fn toml_name(part: &str) -> Option<usize> {
    let named: Named<toml::Spanned<String>> = toml::from_str(part).ok()?;
    Some(named.metadata.name.span().start)
}

/// JSON has a parser of its own: a YAML one refuses some of its escapes.
fn json_name(part: &str, index: usize) -> Option<usize> {
    let document = serde_json::from_str::<Vec<&RawValue>>(part).map_or_else(
        |_| serde_json::from_str(part).ok(),
        |all| all.get(index).copied(),
    )?;
    let named: Named<&RawValue> = serde_json::from_str(document.get()).ok()?;
    // A borrowed raw value is a slice of the text it was read from.
    Some(named.metadata.name.get().as_ptr() as usize - part.as_ptr() as usize)
}
