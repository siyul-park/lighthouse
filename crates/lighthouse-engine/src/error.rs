use std::{io, path::PathBuf};

use lighthouse_spec::Error as SpecError;
use thiserror::Error;

/// Why a run could not start or finish: invalid configuration, unknown or
/// unlisted plugin or rule, or an unreadable path. Analysis incomplete parts are not
/// errors; they are [`crate::Run::incomplete`].
#[derive(Debug, Error)]
pub enum Error {
    #[error(transparent)]
    Spec(#[from] SpecError),
    #[error(transparent)]
    Plugin(#[from] lighthouse_plugin::Error),
    #[error("{}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error("unknown plugin `{id}`{}", extended(from))]
    UnknownPlugin { id: String, from: Option<String> },
    #[error("unknown language `{0}` in `languages` configuration")]
    UnknownLanguage(String),
    #[error("unknown language `{0}` in injections[].language")]
    UnknownInjectionLanguage(String),
    #[error("`{0}` belongs to a plugin not listed in `plugins`")]
    PluginNotListed(String),
    #[error("unknown model `{0}`: declare its provider under `[spec.models.providers.<name>]`")]
    UnknownModel(String),
    #[error("model `{name}`: {reason}")]
    Model { name: String, reason: String },
    #[error("unknown rule `{0}`")]
    UnknownRule(String),
    #[error("rule `{0}` is not enabled by the configuration")]
    RuleNotEnabled(String),
    /// A fix run that cannot start or finish safely: incomplete analysis, a
    /// file changed under it, a formatter that cannot run, an unknown fixer.
    #[error("{0}")]
    Fix(String),
    /// The query graph that holds what is known of the files failed.
    #[error("graph: {0}")]
    Graph(#[from] lighthouse_graph::Error),
}

impl Error {
    /// The graph of the engine is not open.
    pub(crate) fn not_open() -> Self {
        Self::Graph(lighthouse_graph::Error::Encode(
            "the graph is not open".to_owned(),
        ))
    }
}

/// Where a plugin that is not installed was asked for, when an extended
/// project asked for it.
fn extended(from: &Option<String>) -> String {
    from.as_ref()
        .map_or_else(String::new, |project| format!(" (extended from {project})"))
}
