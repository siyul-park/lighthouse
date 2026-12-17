//! The documents a project generates from its catalog: each is rendered from
//! a template of the project.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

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

/// Whether `path` is a plain relative path: names joined by `/`, none of them
/// empty, `.` or `..`, so that a root, a prefix, a trailing or a doubled `/`
/// are refused.
pub fn is_relative(path: &str) -> bool {
    path.split('/')
        .all(|name| !name.is_empty() && name != "." && name != "..")
}

/// Fails when an entry of `docs` cannot be read or written safely. A `path`
/// ending in `.md` can never be the configuration, a template or a git hook,
/// and a `template` ending in `.j2` can never be a git file; two entries that
/// write one file, also one that differs by letter case, are refused.
pub(super) fn validate(docs: &[DocSpec]) -> Result<(), Error> {
    for (at, doc) in docs.iter().enumerate() {
        for (field, value, suffix) in [
            ("path", &doc.path, ".md"),
            ("template", &doc.template, ".j2"),
        ] {
            if !is_relative(value) || value.contains('\\') {
                return Err(Error::Config(format!(
                    "`docs[{at}].{field}` `{value}` is not relative to the root"
                )));
            }
            if !value.ends_with(suffix) {
                return Err(Error::Config(format!(
                    "`docs[{at}].{field}` `{value}` must end in `{suffix}`"
                )));
            }
        }
        let path = doc.path.to_lowercase();
        if docs[..at]
            .iter()
            .any(|earlier| earlier.path.to_lowercase() == path)
        {
            return Err(Error::Config(format!(
                "`docs[{at}].path` `{}` is written twice",
                doc.path
            )));
        }
    }
    Ok(())
}
