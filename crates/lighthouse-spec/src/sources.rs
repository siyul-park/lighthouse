use std::collections::BTreeSet;

use lighthouse_model::Spec;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

const KEYWORDS: [&str; 3] = ["MUST", "SHOULD", "MAY"];

/// The spec of the `SourceMap` kind: the sentences of the documents a catalog
/// was written from, and which rule covers each.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SourceMapSpec {
    pub sources: Vec<SourceLine>,
}

impl Spec for SourceMapSpec {
    const KIND: &'static str = "SourceMap";
}

/// One sentence of a source document and where it went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SourceLine {
    /// `<page>#<section>`: the page under `docs/`, without `.md`, and the
    /// heading that gives the reason.
    #[serde(rename = "ref")]
    pub reference: String,
    pub text: String,
    /// Ids of the rules that cover the line.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<String>,
    /// Why no rule covers this line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub omitted: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// The slugs of the headings of a Markdown document, outside fenced code.
pub(crate) fn sections(markdown: &str) -> BTreeSet<String> {
    let mut fence: Option<char> = None;
    let mut slugs = BTreeSet::new();
    for line in markdown.lines().map(str::trim) {
        if let Some(marker) = fence_marker(line) {
            fence = match fence {
                None => Some(marker),
                Some(f) if f == marker => None,
                other => other,
            };
        } else if fence.is_none() && line.starts_with('#') {
            slugs.insert(slug(line.trim_start_matches('#')));
        }
    }
    slugs
}

pub(crate) fn has_keyword(line: &str) -> bool {
    line.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| KEYWORDS.contains(&word))
}

fn fence_marker(line: &str) -> Option<char> {
    if line.starts_with("```") {
        Some('`')
    } else if line.starts_with("~~~") {
        Some('~')
    } else {
        None
    }
}

fn slug(heading: &str) -> String {
    let words: Vec<_> = heading
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    words.join("-")
}
