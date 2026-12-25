//! The fix by a model: an agent that edits. For the findings of a file, a
//! program runs in a scratch copy of the project with the brief as its
//! prompt (see [`edit`]); what it changed is a proposal, which the
//! orchestrator applies in memory and keeps only if the checks accept it (see
//! [`verify`]). A model's word is never taken for the result, and what it may
//! change is limited by the scope of the fix (see [`super::rewrite`], the path
//! it shares with a command fix).

mod account;
mod edit;
mod extent;
mod reach;
mod trace;
mod verify;

use std::{
    sync::{Mutex, PoisonError},
    time::Duration,
};

use lighthouse_spec::{Example, Fix, FixScope};

use super::{FixPlan, brief};
use crate::{Engine, engine::Pool};
pub use account::ModelCounts;
pub(super) use account::{Account, Class, Event};
pub(super) use extent::choose as choose_extent;
pub(super) use reach::reach;
pub use trace::{BatchTrace, ToolCounts};
pub(super) use verify::{Verdict, judge, unasked};

/// How many findings of one file an agent is given at most.
pub(super) const MAX_FINDINGS: usize = 20;

/// The fixer of the findings given to a model: asks the agent each rule
/// is bound to (`[models] agent`, or its own `agent`) and counts what happens.
pub(super) struct ModelFixer<'e> {
    agents: Pool<'e>,
    /// The time the agents took to answer.
    took: Mutex<Duration>,
    plan: &'e FixPlan,
    pub(super) account: Account,
    /// What the agents said, for the notices of the run.
    said: Mutex<Vec<String>>,
    /// What the agents did, by run, for the report.
    traces: Mutex<Vec<BatchTrace>>,
    /// The tokens of context a brief may carry around the findings.
    context: usize,
}

impl<'e> ModelFixer<'e> {
    /// The fixer of the model fixes of `plan`; `None` when it has none or
    /// there is no agent to ask.
    pub(super) fn new(engine: &'e Engine, plan: &'e FixPlan) -> Option<Self> {
        if plan.rules.values().all(|planned| planned.model.is_none()) {
            return None;
        }
        Some(Self {
            agents: engine.agents()?,
            took: Mutex::default(),
            plan,
            account: Account::default(),
            said: Mutex::default(),
            traces: Mutex::default(),
            context: engine.config.fix().context,
        })
    }

    /// The agents that fix `rule`, in the order they are asked: the ones
    /// it binds, else the project's. Empty when none is bound to it.
    pub(super) fn agent_for(&self, rule: &str) -> &[String] {
        self.agents.binding.agent_for(rule)
    }

    /// What the fix of `rule` adds to the brief, if it is by a model.
    pub(super) fn brief_of(&self, rule: &str) -> Option<&'e AgentBrief> {
        self.plan.rules.get(rule)?.model.as_ref()
    }

    /// How far the fix of `rule` may go.
    pub(super) fn scope_of(&self, rule: &str) -> FixScope {
        self.brief_of(rule)
            .map_or_else(FixScope::default, |fix| fix.scope)
    }

    /// What the requests that went to a model this run took.
    pub(super) fn usage(&self) -> (lighthouse_model::Usage, Duration) {
        let took = *self.took.lock().unwrap_or_else(PoisonError::into_inner);
        (self.agents.tally().usage(), took)
    }

    /// What the agents did in the runs that were made now, in the order they
    /// finished; a kept answer has no events.
    pub(super) fn traces(&self) -> Vec<BatchTrace> {
        self.traces
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// What the user should know about the agents, once the run is over.
    pub(super) fn finish(&self) -> Vec<String> {
        let said = self.said.lock().unwrap_or_else(PoisonError::into_inner);
        self.agents
            .finish()
            .into_iter()
            .chain(said.iter().cloned())
            .collect()
    }
}

/// What a rule tells the agent besides its requirement, and how far the
/// agent may go.
#[derive(Debug, Clone)]
pub(super) struct AgentBrief {
    /// The `prompt` of the fix.
    instruction: Option<String>,
    /// Examples that show a fix, as the brief shows them.
    examples: Vec<Example>,
    /// The widest change allowed: the rule's own `scope`, narrowed by the
    /// project's.
    scope: FixScope,
}

impl AgentBrief {
    /// The fix by a model of a rule whose `fix` is `fix`, if any, with
    /// `cap` the widest scope the project allows.
    pub(super) fn of(fix: Option<&Fix>, examples: &[Example], cap: FixScope) -> Self {
        let instruction = fix.and_then(|f| f.kind.block().prompt()).map(str::to_owned);
        Self {
            instruction,
            examples: brief::examples_for(examples),
            scope: fix.map_or(cap, |fix| fix.scope(cap)),
        }
    }
}

#[cfg(test)]
mod tests;
