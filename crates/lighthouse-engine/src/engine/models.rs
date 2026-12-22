//! The models of a run: which model judges a rule, what asking costs, and
//! the answers kept between runs. A rule hands over the subjects it suspects;
//! this puts them to the layers of the rule's bindings, most specific
//! first, and an abstention or an unsure answer goes on to the next. A layer
//! is one model or several: a failure moves a request to the next of them.
//!
//! Putting what a file's rules queued to the models in as few requests as
//! possible: one request per subject and route, holding every rule that
//! resolves to that route on it, at most [`MAX_QUESTIONS`] questions long
//! (the overflow goes in the next request). Requests run concurrently. A
//! request moves to the next model of its route when a model fails.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{Arc, Mutex, PoisonError},
};

use crate::cache::{Cache, Digest, Error as CacheError, KeyBuilder, digest_of};
use lighthouse_model::{Diagnostic, ModelRef, Task};
use lighthouse_plugin::{
    Abstained, Answered, Ask, Decided, Explored, Model, ModelClient, Models, Question, Settle,
    Subject, fails, request_of,
};
use lighthouse_protocol::hash::sha256;
use rayon::prelude::*;

use super::{Scopes, client::Clients};

pub(crate) use pool::{Pool, Refusal, Tally};

mod pool;

/// The most questions put to a model in one request.
pub(super) const MAX_QUESTIONS: usize = 32;

/// The values the first eight hex digits of a digest take, which makes a
/// subject's place in the sample a share between 0 and 1.
const SAMPLE_SPAN: f64 = 4_294_967_296.0;

/// Why the model check of a rule did not run, as its notice opens.
const OFF: &str = "models are off";
const UNBOUND: &str = "no model is bound";

/// What a run needs to ask the models that classify: who is bound, what to
/// ask them of, and what they said.
pub(super) struct RunModels<'a> {
    pub(super) pool: Pool<'a>,
    /// The model attached to a rule by a revision, by rule id.
    attached: &'a BTreeMap<String, String>,
    /// The paths whose findings the run reports; the whole project when it
    /// asks about everything.
    scopes: Option<&'a Scopes>,
    /// The only subjects models are asked about, by fingerprint.
    fingerprints: Option<&'a BTreeSet<String>>,
    /// Models are not asked: the subjects stay for review.
    off: bool,
    collect: bool,
    seen: Mutex<BTreeMap<String, Subject>>,
    /// The probability of failing each subject was given, by fingerprint, and
    /// the model that gave it: the answer of the last one that gave one.
    answered: Mutex<BTreeMap<String, (f64, String)>>,
    /// What rules asked and has not been put to the models yet, by group.
    queued: Mutex<BTreeMap<String, Vec<Pending<'a>>>>,
}

/// What a rule asked and has not had answered: its binding layers, most
/// specific first, what to make of the judgments, and the digests of what the
/// models are told, which key their answers.
pub(super) struct Pending<'a> {
    pub(super) ask: Ask,
    pub(super) settle: Settle,
    pub(super) layers: Vec<Layer<'a>>,
    /// The state of each subject of the ask.
    pub(super) states: Vec<Digest>,
    /// The question the ask puts.
    pub(super) question: Digest,
}

/// A binding layer: the models one binding names, tried in turn.
pub(super) struct Layer<'a> {
    /// The references of the models, joined with `,`.
    pub(super) id: String,
    models: Vec<Arc<dyn ModelClient + 'a>>,
    /// The layer is the model a revision attached, the first one.
    pub(super) attached: bool,
}

/// The `i`th subject of the `p`th ask.
type At = (usize, usize);

/// P(fail) and the model that gave it as evidence names it, or why the
/// subject stays open.
type Answer = Result<(f64, String), Abstained>;

impl super::Engine {
    /// The model `reference` (`<provider>/<model>`) as a client, for the
    /// commands that train and evaluate it.
    pub fn model(&self, reference: &str) -> Result<Box<dyn ModelClient + '_>, super::Error> {
        let binding = &self.binding;
        let unknown = || super::Error::UnknownModel(reference.to_owned());
        let model = ModelRef::parse(reference).ok_or_else(unknown)?;
        let provider = binding.provider(model.provider).ok_or_else(unknown)?;
        Ok(self.clients().build(reference, model.model, &provider))
    }

    pub(super) fn clients(&self) -> Clients<'_> {
        Clients {
            registry: &self.registry,
            commands: self.commands.as_ref(),
        }
    }
}

impl<'a> RunModels<'a> {
    /// The models of a run of `engine` that reports `scopes`, keeping answers
    /// in `cache`, after what `tally` has spent.
    pub(super) fn new(
        engine: &'a super::Engine,
        scopes: &'a Scopes,
        cache: Result<Option<Cache>, CacheError>,
        tally: Arc<Tally>,
    ) -> Self {
        let options = &engine.models;
        Self {
            pool: Pool::of(engine, Task::Classification, cache, tally),
            attached: &options.attached,
            scopes: (!options.all && options.fingerprints.is_none()).then_some(scopes),
            fingerprints: options.fingerprints.as_ref(),
            off: options.off,
            collect: options.collect,
            seen: Mutex::default(),
            answered: Mutex::default(),
            queued: Mutex::default(),
        }
    }

    /// The subjects the rules put to the models this run, by fingerprint.
    pub(super) fn subjects(&self) -> BTreeMap<String, Subject> {
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The probabilities of failing the models gave this run, by fingerprint,
    /// with the model that gave each.
    pub(super) fn probabilities(&self) -> BTreeMap<String, (f64, String)> {
        self.answered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(super) fn record(&self, subject: &Subject, noul: f64, model: &str) {
        self.answered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(subject.key.clone(), (noul, model.to_owned()));
    }

    /// The notice for the rules of `rules` whose model check did not run: no
    /// model is bound to them, or models are off. Their subjects are not
    /// counted, for finding them takes the `abstain` of each, which a run that
    /// asks no model does not evaluate.
    pub(super) fn unjudged(&self, rules: &[&dyn lighthouse_plugin::Rule]) -> Option<String> {
        let mut ids: Vec<&str> = rules
            .iter()
            .filter(|rule| rule.reviews())
            .map(|rule| rule.manifest().id.as_str())
            .filter(|id| !self.asks(id))
            .collect();
        if ids.is_empty() {
            return None;
        }
        ids.sort_unstable();
        let why = if self.off { OFF } else { UNBOUND };
        Some(format!(
            "{why}: the model check of {} rule(s) did not run, their subjects are left to review ({})",
            ids.len(),
            ids.join(", ")
        ))
    }

    /// The layers that judge the rule, most specific binding first:
    /// the model a revision attached, the models the rule names, the
    /// project's. A reference that does not resolve, or whose model cannot
    /// classify, is skipped with a notice; a layer left with none abstains.
    pub(super) fn layers(&self, rule: &str) -> Vec<Layer<'a>> {
        if self.off {
            return Vec::new();
        }
        let attached = self.attached.get(rule).map(|model| vec![model.clone()]);
        let bound = std::iter::once(attached).chain(
            self.pool
                .binding
                .classifiers(rule)
                .map(|route| Some(route.to_vec())),
        );
        let mut found: Vec<Layer<'a>> = Vec::new();
        for (at, references) in bound.into_iter().enumerate() {
            let Some(references) = references else {
                continue;
            };
            let models: Vec<_> = references
                .iter()
                .filter_map(|r| self.pool.model(r))
                .collect();
            if models.is_empty() {
                continue;
            }
            let ids: Vec<&str> = models.iter().map(|m| m.manifest().id.as_str()).collect();
            let id = ids.join(",");
            if found.iter().all(|layer| layer.id != id) {
                let attached = at == 0;
                found.push(Layer {
                    id,
                    models,
                    attached,
                });
            }
        }
        found
    }

    /// Whether models are asked about a subject: it is one the run is limited
    /// to, else it lies in the files the run reports.
    pub(super) fn reported(&self, subject: &Subject) -> bool {
        if let Some(only) = self.fingerprints {
            return only.contains(&subject.key);
        }
        self.scopes
            .is_none_or(|scopes| scopes.contains(Path::new(&subject.state.file)))
    }

    /// The probability of failing a model gave the `i`th subject of `item`
    /// in an earlier run.
    pub(super) fn recall(&self, model: &Model, item: &Pending<'a>, i: usize) -> Option<f64> {
        self.pool.kept(&Self::key(model, item, i))
    }

    pub(super) fn keep(&self, model: &Model, item: &Pending<'a>, i: usize, noul: f64) {
        self.pool.keep(Self::key(model, item, i), &noul);
    }

    /// The key of an answer: the check's revision, the model at its version,
    /// what the model reads of the subject and what it is asked. The band is
    /// not part of it: the cache holds the raw probability.
    fn key(model: &Model, item: &Pending<'a>, i: usize) -> Digest {
        let mut key = KeyBuilder::new();
        key.part("model-answer")
            .part(&item.ask.revision)
            .part(named(model))
            .part(item.states[i])
            .part(item.question);
        key.finish()
    }
}

impl<'a> RunModels<'a> {
    /// Settles every ask: each layer of the cascade is put to the subjects
    /// still open, an abstention or an unsure answer going on to the next.
    pub(super) fn run(&self, pending: Vec<Pending<'a>>) -> Vec<(String, Vec<Diagnostic>)> {
        let mut judged: Vec<Vec<Answered>> = pending
            .iter()
            .map(|p| vec![Answered::Abstained(Abstained::Undecided); p.ask.subjects.len()])
            .collect();
        let layers = pending.iter().map(|p| p.layers.len()).max().unwrap_or(0);
        for layer in 0..layers {
            let groups = Self::groups(&pending, &judged, layer);
            let answers: Vec<(At, Answer)> = groups
                .par_iter()
                .flat_map_iter(|items| self.ask_group(&pending, layer, items))
                .collect();
            for ((p, i), answer) in answers {
                if let Ok((noul, model)) = &answer {
                    self.record(&pending[p].ask.subjects[i], *noul, model);
                }
                judged[p][i] = self.verdict(&pending[p], (layer, i), &judged[p][i], answer);
            }
        }
        pending
            .into_iter()
            .zip(judged)
            .map(|(p, judged)| (p.ask.rule.id, (p.settle)(judged)))
            .collect()
    }

    /// The open subjects the layer `layer` is to judge, grouped by the
    /// models and what they read of the subject: one request each.
    fn groups(pending: &[Pending<'a>], judged: &[Vec<Answered>], layer: usize) -> Vec<Vec<At>> {
        let mut groups: BTreeMap<(&str, Digest), Vec<At>> = BTreeMap::new();
        for (p, item) in pending.iter().enumerate() {
            let Some(models) = item.layers.get(layer) else {
                continue;
            };
            for (i, state) in item.states.iter().enumerate() {
                if matches!(judged[p][i], Answered::Decided(_)) {
                    continue;
                }
                groups
                    .entry((models.id.as_str(), *state))
                    .or_default()
                    .push((p, i));
            }
        }
        groups.into_values().collect()
    }

    /// What a layer says about the subjects at `items`, which share a state:
    /// kept answers first, the rest in requests of at most [`MAX_QUESTIONS`].
    fn ask_group(&self, pending: &[Pending<'a>], layer: usize, items: &[At]) -> Vec<(At, Answer)> {
        let route = &pending[items[0].0].layers[layer];
        let mut out = Vec::new();
        let mut todo = Vec::new();
        for &at in items {
            let item = &pending[at.0];
            if !self.reported(&item.ask.subjects[at.1]) {
                out.push((at, Err(Abstained::Undecided)));
                continue;
            }
            let kept = route.models.iter().find_map(|model| {
                let manifest = model.manifest();
                let noul = self.recall(manifest, item, at.1)?;
                Some((noul, named(manifest)))
            });
            match kept {
                Some(kept) => out.push((at, Ok(kept))),
                None => todo.push(at),
            }
        }
        for chunk in todo.chunks(MAX_QUESTIONS) {
            let order = self.pool.order(&route.id, &route.models);
            out.extend(self.send(order, pending, chunk));
        }
        out
    }

    /// One request, put to the models of the layer in turn until one answers.
    /// Only a failure or a refusal of the budget moves on; an abstention is an
    /// answer. Every model out, the subjects are left to review.
    fn send<'m>(
        &self,
        order: impl Iterator<Item = &'m Arc<dyn ModelClient + 'a>>,
        pending: &[Pending<'a>],
        chunk: &[At],
    ) -> Vec<(At, Answer)>
    where
        'a: 'm,
    {
        let answered = self
            .pool
            .ask(order, |_| None, |model| self.attempt(model, pending, chunk));
        match answered {
            Ok((answers, _)) => answers,
            Err(refusal) => {
                let open = match refusal {
                    Refusal::Failed(reason) => Abstained::Failed(reason),
                    Refusal::Budget => {
                        for &(p, i) in chunk {
                            let ask = &pending[p].ask;
                            self.pool
                                .count_over_budget(&ask.rule.id, &ask.subjects[i].key);
                        }
                        Abstained::OverBudget
                    }
                };
                chunk.iter().map(|&at| (at, Err(open.clone()))).collect()
            }
        }
    }

    /// The request to one model: the state of the subject, one question per
    /// rule.
    fn attempt(
        &self,
        model: &dyn ModelClient,
        pending: &[Pending<'a>],
        chunk: &[At],
    ) -> Result<Vec<(At, Answer)>, String> {
        let manifest = model.manifest();
        let params = request_of(
            pending[chunk[0].0].ask.subjects[chunk[0].1].state.clone(),
            chunk.iter().map(|&(p, _)| &pending[p].ask.rule),
        );
        let result = model.classify(&params).map_err(|e| e.to_string())?;
        if let Some(reason) = chunk.iter().find_map(|&(p, _)| {
            let rule = &pending[p].ask.rule.id;
            match result.answers.get(rule) {
                Some(answer) if answer.kind != "noul" => {
                    Some(format!("it gave an unusable answer type for `{rule}`"))
                }
                Some(answer) if !(0.0..=1.0).contains(&answer.noul) => {
                    Some(format!("it gave an invalid probability for `{rule}`"))
                }
                _ => None,
            }
        }) {
            return Err(reason);
        }
        let by = named(manifest);
        Ok(chunk
            .iter()
            .map(|&at| {
                let item = &pending[at.0];
                let rule = &item.ask.rule.id;
                let answer = result
                    .answers
                    .get(rule)
                    .map(|answer| (answer.noul, by.clone()))
                    .ok_or(Abstained::Undecided);
                if let Ok((noul, _)) = answer {
                    self.keep(manifest, item, at.1, noul);
                }
                (at, answer)
            })
            .collect())
    }

    /// What a model's answer makes of the subject at `(layer, i)`: failed when
    /// P(fail) reaches the band, otherwise open for the next layer. A subject
    /// that a layer could not be asked about stays so unless a later one fails
    /// it. The fail of
    /// the attached model on a sampled subject is an abstention instead, with
    /// what it said kept (`prior` is what the layers above made of it).
    fn verdict(
        &self,
        item: &Pending<'a>,
        (layer, i): At,
        prior: &Answered,
        answer: Answer,
    ) -> Answered {
        let kept = explored(prior);
        let refused = matches!(
            prior,
            Answered::Abstained(Abstained::OverBudget | Abstained::Failed(_))
        );
        let open = || {
            if kept.is_some() || refused {
                prior.clone()
            } else {
                Answered::Abstained(Abstained::Undecided)
            }
        };
        let (noul, model) = match answer {
            Ok(given) => given,
            Err(Abstained::Undecided) => return open(),
            Err(why) => return Answered::Abstained(why),
        };
        let Some(confidence) = fails(noul) else {
            return open();
        };
        let subject = &item.ask.subjects[i].key;
        let sample = item.layers[layer].attached
            && sampled(&item.ask.rule.id, subject, self.pool.binding.explore);
        if sample {
            return Answered::Abstained(Abstained::Explored(Explored { model, confidence }));
        }
        Answered::Decided(Decided {
            confidence,
            model,
            explored: kept.cloned(),
        })
    }
}

impl Models for RunModels<'_> {
    fn collecting(&self) -> bool {
        self.collect
    }

    fn asks(&self, rule: &str) -> bool {
        self.collect || self.scopes.is_none() || !self.layers(rule).is_empty()
    }

    fn observe(&self, subjects: Vec<Subject>) {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        for subject in subjects {
            seen.insert(subject.key.clone(), subject);
        }
    }

    fn queue(&self, group: &str, ask: Ask, settle: Settle) -> Option<Vec<Diagnostic>> {
        let layers = self.layers(&ask.rule.id);
        if layers.is_empty() {
            let unbound = vec![Answered::Abstained(Abstained::Unbound); ask.subjects.len()];
            return Some(settle(unbound));
        }
        let states = ask
            .subjects
            .iter()
            .map(|subject| digest_of(&subject.state).unwrap_or_default())
            .collect();
        let question = digest_of(&Question::new(&ask.rule)).unwrap_or_default();
        self.queued
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(group.to_owned())
            .or_default()
            .push(Pending {
                ask,
                settle,
                layers,
                states,
                question,
            });
        None
    }

    fn flush(&self, group: &str) -> Vec<(String, Vec<Diagnostic>)> {
        let pending = self
            .queued
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(group)
            .unwrap_or_default();
        self.run(pending)
    }
}

/// The model as evidence names it: `<provider>/<model>@<version>`.
pub(crate) fn named(model: &Model) -> String {
    format!("{}@{}", model.id, model.version)
}

/// Whether `notice` is the one that lists the rules whose model check did not
/// run, for a run that asked no model.
#[must_use]
pub fn is_unjudged_notice(notice: &str) -> bool {
    [OFF, UNBOUND].iter().any(|why| {
        notice
            .strip_prefix(why)
            .is_some_and(|rest| rest.starts_with(':'))
    })
}

/// Whether exploring takes the subject: the same subjects every run, a share
/// `explore` of them over many.
fn sampled(rule: &str, subject: &str, explore: f64) -> bool {
    let digest = sha256(format!("{rule}\0{subject}"));
    u32::from_str_radix(&digest[..8], 16).is_ok_and(|at| f64::from(at) / SAMPLE_SPAN < explore)
}

/// What an exploration of the subject said so far, kept when the layers below
/// have nothing to add.
fn explored(prior: &Answered) -> Option<&Explored> {
    match prior {
        Answered::Abstained(Abstained::Explored(explored)) => Some(explored),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
