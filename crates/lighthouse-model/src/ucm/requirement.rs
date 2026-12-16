//! What a check or a fix needs of the place it runs in, as one value: the
//! block computes it, and the environment decides whether it is met. It names
//! capabilities of a language provider, so it lives with the code model.

use std::collections::BTreeSet;

use super::Capability;
use crate::{Task, Unavailable};

/// A requirement that is not met here, and why.
///
/// A list of them, as `Environment::satisfies` gives it, is in the order of
/// [`Requirement`] and never empty: its first is the reason to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unmet {
    pub requirement: Requirement,
    pub reason: Unavailable,
}

/// One thing a block needs of the place it runs in. The order of the variants
/// is the order the reasons are given in: the first unmet one is shown.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Requirement {
    /// Nothing serves this kind of block yet (an `rpc` fix).
    Unserved,
    /// A model route bound to the rule serves this task.
    Model(Task),
    /// A program runs under the process contract (sandboxed when `[sandbox]
    /// enabled`). Holds argv[0].
    Program(String),
    /// The language provider of the file offers this capability.
    Capability(Capability),
}

/// What a block needs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Requirements(BTreeSet<Requirement>);

impl Requirements {
    /// These requirements and `requirement` too.
    #[must_use]
    pub fn with(mut self, requirement: Requirement) -> Self {
        self.0.insert(requirement);
        self
    }

    /// Whether `requirement` is among them.
    pub fn contains(&self, requirement: &Requirement) -> bool {
        self.0.contains(requirement)
    }

    /// Every requirement, in the order reasons are given in.
    pub fn iter(&self) -> impl Iterator<Item = &Requirement> {
        self.0.iter()
    }

    /// The capabilities among them.
    pub fn capabilities(&self) -> impl Iterator<Item = Capability> + '_ {
        self.0.iter().filter_map(Requirement::capability)
    }

    /// The program among them, if any.
    pub fn program(&self) -> Option<&str> {
        self.0.iter().find_map(Requirement::program)
    }

    /// These requirements without the capabilities: what holds wherever the
    /// language is.
    #[must_use]
    pub fn without_capabilities(&self) -> Self {
        Self(
            self.0
                .iter()
                .filter(|r| r.capability().is_none())
                .cloned()
                .collect(),
        )
    }

    /// The requirements `capabilities` name, as a set.
    pub fn of_capabilities(capabilities: &[Capability]) -> Self {
        capabilities
            .iter()
            .map(|capability| Requirement::Capability(*capability))
            .collect()
    }
}

impl Extend<Requirement> for Requirements {
    fn extend<I: IntoIterator<Item = Requirement>>(&mut self, requirements: I) {
        self.0.extend(requirements);
    }
}

impl FromIterator<Requirement> for Requirements {
    fn from_iter<I: IntoIterator<Item = Requirement>>(requirements: I) -> Self {
        Self(requirements.into_iter().collect())
    }
}

impl Requirement {
    /// The capability this is, if it is one.
    pub fn capability(&self) -> Option<Capability> {
        match self {
            Self::Capability(capability) => Some(*capability),
            Self::Unserved | Self::Model(_) | Self::Program(_) => None,
        }
    }

    /// The program this is, if it is one.
    pub fn program(&self) -> Option<&str> {
        match self {
            Self::Program(program) => Some(program),
            Self::Unserved | Self::Model(_) | Self::Capability(_) => None,
        }
    }
}

impl Unmet {
    /// The reason to show of a list of unmet requirements: the first.
    pub fn first_reason(unmet: &[Unmet]) -> Unavailable {
        unmet
            .first()
            .map_or(Unavailable::NoProvider, |first| first.reason)
    }

    /// The first capability of a list of unmet requirements.
    pub fn first_capability(unmet: &[Unmet]) -> Option<Capability> {
        unmet
            .iter()
            .find_map(|unmet| unmet.requirement.capability())
    }
}
