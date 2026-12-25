use std::collections::BTreeSet;

use lighthouse_model::Spec;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

const KEYWORDS: [&str; 3] = ["MUST", "SHOULD", "MAY"];

/// The spec of the `SourceMap` kind: the sentences of the documents a catalog
/// was written from, and which rule covers each.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SourceMapSpec {
    pub(crate) sources: Vec<SourceLine>,
}

impl Spec for SourceMapSpec {
    const KIND: &'static str = "SourceMap";
}

/// One sentence of a source document and where it went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SourceLine {
    /// `<page>#<section>`: the page under `docs/`, without `.md`, and the
    /// heading that gives the reason.
    #[serde(rename = "ref")]
    pub(crate) reference: String,
    pub(crate) text: String,
    /// Ids of the rules that cover the line.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) rules: Vec<String>,
    /// Why no rule covers this line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) omitted: Option<String>,
}

/// The GitHub anchor of a heading: lowercase, spaces as hyphens, and only
/// letters, digits, `_` and `-` kept.
pub fn anchor(title: &str) -> String {
    title
        .trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' | '-' => Some('-'),
            c if c.is_alphanumeric() || c == '_' => Some(c),
            _ => None,
        })
        .collect()
}

/// The anchors of the headings of a Markdown document, outside fenced code.
pub(crate) fn sections(markdown: &str) -> BTreeSet<String> {
    let mut fence: Option<(char, usize)> = None;
    let mut anchors = BTreeSet::new();
    for line in markdown.lines().map(str::trim) {
        match (fence, fence_marker(line)) {
            (None, Some(open)) => fence = Some(open),
            (Some((c, n)), Some((marker, len)))
                if marker == c && len >= n && line.trim_start_matches(c).trim().is_empty() =>
            {
                fence = None;
            }
            (None, None) if line.starts_with('#') => {
                anchors.insert(anchor(line.trim_start_matches('#')));
            }
            _ => {}
        }
    }
    anchors
}

pub(crate) fn has_keyword(line: &str) -> bool {
    line.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| KEYWORDS.contains(&word))
}

/// The character and length of a code fence that `line` opens or closes.
fn fence_marker(line: &str) -> Option<(char, usize)> {
    let marker = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let len = line.chars().take_while(|c| *c == marker).count();
    (len >= 3).then_some((marker, len))
}
