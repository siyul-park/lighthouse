/// What a model is asked to do; a binding of `[models]` names one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Task {
    /// The probability that a subject fails a rule.
    Classification,
    /// Changes to the files of a directory, made by an agent that runs there.
    Agent,
}

impl std::fmt::Display for Task {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Classification => "classification",
            Self::Agent => "agent",
        })
    }
}
