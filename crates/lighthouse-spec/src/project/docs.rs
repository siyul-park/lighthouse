//! The documents a project generates from its catalog: each is rendered from
//! a template of the project.

use std::path::{Component, Path};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::FILE_NAMES;
use crate::Error;

/// One generated document: `template`, a file of the project, rendered over
/// the rules of `packs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DocSpec {
    /// The file written, relative to the project root. The analysis treats it
    /// as generated code.
    pub path: String,
    /// The template that renders it, a file of the project relative to the
    /// root.
    pub template: String,
    /// The packs the template reads, in this order. Default: every pack with
    /// a checked rule, in catalog order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub packs: Option<Vec<String>>,
}

/// Whether `path` is a plain relative path: a name or names joined by `/`,
/// with no root, `.`, `..` or prefix.
pub fn is_relative(path: &str) -> bool {
    !path.is_empty()
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

/// Fails when an entry of `docs` cannot be read or written safely: a path that
/// leaves the root, a file that is not a document, or two entries that write
/// one file.
pub(super) fn validate(docs: &[DocSpec]) -> Result<(), Error> {
    for (at, doc) in docs.iter().enumerate() {
        for (field, value) in [("path", &doc.path), ("template", &doc.template)] {
            if !is_relative(value) || value.contains('\\') {
                return Err(Error::Config(format!(
                    "`docs[{at}].{field}` `{value}` is not relative to the root"
                )));
            }
        }
        if FILE_NAMES.contains(&doc.path.as_str()) || doc.path == doc.template {
            return Err(Error::Config(format!(
                "`docs[{at}].path` `{}` is not a document",
                doc.path
            )));
        }
        if docs[..at].iter().any(|earlier| earlier.path == doc.path) {
            return Err(Error::Config(format!(
                "`docs[{at}].path` `{}` is written twice",
                doc.path
            )));
        }
    }
    Ok(())
}
