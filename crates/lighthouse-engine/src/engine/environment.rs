//! Whether a block can run here, decided in one place for whoever asks: the
//! gate of a run, the descriptor that tells a person beforehand, the fix run
//! that declines what cannot run, the tester and the review brief. A block
//! says what it needs ([`Requirements`]); this says whether the project and
//! the machine offer it, and when they do not, every requirement unmet and
//! why, in the order of [`Requirement`].
#![deny(clippy::wildcard_enum_match_arm)]

use std::fs;

use lighthouse_model::{
    ModelRef, Task, Unavailable,
    ucm::{Capability, Requirement, Requirements, Unmet},
};
use lighthouse_process::sandbox_available;
use lighthouse_spec::{ModelProvider, Models};

use super::Engine;

/// Where a block runs: the rule (for its model route) and, when known, the
/// language of the file.
pub struct Place<'a> {
    pub rule: &'a str,
    pub language: Option<&'a str>,
}

/// What this project and this machine offer.
pub struct Environment<'a> {
    sandboxed: bool,
    models: &'a Models,
    providers: Providers<'a>,
    installed: bool,
}

/// The capabilities the provider of a language offers, if one is registered.
type Providers<'a> = Box<dyn Fn(&str) -> Option<&'a [Capability]> + 'a>;

impl Engine {
    /// What this engine can run.
    pub fn environment(&self) -> Environment<'_> {
        Environment::new(self.ws.sandbox.enabled, &self.binding, |language| {
            self.language(language)
                .map(|provider| provider.manifest().capabilities.as_slice())
        })
    }
}

impl<'a> Environment<'a> {
    /// `sandboxed`: `[sandbox] enabled`, so the sandbox must work here.
    /// `providers` says what the provider of a language offers.
    pub fn new(
        sandboxed: bool,
        models: &'a Models,
        providers: impl Fn(&str) -> Option<&'a [Capability]> + 'a,
    ) -> Self {
        Self {
            sandboxed,
            models,
            providers: Box::new(providers),
            installed: false,
        }
    }

    /// Also requires that a program is on the `PATH`: what an example of a
    /// command needs to run on this machine.
    #[must_use]
    pub fn installed(mut self) -> Self {
        self.installed = true;
        self
    }

    /// Whether `requirements` are met at `place`, and if not, every one that
    /// is not, with why. A capability is asked of the provider only when the
    /// place has a language. A route of models is met when one of its models
    /// runs.
    pub fn satisfies(
        &self,
        place: &Place<'_>,
        requirements: &Requirements,
    ) -> Result<(), Vec<Unmet>> {
        let unmet: Vec<Unmet> = requirements
            .iter()
            .filter_map(|requirement| {
                self.meets(place, requirement).err().map(|reason| Unmet {
                    requirement: requirement.clone(),
                    reason,
                })
            })
            .collect();
        if unmet.is_empty() { Ok(()) } else { Err(unmet) }
    }

    /// The first capability of `requirements` that the provider of the
    /// language of `place` does not offer, ignoring every other requirement.
    pub fn lacking(&self, place: &Place<'_>, requirements: &Requirements) -> Option<Capability> {
        let unmet = self
            .satisfies(place, &requirements.capabilities_only())
            .err()?;
        unmet.into_iter().find_map(|unmet| match unmet.requirement {
            Requirement::Capability(capability) => Some(capability),
            Requirement::Unserved | Requirement::Model(_) | Requirement::Program(_) => None,
        })
    }

    fn meets(&self, place: &Place<'_>, requirement: &Requirement) -> Result<(), Unavailable> {
        match requirement {
            Requirement::Capability(capability) => self.capability(place.language, *capability),
            Requirement::Program(program) => self.program(program),
            Requirement::Model(task) => self.route(place.rule, *task),
            Requirement::Unserved => Err(Unavailable::NoProvider),
        }
    }

    fn capability(
        &self,
        language: Option<&str>,
        capability: Capability,
    ) -> Result<(), Unavailable> {
        let Some(language) = language else {
            return Ok(());
        };
        match (self.providers)(language) {
            Some(offered) if offered.contains(&capability) => Ok(()),
            _ => Err(Unavailable::NoCapability),
        }
    }

    /// A program runs in a sandbox that works when the project asks for one,
    /// and is installed when the place is a machine to run examples on.
    fn program(&self, program: &str) -> Result<(), Unavailable> {
        self.sandbox()?;
        if self.installed && !installed(program) {
            return Err(Unavailable::NoProvider);
        }
        Ok(())
    }

    /// A sandbox that works, when the project asks for one.
    fn sandbox(&self) -> Result<(), Unavailable> {
        if self.sandboxed && sandbox_available().is_err() {
            return Err(Unavailable::NoSandbox);
        }
        Ok(())
    }

    /// A route of models runs when one of its models does. A rule's own
    /// route, as a run takes it, falls back to the project's models: the
    /// layers of a run are tried in turn, and a layer none of whose models
    /// can classify abstains.
    fn route(&self, rule: &str, task: Task) -> Result<(), Unavailable> {
        let (route, none): (Vec<&String>, _) = match task {
            Task::Agent => (
                self.models.agent_for(rule).iter().collect(),
                Unavailable::NoAgentBinding,
            ),
            Task::Classification => (
                self.models
                    .route(rule)
                    .into_iter()
                    .flatten()
                    .chain(&self.models.classification)
                    .collect(),
                Unavailable::NoProvider,
            ),
        };
        let mut first = None;
        for reference in route {
            match self.member(reference) {
                Ok(()) => return Ok(()),
                Err(why) => {
                    first.get_or_insert(why);
                }
            }
        }
        Err(first.unwrap_or(none))
    }

    /// One model of a route: its provider exists, a budget pays for it if it
    /// costs, and a program that is a model runs like any program.
    fn member(&self, reference: &str) -> Result<(), Unavailable> {
        let provider = ModelRef::parse(reference)
            .and_then(|model| self.models.provider(model.provider))
            .ok_or(Unavailable::NoProvider)?;
        let (costs, program) = match provider {
            ModelProvider::Command { cost, .. } => (cost > 0.0, true),
            ModelProvider::Rpc { cost, .. } => (cost != Some(0.0), false),
        };
        if costs && self.models.budget == 0 {
            return Err(Unavailable::NoBudget);
        }
        if program { self.sandbox() } else { Ok(()) }
    }
}

/// Whether `program` is a path, or a name on the `PATH`.
fn installed(program: &str) -> bool {
    program.contains('/')
        || std::env::var_os("PATH").is_some_and(|path| {
            std::env::split_paths(&path)
                .any(|dir| fs::metadata(dir.join(program)).is_ok_and(|meta| meta.is_file()))
        })
}
