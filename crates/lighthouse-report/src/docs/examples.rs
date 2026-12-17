//! The canonical example of a rule as fenced blocks: the invalid example and
//! its valid pair, or a diff when the example has a fix, and the other
//! languages that have examples.

use lighthouse_spec::{Example, ExampleFile, ExampleKind};
use schemars::JsonSchema;
use serde::Serialize;
use similar::TextDiff;

const CONTEXT_LINES: usize = 0;

/// One fenced block of the canonical example.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ExampleBlock {
    /// What the example runs with, on the first block of its example.
    pub note: Option<String>,
    /// The info string of the fence: language, kind and file, or `diff`.
    pub info: String,
    /// The text of the block, without a trailing newline.
    pub text: String,
}

/// A language that has examples besides the canonical one.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ExampleLanguage {
    /// The language id.
    pub language: String,
    /// Links to the files of its examples; empty without a source directory.
    pub sources: Vec<ExampleSource>,
}

/// A link to the file of an example.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ExampleSource {
    /// `valid` or `invalid`.
    pub kind: String,
    /// The path of the file, relative to the page.
    pub url: String,
}

/// The canonical pair as blocks, the other languages beside it. `sources` is
/// the directory the files of the examples are linked from.
pub(super) fn examples(
    examples: &[Example],
    sources: Option<&str>,
) -> (Vec<ExampleBlock>, Vec<ExampleLanguage>) {
    let Some(invalid) = pick(examples, ExampleKind::Invalid, None) else {
        return (Vec::new(), Vec::new());
    };
    let language = &invalid.language;
    let blocks = if invalid.fixed.is_empty() {
        let valid = pick(examples, ExampleKind::Valid, Some(language));
        let mut blocks = files(invalid, valid);
        blocks.extend(
            valid
                .into_iter()
                .flat_map(|valid| files(valid, Some(invalid))),
        );
        blocks
    } else {
        diffs(invalid)
    };
    let mut others: Vec<&str> = Vec::new();
    for example in examples {
        if example.language != *language && !others.contains(&example.language.as_str()) {
            others.push(&example.language);
        }
    }
    let also = others
        .into_iter()
        .map(|other| ExampleLanguage {
            language: other.to_owned(),
            sources: sources
                .into_iter()
                .flat_map(|dir| {
                    examples
                        .iter()
                        .filter(move |example| example.language == other)
                        .filter_map(move |example| {
                            let source = example.files.iter().find_map(ExampleFile::source)?;
                            Some(ExampleSource {
                                kind: example.kind.to_string(),
                                url: format!("{dir}/{source}"),
                            })
                        })
                })
                .collect(),
        })
        .collect();
    (blocks, also)
}

/// The canonical example of `kind`, else the first; of `language` when given.
fn pick<'a>(
    examples: &'a [Example],
    kind: ExampleKind,
    language: Option<&str>,
) -> Option<&'a Example> {
    let of_kind = || {
        examples
            .iter()
            .filter(move |e| e.kind == kind && language.is_none_or(|l| e.language == l))
    };
    of_kind().find(|e| e.canonical).or_else(|| of_kind().next())
}

/// The files of `example` that differ from `other`'s: boilerplate both sides
/// share (a manifest, an unchanged source file) is left out.
fn files(example: &Example, other: Option<&Example>) -> Vec<ExampleBlock> {
    let many = example.files.len() > 1;
    let differs = |file: &&ExampleFile| {
        other.is_none_or(|other| {
            other
                .files
                .iter()
                .all(|o| o.path != file.path || o.text() != file.text())
        })
    };
    let mut shown: Vec<&ExampleFile> = example.files.iter().filter(differs).collect();
    if shown.is_empty() {
        shown = example.files.iter().collect();
    }
    let blocks = shown
        .into_iter()
        .map(|file| {
            let language = fence_language(&example.language, &file.path);
            ExampleBlock {
                note: None,
                info: if many {
                    format!("{language} {} {}", example.kind, file.path)
                } else {
                    format!("{language} {}", example.kind)
                },
                text: file.text().trim_end().to_owned(),
            }
        })
        .collect();
    noted(example, blocks)
}

/// The language a fence names for a file of an example: the example's own,
/// except for the files that are not written in it (a Go module file, a Cargo
/// manifest, a YAML rule), which a reader and a tool that reads the fence take as what
/// they are.
fn fence_language<'a>(language: &'a str, path: &str) -> &'a str {
    match path.rsplit('/').next().unwrap_or(path) {
        "go.mod" | "go.work" => "gomod",
        "go.sum" => "text",
        "Cargo.lock" => "toml",
        name if name.ends_with(".toml") => "toml",
        name if name.ends_with(".yaml") || name.ends_with(".yml") => "yaml",
        _ => language,
    }
}

fn diffs(example: &Example) -> Vec<ExampleBlock> {
    let blocks = example
        .fixed
        .iter()
        .map(|fixed| {
            let before = example
                .files
                .iter()
                .find(|f| f.path == fixed.path)
                .map_or("", ExampleFile::text);
            let (before, after) = (with_newline(before), with_newline(fixed.text()));
            let diff = TextDiff::from_lines(&before, &after)
                .unified_diff()
                .context_radius(CONTEXT_LINES)
                .header(&format!("a/{}", fixed.path), &format!("b/{}", fixed.path))
                .to_string();
            ExampleBlock {
                note: None,
                info: "diff".to_owned(),
                text: diff.trim_end().to_owned(),
            }
        })
        .collect();
    noted(example, blocks)
}

fn with_newline(text: &str) -> String {
    format!("{}\n", text.trim_end())
}

/// The options `example` runs with, when it sets any: what it shows holds
/// under them (a platform, a limit), not under the defaults. They are the note
/// of the first of its blocks.
fn noted(example: &Example, mut blocks: Vec<ExampleBlock>) -> Vec<ExampleBlock> {
    if let Some(first) = blocks.first_mut().filter(|_| !example.params.is_empty()) {
        let params: Vec<String> = example
            .params
            .iter()
            .map(|(name, value)| format!("`{name}: {value}`"))
            .collect();
        first.note = Some(format!("{} with {}:", example.kind, params.join(", ")));
    }
    blocks
}
