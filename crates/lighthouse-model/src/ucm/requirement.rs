//! What a check or a fix needs of the place it runs in, as one value: the
//! block computes it, and the environment decides whether it is met. It names
//! capabilities of a language provider, so it lives with the code model.

use std::collections::BTreeSet;

use super::Capability;
use crate::{Task, Unavailable};

/// A requirement that is not met here, and why.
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
        self.0.iter().filter_map(|r| match r {
            Requirement::Capability(capability) => Some(*capability),
            _ => None,
        })
    }

    /// The program among them, if any.
    pub fn program(&self) -> Option<&str> {
        self.0.iter().find_map(|r| match r {
            Requirement::Program(program) => Some(program.as_str()),
            _ => None,
        })
    }

    /// Only the capabilities among them: what a provider decides.
    #[must_use]
    pub fn capabilities_only(&self) -> Self {
        Self(
            self.0
                .iter()
                .filter(|r| matches!(r, Requirement::Capability(_)))
                .cloned()
                .collect(),
        )
    }

    /// These requirements without the capabilities: what holds wherever the
    /// language is.
    #[must_use]
    pub fn without_capabilities(&self) -> Self {
        Self(
            self.0
                .iter()
                .filter(|r| !matches!(r, Requirement::Capability(_)))
                .cloned()
                .collect(),
        )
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
