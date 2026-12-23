//! The models one task of a run asks: the clients by reference, the order a
//! request tries them in, the budget, the models that failed, what was asked
//! and what it cost, and the answers kept. Classification and the fix by an
//! agent each have a pool of their own, so each has its own budget. What a
//! pool has spent is a [`Tally`], which the checks of one fix share.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, PoisonError},
};

use lighthouse_model::{ModelRef, Task, Usage};
use lighthouse_plugin::{Model, ModelClient};
use lighthouse_spec::{Models as BoundModels, Routing};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::super::{Engine, client::Clients};
use crate::cache::{Cache, Digest, Error as CacheError};

/// How often a model may fail before the run asks it no more.
const MAX_FAILURES: usize = 3;

/// Why no model of a route answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The budget refused every model that was left.
    Budget,
    /// The models failed, or are no longer asked; the last reason.
    Failed(String),
}

/// The models of a task and what a run has spent on them.
pub(crate) struct Pool<'a> {
    clients: Clients<'a>,
    pub(crate) binding: &'a BoundModels,
    task: Task,
    /// Where answers are kept between runs.
    cache: Option<Cache>,
    /// The models built so far, by reference; `None` for one that cannot
    /// serve the task.
    built: Mutex<BTreeMap<String, Option<Arc<dyn ModelClient + 'a>>>>,
    tally: Arc<Tally>,
}

/// What a run has spent on the models of a task: the budget, the models that
/// failed, the answers it got and what there is to say about them.
#[derive(Debug, Default)]
pub(crate) struct Tally {
    /// The answers of this run, which the cache gives back only to the next.
    memo: Mutex<BTreeMap<Digest, Value>>,
    /// Requests that went through each route, to rotate its models.
    turns: Mutex<BTreeMap<String, usize>>,
    /// How often each model failed, and the last reason, by id.
    failures: Mutex<BTreeMap<String, (usize, String)>>,
    spent: Mutex<Spent>,
    notices: Mutex<BTreeSet<String>>,
}

#[derive(Debug, Default)]
struct Spent {
    usage: Usage,
    /// Requests that took from the budget.
    billed: usize,
    /// The questions left to review because the budget was spent, by rule and
    /// subject.
    over_budget: BTreeSet<(String, String)>,
}

impl Tally {
    /// The requests that went to a model, and what they cost.
    pub(crate) fn usage(&self) -> Usage {
        lock(&self.spent).usage
    }

    /// What the user should know about the models, under `budget`: a failure
    /// never makes the run incomplete, but it is not silent.
    pub(crate) fn notices(&self, budget: usize) -> Vec<String> {
        let mut notices: Vec<String> = lock(&self.notices).iter().cloned().collect();
        let over = lock(&self.spent).over_budget.len();
        if over > 0 {
            notices.push(format!(
                "the model budget ({budget}) was spent: {over} subject(s) are left to review"
            ));
        }
        notices
    }
}

impl Engine {
    /// The models `[models] agent` and the rules name; `None` when no agent
    /// is bound or the run asks no model.
    pub(crate) fn agents(&self) -> Option<Pool<'_>> {
        let bound = self.binding.bindings().any(|(task, _)| task == Task::Agent);
        (bound && !self.models.off).then(|| {
            Pool::of(
                self,
                Task::Agent,
                self.open_cache().transpose(),
                Arc::default(),
            )
        })
    }
}

impl<'a> Pool<'a> {
    /// The pool of `task` for a run of `engine` that keeps answers in
    /// `cache` and has spent `tally`; a cache that did not open is noted.
    pub(super) fn of(
        engine: &'a Engine,
        task: Task,
        cache: Result<Option<Cache>, CacheError>,
        tally: Arc<Tally>,
    ) -> Self {
        let pool = Self {
            tally,
            ..Self::new(engine.clients(), &engine.binding, task)
        };
        match cache {
            Ok(cache) => Self { cache, ..pool },
            Err(e) => {
                pool.note(format!("the answers of models are not kept: {e}"));
                pool
            }
        }
    }

    /// A pool that keeps no answer between runs.
    fn new(clients: Clients<'a>, binding: &'a BoundModels, task: Task) -> Self {
        Self {
            clients,
            binding,
            task,
            cache: None,
            built: Mutex::default(),
            tally: Arc::default(),
        }
    }

    /// The model of `reference` (`<provider>/<model>`), built once per run.
    /// One that does not resolve, or cannot serve the task, is noted.
    pub(crate) fn model(&self, reference: &str) -> Option<Arc<dyn ModelClient + 'a>> {
        let mut built = lock(&self.built);
        if let Some(model) = built.get(reference) {
            return model.clone();
        }
        let model = self.resolve(reference);
        built.insert(reference.to_owned(), model.clone());
        model
    }

    fn resolve(&self, reference: &str) -> Option<Arc<dyn ModelClient + 'a>> {
        let provider = ModelRef::parse(reference)
            .and_then(|model| Some((self.binding.provider(model.provider)?, model.model)));
        let Some((provider, model)) = provider else {
            self.note(format!(
                "model `{reference}` does not resolve to a declared provider; that binding is skipped"
            ));
            return None;
        };
        let model: Arc<dyn ModelClient + 'a> =
            Arc::from(self.clients.build(reference, model, &provider));
        let classifies = model
            .manifest()
            .capabilities
            .classification
            .is_some_and(|capability| capability.supported);
        if self.task == Task::Classification && !classifies {
            self.note(format!(
                "model `{reference}` does not list `classification`; that binding is skipped"
            ));
            return None;
        }
        Some(model)
    }

    /// The models of the route `route` in the order a request tries them: as
    /// written, or rotated by one more than the request before.
    pub(crate) fn order<'m>(
        &self,
        route: &str,
        models: &'m [Arc<dyn ModelClient + 'a>],
    ) -> impl Iterator<Item = &'m Arc<dyn ModelClient + 'a>> + use<'a, 'm> {
        let start = match self.binding.routing {
            Routing::RoundRobin if !models.is_empty() => {
                let mut turns = lock(&self.tally.turns);
                let turn = turns.entry(route.to_owned()).or_default();
                *turn += 1;
                (*turn - 1) % models.len()
            }
            _ => 0,
        };
        models.iter().cycle().skip(start).take(models.len())
    }

    /// The answer of the first of `order` that gives one, and that model.
    /// `kept` is the answer a model gave before, which is no request; `call`
    /// asks the model, and its failure moves on to the next. A model that has
    /// failed [`MAX_FAILURES`] times is not asked, and one that costs is asked
    /// only while the budget lasts.
    pub(crate) fn ask<'m, T>(
        &self,
        order: impl IntoIterator<Item = &'m Arc<dyn ModelClient + 'a>>,
        kept: impl Fn(&Model) -> Option<T>,
        call: impl Fn(&dyn ModelClient) -> Result<T, String>,
    ) -> Result<(T, &'m Model), Refusal>
    where
        'a: 'm,
    {
        let mut order = order.into_iter().peekable();
        if order.peek().is_none() {
            return Err(Refusal::Failed("no model is bound".to_owned()));
        }
        let mut refusal = Refusal::Budget;
        for model in order {
            let manifest = model.manifest();
            if let Some(answer) = kept(manifest) {
                return Ok((answer, manifest));
            }
            if let Some(reason) = self.skipped(&manifest.id) {
                refusal = Refusal::Failed(reason);
                continue;
            }
            if manifest.cost > 0.0 && !self.spend() {
                continue;
            }
            {
                let usage = &mut lock(&self.tally.spent).usage;
                usage.calls += 1;
                usage.cost += manifest.cost;
            }
            match call(model.as_ref()) {
                Ok(answer) => return Ok((answer, manifest)),
                Err(reason) => refusal = Refusal::Failed(self.failure(&manifest.id, reason)),
            }
        }
        Err(refusal)
    }

    /// Takes one unit of the budget for a request to a model that costs.
    fn spend(&self) -> bool {
        let mut spent = lock(&self.tally.spent);
        let left = spent.billed < self.binding.budget;
        spent.billed += usize::from(left);
        left
    }

    /// Why a model is skipped, when it failed [`MAX_FAILURES`] times.
    fn skipped(&self, model: &str) -> Option<String> {
        let failures = lock(&self.tally.failures);
        let (count, last) = failures.get(model)?;
        (*count >= MAX_FAILURES).then(|| last.clone())
    }

    /// Notes that `model` failed; at [`MAX_FAILURES`] it is skipped for the
    /// rest of the run. Returns the reason.
    fn failure(&self, model: &str, reason: String) -> String {
        let consequence = match self.task {
            Task::Classification => "",
            Task::Agent => ", its fixes are declined",
        };
        self.note(format!("model {model} failed{consequence}: {reason}"));
        let mut failures = lock(&self.tally.failures);
        let (count, last) = failures.entry(model.to_owned()).or_default();
        *count += 1;
        last.clone_from(&reason);
        if *count == MAX_FAILURES {
            self.note(format!(
                "model {model} failed {MAX_FAILURES} times; it is skipped for the rest of the run"
            ));
        }
        reason
    }

    /// The answer kept for `key`, this run or an earlier one.
    pub(crate) fn kept<T: DeserializeOwned>(&self, key: &Digest) -> Option<T> {
        lock(&self.tally.memo)
            .get(key)
            .and_then(|kept| serde_json::from_value(kept.clone()).ok())
            .or_else(|| self.cache.as_ref()?.get(key))
    }

    pub(crate) fn keep<T: Serialize>(&self, key: Digest, answer: &T) {
        if let Some(cache) = &self.cache {
            cache.put(key, answer);
        }
        if let Ok(value) = serde_json::to_value(answer) {
            lock(&self.tally.memo).insert(key, value);
        }
    }

    /// Counts the question of `rule` on `subject` as left to review for want
    /// of budget.
    pub(super) fn count_over_budget(&self, rule: &str, subject: &str) {
        lock(&self.tally.spent)
            .over_budget
            .insert((rule.to_owned(), subject.to_owned()));
    }

    /// What the run has spent on these models.
    pub(crate) fn tally(&self) -> &Arc<Tally> {
        &self.tally
    }

    pub(super) fn note(&self, note: String) {
        lock(&self.tally.notices).insert(note);
    }

    /// Writes the answers the cache is to keep and returns what the user
    /// should know about the models, see [`Tally::notices`].
    pub(crate) fn finish(&self) -> Vec<String> {
        if let Some(cache) = &self.cache
            && let Err(e) = cache.finish()
        {
            self.note(format!("the answers of models were not saved: {e}"));
        }
        self.tally.notices(self.binding.budget)
    }

    /// A pool of agents over `clients`, by the reference each answers to.
    #[cfg(test)]
    pub(crate) fn over(
        binding: &'a BoundModels,
        registry: &'a lighthouse_plugin::Registry,
        clients: Vec<(&str, Arc<dyn ModelClient + 'a>)>,
    ) -> Self {
        let pool = Self::new(
            Clients {
                registry,
                commands: None,
            },
            binding,
            Task::Agent,
        );
        lock(&pool.built).extend(
            clients
                .into_iter()
                .map(|(reference, client)| (reference.to_owned(), Some(client))),
        );
        pool
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests;
