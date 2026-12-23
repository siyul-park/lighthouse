//! What the rules say of an edit, from the findings it adds and the
//! analysis that is incomplete.

use std::{
    fmt,
    path::{Path, PathBuf},
};

use lighthouse_model::{Diagnostic, Incomplete, Severity};
use schemars::JsonSchema;
use serde::Serialize;

/// What the rules say of the edit. Open-world: `permitted` is that no
/// enabled rule fires within what ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AskVerdict {
    /// A rule at `error` or `warn` fires on the edit.
    Forbidden,
    /// None does, or only at `info`.
    Permitted,
    /// None fires that is certain, and some analysis is incomplete.
    Unknown,
}

impl fmt::Display for AskVerdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Forbidden => "forbidden",
            Self::Permitted => "permitted",
            Self::Unknown => "unknown",
        })
    }
}

impl AskVerdict {
    /// `forbidden` when a finding of `error` or `warn` appears that no incomplete part leaves
    /// in doubt; `unknown` when one appears that an incomplete part leaves in doubt, or the
    /// analysis of what is reported with the edit is incomplete; else `permitted`.
    /// An incomplete part of the run without the edit only puts the findings it covers in
    /// doubt: they may have been there already.
    pub(super) fn of(
        appear: &[&Diagnostic],
        (before, after): (&[Incomplete], &[Incomplete]),
        (root, scope): (&Path, &[PathBuf]),
    ) -> AskVerdict {
        let relative = |part: &Incomplete| {
            part.path
                .as_ref()
                .map(|path| path.strip_prefix(root).unwrap_or(path).to_owned())
        };
        let covers = |part: &Incomplete, file: &Path| {
            relative(part).is_none_or(|path| file.starts_with(path))
        };
        let loud: Vec<&&Diagnostic> = appear
            .iter()
            .filter(|d| matches!(d.severity, Severity::Error | Severity::Warn))
            .collect();
        if loud
            .iter()
            .any(|d| !before.iter().chain(after).any(|part| covers(part, &d.file)))
        {
            return AskVerdict::Forbidden;
        }
        let touches = |part: &Incomplete| {
            relative(part).is_none_or(|path| {
                scope
                    .iter()
                    .any(|s| s.starts_with(&path) || path.starts_with(s))
            })
        };
        if !loud.is_empty() || after.iter().any(touches) {
            AskVerdict::Unknown
        } else {
            AskVerdict::Permitted
        }
    }
}
