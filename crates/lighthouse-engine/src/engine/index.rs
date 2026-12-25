//! The index step: the providers are asked for the units whose key moved, or
//! whose imports' `api` did, and for nothing else.
//!
//! Per language it pulls `units` and the key of each from the graph, finds the
//! stale ones (no stored `fragment`, another key, or an import whose `api` is
//! not what was recorded), sends them to the provider in one request and sets
//! what comes back as `fragment` inputs. A unit whose `api` moved makes its
//! importers stale for the next round, and rounds go on until none does. No
//! stale unit means no request, so no provider process.

use std::collections::{BTreeMap, BTreeSet};

use lighthouse_graph::{Durability, Graph};
use lighthouse_plugin::{Fragments, Indexed, Unit};
use lighthouse_protocol::hash::Hasher;

use super::injections::Injecting;
use super::*;
use crate::{
    Error as EngineError,
    graph::{
        API, CLAIMED, Disk, EVERY, FRAGMENT, PROVIDER, Provider, Read, Stored, UNIT, UNITS, every,
    },
};
use lighthouse_model::ucm::{ORDERED_BY, PAYLOAD, Payload, REGIONS_UNIT};

/// The most units a message about a language names.
const NAMED: usize = 5;

/// One language of the step: its call and what is known of it.
struct Lane<'a> {
    language: usize,
    id: String,
    call: Call<'a>,
    /// The key of the unit of regions, none without regions.
    regions: Option<String>,
    disk: Disk,
}

/// What one provider is asked in a run: its units, and the regions of the host
/// files that selected it.
#[derive(Default)]
pub(super) struct Call<'a> {
    pub units: Vec<UnitCall<'a>>,
    pub regions: Vec<HostFile>,
}

/// A unit of files and the inputs it holds.
pub(super) struct UnitCall<'a> {
    pub id: String,
    pub files: Vec<&'a Input>,
}

/// A unit to send: what the provider is given of it.
struct Pending<'a> {
    id: String,
    key: String,
    sources: Vec<Source<'a>>,
}

/// What a lane's units give the run besides the model of its files.
#[derive(Default)]
struct Taken {
    /// The answers have source trees where the call hosts no regions.
    unexpected_sources: bool,
    notices: Vec<String>,
    incomplete: Vec<Incomplete>,
    /// The incomplete parts of the clean answers, which the key of their unit decides.
    keyed: Vec<Incomplete>,
}

impl Engine {
    /// Sets what the units of each language are made of and groups the inputs
    /// by the unit they are in, languages side by side. A host file's whole
    /// unit is a host unit. Returns the host units and the others.
    pub(super) fn plan_units<'a>(
        &self,
        inputs: &'a [Input],
        hosts: Option<&globset::GlobSet>,
        run: &mut Run,
    ) -> (BTreeMap<usize, Call<'a>>, BTreeMap<usize, Call<'a>>) {
        let (mut host, mut plain) = (BTreeMap::new(), BTreeMap::new());
        let mut guard = self.lock_graph();
        let graph = self.graph_in(&mut guard, &mut run.notices);
        for &language in &self.providers {
            let units = match self.group(graph, language, inputs) {
                Ok(units) => units,
                Err(e) => {
                    run.incomplete.push(Incomplete {
                        provider: Some(self.provider(language).manifest().id.clone()),
                        ..Incomplete::new(
                            None,
                            format!("the units of the language cannot be listed: {e}"),
                        )
                    });
                    continue;
                }
            };
            for unit in units {
                let is_host = hosts
                    .is_some_and(|hosts| unit.files.iter().any(|i| hosts.is_match(&i.file.path)));
                let calls = if is_host { &mut host } else { &mut plain };
                calls
                    .entry(language)
                    .or_insert_with(Call::default)
                    .units
                    .push(unit);
            }
        }
        (host, plain)
    }

    fn group<'a>(
        &self,
        graph: &mut Graph,
        language: usize,
        inputs: &'a [Input],
    ) -> Result<Vec<UnitCall<'a>>, EngineError> {
        let manifest = self.provider(language).manifest();
        let by_path: BTreeMap<String, &Input> = inputs
            .iter()
            .filter(|input| input.language == language)
            .map(|input| (lighthouse_spec::key(&input.file.path), input))
            .collect();
        let id = manifest.id.clone();
        graph.set_input(
            &PROVIDER,
            &id,
            self.provider_of(language),
            Durability::Static,
        )?;
        graph.set_input(
            &ORDERED_BY,
            &id,
            manifest.ordered_declarations,
            Durability::Static,
        )?;
        let claimed: Vec<String> = by_path.keys().cloned().collect();
        graph.set_input(&CLAIMED, &id, claimed, Durability::Volatile)?;
        let units = graph.query(&UNITS, &id)?;
        Ok(units
            .iter()
            .map(|unit| UnitCall {
                id: unit.id.clone(),
                files: unit
                    .files
                    .iter()
                    .filter_map(|p| by_path.get(p).copied())
                    .collect(),
            })
            .collect())
    }

    /// What decides a provider's answers besides the files of a unit.
    fn provider_of(&self, language: usize) -> Provider {
        let provider = self.provider(language);
        let manifest = provider.manifest();
        let mut hasher = Hasher::new();
        let mut part = |text: &str| {
            hasher.part(text);
        };
        part(&crate::cache::build_identity());
        part(lighthouse_protocol::VERSION);
        part(&manifest.id);
        part(&provider.identity());
        let options = self.ws.languages.get(&manifest.id);
        part(&serde_json::to_string(&options).unwrap_or_default());
        part(&self.ws.source_globs.join("\n"));
        part(&manifest.conventions.test_globs.join("\n"));
        // `source-ast` decides which files are asked for their syntax tree.
        part(&format!("{:?}", manifest.capabilities));
        for name in &manifest.units.env {
            part(&std::env::var(name).unwrap_or_default());
        }
        Provider {
            identity: hasher.hex(),
            by: manifest.units.by.into(),
            manifest: manifest.units.manifest.clone().unwrap_or_default(),
            settings: manifest.units.settings.clone(),
        }
    }

    /// Has each provider index the units it has no answer for, the providers
    /// side by side, and takes the answers of the others from the graph. A
    /// call that fails leaves its files and regions incomplete.
    pub(super) fn index_calls(
        &self,
        ws: &Workspace,
        calls: BTreeMap<usize, Call<'_>>,
        mut injecting: Option<&mut Injecting<'_>>,
        run: &mut Run,
    ) {
        let mut guard = self.lock_graph();
        let graph = self.graph_in(&mut guard, &mut run.notices);
        let mut lanes: Vec<Lane> = calls
            .into_iter()
            .map(|(language, call)| Lane {
                language,
                id: self.provider(language).manifest().id.clone(),
                regions: self.regions_key(language, &call.regions),
                call,
                disk: Disk::default(),
            })
            .collect();
        let started = std::time::Instant::now();
        let settled = self
            .settle(ws, graph, &mut lanes, run)
            .and_then(|()| self.drop_stale(graph, &lanes));
        run.timings.settle += started.elapsed();
        if let Err(e) = settled {
            run.incomplete.push(Incomplete::new(
                None,
                format!("the index cannot be kept: {e}"),
            ));
        }
        let started = std::time::Instant::now();
        for lane in &lanes {
            let taken = self.fetch(graph, lane, injecting.as_deref_mut(), run);
            run.notices.extend(taken.notices);
            run.keyed
                .extend(taken.keyed.into_iter().map(|part| Incomplete {
                    provider: Some(lane.id.clone()),
                    ..part
                }));
            run.incomplete
                .extend(taken.incomplete.into_iter().map(|part| Incomplete {
                    provider: Some(lane.id.clone()),
                    ..part
                }));
            if taken.unexpected_sources {
                run.incomplete.push(Incomplete {
                    provider: Some(lane.id.clone()),
                    ..Incomplete::new(
                        None,
                        "provider unexpectedly returned source ASTs for files that host no regions"
                            .to_owned(),
                    )
                });
            }
        }
        if let Some(injecting) = injecting {
            injecting.settle(graph, run);
        }
        run.timings.fetch += started.elapsed();
        run.timings
            .answers
            .push_str(&self.index_state(graph, &lanes));
    }

    /// What the providers answered for the units of `lanes`, hashed: the keys
    /// they were asked under, the interfaces they gave, the digests of their
    /// payloads, whether the graph holds each answer and payload, and the
    /// files outside the project they read. A report made of an answer that is
    /// missing or another is not the report of a run that has it.
    fn index_state(&self, graph: &Graph, lanes: &[Lane<'_>]) -> String {
        let mut hasher = Hasher::new();
        for lane in lanes {
            hasher.update(&lane.id);
            for (id, _) in lane.units() {
                let unit = lane.at(id);
                let held = lighthouse_graph::holds(graph, &PAYLOAD, &unit).unwrap_or(false);
                let stored = graph.input(&FRAGMENT, &unit).ok().flatten();
                hasher.update(id);
                hasher.update([u8::from(stored.is_some()), u8::from(held)]);
                let Some(stored) = stored else { continue };
                hasher.update(&stored.key);
                hasher.update(&stored.api);
                hasher.update(&stored.payload);
                hasher.update([u8::from(stored.clean)]);
                for (path, reason) in &stored.incomplete {
                    hasher.update(path.as_deref().map_or("", |p| p.to_str().unwrap_or("")));
                    hasher.update(reason);
                }
                for read in &stored.reads {
                    hasher.update(&read.path);
                    hasher.update(&read.hash);
                }
            }
        }
        hasher.hex()
    }

    /// Writes what the step set: the answers of the units, under their keys.
    pub(super) fn commit_index(&self, run: &mut Run) {
        let mut guard = self.lock_graph();
        let Some(graph) = guard.as_mut() else { return };
        let started = Instant::now();
        let committed = graph.commit();
        run.timings.commit += started.elapsed();
        if let Err(e) = committed {
            run.notices.insert(format!("the graph was not saved: {e}"));
        }
    }

    /// The key of the unit of regions: what the provider is given of it.
    fn regions_key(&self, language: usize, regions: &[HostFile]) -> Option<String> {
        if regions.is_empty() {
            return None;
        }
        let mut hasher = Hasher::new();
        let mut part = |bytes: &[u8]| {
            hasher.part(bytes);
        };
        part(self.provider_of(language).identity.as_bytes());
        for file in regions {
            part(file.file.path.to_string_lossy().as_bytes());
            part(&[u8::from(file.file.test)]);
            part(file.text.as_bytes());
            part(&serde_json::to_vec(&file.regions).unwrap_or_default());
        }
        Some(hasher.hex())
    }

    /// Rounds of asking the providers, while a unit is stale.
    fn settle(
        &self,
        ws: &Workspace,
        graph: &mut Graph,
        lanes: &mut [Lane<'_>],
        run: &mut Run,
    ) -> Result<(), EngineError> {
        let mut settled: BTreeSet<(String, String)> = BTreeSet::new();
        let claimed: Vec<std::sync::Arc<Vec<String>>> = lanes
            .iter()
            .map(|lane| Ok(graph.input(&CLAIMED, &lane.id)?.unwrap_or_default()))
            .collect::<Result<_, EngineError>>()?;
        let rounds = 1 + 2 * lanes.iter().map(|lane| lane.units().count()).sum::<usize>();
        for round in 0.. {
            let mut asked: Vec<(usize, Vec<Pending<'_>>)> = Vec::new();
            let mut recalled: Vec<(usize, Vec<String>)> = Vec::new();
            for (at, lane) in lanes.iter().enumerate() {
                let (stale, taken) = self.stale(graph, lane, &settled)?;
                if !stale.is_empty() {
                    asked.push((at, stale));
                }
                if !taken.is_empty() {
                    recalled.push((at, taken));
                }
            }
            if asked.is_empty() && recalled.is_empty() {
                break;
            }
            if round >= rounds {
                for (at, lane) in lanes.iter().enumerate() {
                    let asked = asked.iter().filter(|(of, _)| *of == at);
                    let asked = asked.flat_map(|(_, units)| units.iter().map(|p| p.id.as_str()));
                    let taken = recalled.iter().filter(|(of, _)| *of == at);
                    let taken = taken.flat_map(|(_, units)| units.iter().map(String::as_str));
                    let stale: BTreeSet<&str> = asked.chain(taken).collect();
                    if !stale.is_empty() {
                        run.incomplete.push(unsettled(&lane.id, &stale, rounds));
                    }
                }
                break;
            }
            // An answer taken back moved the `api` of its unit: what imports
            // it is judged again before anything is asked.
            if !recalled.is_empty() {
                continue;
            }
            let answers: Vec<(
                Result<Indexed, lighthouse_plugin::Error>,
                std::time::Duration,
            )> = in_pool(|| {
                asked
                    .par_iter()
                    .map(|(at, pending)| {
                        let held: Vec<Unit<'_>> = pending
                            .iter()
                            .map(|p| Unit {
                                id: &p.id,
                                files: &p.sources,
                            })
                            .collect();
                        let started = std::time::Instant::now();
                        let indexed =
                            self.provider(lanes[*at].language)
                                .index(ws, &held, &claimed[*at]);
                        (indexed, started.elapsed())
                    })
                    .collect()
            });
            for ((at, pending), (indexed, spent)) in asked.iter().zip(answers) {
                let lane = &lanes[*at];
                self.keep(graph, lane, pending, (indexed, spent), &mut settled, run)?;
            }
        }
        Ok(())
    }

    /// The units of the lane that need the provider: those it has no clean
    /// answer for under the key they have now, or whose imports are not what
    /// that answer saw, and for which no earlier answer of the unit is that.
    /// A unit that was asked and gave nothing clean is not asked again. Also
    /// the units whose earlier answer was taken back, which moves what others
    /// import.
    fn stale<'a>(
        &self,
        graph: &mut Graph,
        lane: &'a Lane<'_>,
        settled: &BTreeSet<(String, String)>,
    ) -> Result<(Vec<Pending<'a>>, Vec<String>), EngineError> {
        let (mut pending, mut recalled) = (Vec::new(), Vec::new());
        for (id, call) in lane.units() {
            let unit = lane.at(id);
            if settled.contains(&unit) {
                continue;
            }
            let key = self.key_of(graph, lane, id)?;
            let stored = graph.input(&FRAGMENT, &unit)?;
            let imports = Self::imports_now(graph, lane, stored.as_deref())?;
            let payload = lighthouse_graph::holds(graph, &PAYLOAD, &unit)?;
            if payload && stored.is_some_and(|stored| holds(&stored, (&key, &imports), &lane.disk))
            {
                continue;
            }
            if let Some((answer, payload)) = self.earlier(graph, lane, &unit, &key)? {
                graph.set_input(&FRAGMENT, &unit, answer, Durability::Volatile)?;
                graph.set_input(&PAYLOAD, &unit, payload, Durability::Volatile)?;
                recalled.push(id.to_owned());
                continue;
            }
            pending.push(Pending {
                id: id.to_owned(),
                key,
                sources: self.sources_of(lane, call),
            });
        }
        Ok((pending, recalled))
    }

    /// The `api` each import of an answer has now.
    fn imports_now(
        graph: &Graph,
        lane: &Lane<'_>,
        stored: Option<&Stored>,
    ) -> Result<BTreeMap<String, String>, EngineError> {
        let mut imports = BTreeMap::new();
        for (import, _) in stored.iter().flat_map(|stored| &stored.imports) {
            let now = graph.query(&API, &(lane.id.clone(), import.clone()))?;
            imports.insert(import.clone(), now.as_ref().clone());
        }
        Ok(imports)
    }

    /// The newest earlier answer of the unit that holds under the key and
    /// imports it has now, with its payload, if the graph still has both.
    fn earlier(
        &self,
        graph: &Graph,
        lane: &Lane<'_>,
        unit: &(String, String),
        key: &str,
    ) -> Result<Option<(Stored, Payload)>, EngineError> {
        for answer in FRAGMENT.retained(graph, unit)? {
            let imports = Self::imports_now(graph, lane, Some(&answer))?;
            if !holds(&answer, (key, &imports), &lane.disk) {
                continue;
            }
            let current = graph.input(&PAYLOAD, unit)?;
            let payloads = PAYLOAD.retained(graph, unit)?;
            for payload in current.iter().chain(&payloads) {
                if lighthouse_graph::digest(payload.as_ref())? == answer.payload {
                    return Ok(Some((answer.as_ref().clone(), payload.as_ref().clone())));
                }
            }
        }
        Ok(None)
    }

    /// The key of a unit of the lane, as hex.
    fn key_of(&self, graph: &Graph, lane: &Lane<'_>, id: &str) -> Result<String, EngineError> {
        if id == REGIONS_UNIT {
            return Ok(lane.regions.clone().unwrap_or_default());
        }
        let key = graph.query(&UNIT, &lane.at(id))?;
        Ok(crate::graph::hex(*key))
    }

    /// What the provider is given of a unit: its files, or the host files of
    /// its regions.
    fn sources_of<'a>(
        &self,
        lane: &'a Lane<'_>,
        unit: Option<&'a UnitCall<'_>>,
    ) -> Vec<Source<'a>> {
        let Some(unit) = unit else {
            return lane
                .call
                .regions
                .iter()
                .map(|file| Source {
                    file: &file.file,
                    text: &file.text,
                    regions: &file.regions,
                })
                .collect();
        };
        unit.files
            .iter()
            .map(|input| Source {
                file: &input.file,
                text: &input.text,
                regions: &[],
            })
            .collect()
    }

    /// Records what a provider answered: the notices and incomplete parts in the run, and
    /// each unit as the `fragment` input of the graph.
    fn keep(
        &self,
        graph: &mut Graph,
        lane: &Lane<'_>,
        pending: &[Pending<'_>],
        (indexed, spent): (
            Result<Indexed, lighthouse_plugin::Error>,
            std::time::Duration,
        ),
        settled: &mut BTreeSet<(String, String)>,
        run: &mut Run,
    ) -> Result<(), EngineError> {
        let id = &lane.id;
        run.timings.index.push((id.clone(), spent));
        run.timings.sent.push((id.clone(), pending.len()));
        let mut indexed = match indexed {
            Ok(indexed) => indexed,
            Err(e) => {
                let files: usize = pending.iter().map(|p| p.sources.len()).sum();
                if files > 0 {
                    run.incomplete.push(Incomplete { provider: Some(id.clone()), ..Incomplete::new(None, format!(
                            "language `{id}` had an execution error, {files} file(s) not analyzed: {e}"
                        )) });
                }
                Indexed::default()
            }
        };
        if !indexed.timings.is_empty() {
            run.timings
                .index_phases
                .push((id.clone(), std::mem::take(&mut indexed.timings)));
        }
        let clean = indexed.notices.is_empty() && indexed.incomplete.is_empty();
        run.notices.extend(indexed.notices);
        run.incomplete
            .extend(indexed.incomplete.into_iter().map(|part| Incomplete {
                provider: Some(id.clone()),
                ..part
            }));
        let answered: BTreeSet<&str> = indexed.units.iter().map(|u| u.id.as_str()).collect();
        settled.extend(
            pending
                .iter()
                .filter(|p| !clean || !answered.contains(p.id.as_str()))
                .map(|p| lane.at(&p.id)),
        );
        // Before the imports of the answered are recorded, which see that a
        // unit without an answer has no `api`.
        for asked in pending.iter().filter(|p| !answered.contains(p.id.as_str())) {
            withdraw(graph, &lane.at(&asked.id), asked.key.clone())?;
        }
        let apis: BTreeMap<&str, &str> = indexed
            .units
            .iter()
            .map(|unit| (unit.id.as_str(), unit.api.as_str()))
            .collect();
        let mut stored = Vec::new();
        for unit in &indexed.units {
            let Some(asked) = pending.iter().find(|p| p.id == unit.id) else {
                continue;
            };
            // A region is read against the whole project, whatever its
            // provider says: it is stale when any unit's `api` moved.
            let every = [EVERY.to_owned()];
            let imported = match unit.id == REGIONS_UNIT {
                true => &every[..],
                false => &unit.imports,
            };
            let imports = imported
                .iter()
                .map(|import| (import.clone(), api_now(graph, lane, &apis, import)))
                .collect();
            stored.push((
                lane.at(&unit.id),
                stored_of(unit, (asked, &lane.disk), clean, imports)?,
            ));
        }
        for (unit, (meta, payload)) in stored {
            graph.set_input(&FRAGMENT, &unit, meta, Durability::Volatile)?;
            graph.set_input(&PAYLOAD, &unit, payload, Durability::Volatile)?;
        }
        Ok(())
    }

    /// What the lane's units say besides their fragments, under their current
    /// keys, from the graph: the notices, the incomplete parts and the source trees.
    fn fetch(
        &self,
        graph: &Graph,
        lane: &Lane<'_>,
        mut injecting: Option<&mut Injecting<'_>>,
        run: &mut Run,
    ) -> Taken {
        let mut taken = Taken::default();
        for (id, unit) in lane.units() {
            let Ok(key) = self.key_of(graph, lane, id) else {
                continue;
            };
            let Ok(Some(stored)) = graph.input(&FRAGMENT, &lane.at(id)) else {
                continue;
            };
            if stored.key != key {
                continue;
            }
            taken.notices.extend(stored.notices.iter().cloned());
            let incomplete = stored
                .incomplete
                .iter()
                .map(|(path, reason)| Incomplete::new(path.clone(), reason.clone()));
            taken.incomplete.extend(incomplete.clone());
            if stored.clean {
                taken.keyed.extend(incomplete);
            }
            if !stored.sources {
                continue;
            }
            match (injecting.as_deref_mut(), unit) {
                (Some(injecting), Some(unit)) => {
                    injecting.unit(graph, (&lane.at(id), &stored, &unit.files), run);
                }
                (None, _) => taken.unexpected_sources = true,
                (Some(_), None) => {}
            }
        }
        taken
    }

    /// Takes the answers that were not given under the key their unit has now
    /// out of the model, of the units that were not asked too.
    fn drop_stale(&self, graph: &mut Graph, lanes: &[Lane<'_>]) -> Result<(), EngineError> {
        for lane in lanes {
            for (id, _) in lane.units() {
                let key = self.key_of(graph, lane, id)?;
                let unit = lane.at(id);
                if graph
                    .input(&FRAGMENT, &unit)?
                    .is_some_and(|stored| stored.key == key)
                {
                    continue;
                }
                withdraw(graph, &unit, key)?;
            }
        }
        Ok(())
    }
}

impl Lane<'_> {
    /// The units of the lane by id, each with its call; the unit of regions
    /// last, which has none.
    fn units(&self) -> impl Iterator<Item = (&str, Option<&UnitCall<'_>>)> {
        let own = self.call.units.iter();
        own.map(|unit| (unit.id.as_str(), Some(unit)))
            .chain(self.regions.iter().map(|_| (REGIONS_UNIT, None)))
    }

    fn at(&self, id: &str) -> (String, String) {
        (self.id.clone(), id.to_owned())
    }
}

/// What a run says of a language whose units are still stale after the last
/// round: what was read of them may not be what they import now.
fn unsettled(language: &str, stale: &BTreeSet<&str>, rounds: usize) -> Incomplete {
    let named: Vec<&str> = stale.iter().take(NAMED).copied().collect();
    let more = match stale.len() - named.len() {
        0 => String::new(),
        more => format!(" and {more} more"),
    };
    Incomplete {
        provider: Some(language.to_owned()),
        ..Incomplete::new(
            None,
            format!(
                "{} unit(s) were still stale after {rounds} rounds of indexing, their analysis may be out of date: {}{more}",
                stale.len(),
                named.join(", ")
            ),
        )
    }
}

/// Takes the answer of a unit out of the model: an empty one that is not clean
/// stands in for it, so that the unit is asked again and no stale fragment is
/// read. The graph keeps the answer for a later run that it holds for.
fn withdraw(
    graph: &mut Graph,
    unit: &(String, String),
    key: String,
) -> Result<(), lighthouse_graph::Error> {
    let empty = Stored {
        key,
        clean: false,
        ..Stored::default()
    };
    graph.set_input(&FRAGMENT, unit, empty, Durability::Volatile)?;
    graph.set_input(&PAYLOAD, unit, Payload::default(), Durability::Volatile)
}

/// Whether an answer is what a unit needs: asked under its key, clean, with
/// the files it read as they were and its imports' `api` as they are.
fn holds(stored: &Stored, (key, imports): (&str, &BTreeMap<String, String>), disk: &Disk) -> bool {
    stored.key == key
        && stored.clean
        && !stored.reads.iter().any(|read| read.moved(stored.at, disk))
        && stored
            .imports
            .iter()
            .all(|(import, seen)| imports.get(import) == Some(seen))
}

/// The `api` of an import once the answers of the round are in: the one a
/// returned unit gave, else the graph's. Of every unit, it is the hash of all.
fn api_now(graph: &Graph, lane: &Lane<'_>, round: &BTreeMap<&str, &str>, import: &str) -> String {
    let unit = |id: &str| match round.get(id) {
        Some(api) => (*api).to_owned(),
        None => graph
            .query(&API, &(lane.id.clone(), id.to_owned()))
            .map(|api| api.as_ref().clone())
            .unwrap_or_default(),
    };
    if import != EVERY {
        return unit(import);
    }
    every(graph, &lane.id, |id| Ok(unit(id))).unwrap_or_default()
}

/// A unit as stored: the answer with the key it was asked under, as what
/// the host reads of every unit and the fragments it reads of those it needs.
fn stored_of(
    unit: &Fragments,
    (asked, disk): (&Pending<'_>, &Disk),
    clean: bool,
    imports: Vec<(String, String)>,
) -> Result<(Stored, Payload), EngineError> {
    // What the host says of a file is read again from the run that builds the
    // model; a fragment keeps of `generated` only what the provider added.
    let mut fragments = unit.fragments.clone();
    for file in fragments
        .iter_mut()
        .flat_map(|fragment| &mut fragment.files)
    {
        let host = asked.sources.iter().find(|s| s.file.path == file.path);
        file.generated &= host.is_none_or(|s| !s.file.generated);
    }
    let payload = Payload {
        fragments,
        sources: serde_json::to_vec(&unit.sources)
            .map_err(|e| lighthouse_graph::Error::Encode(e.to_string()))?,
        methods: unit.methods.clone(),
    };
    let meta = Stored {
        key: asked.key.clone(),
        clean,
        imports,
        api: unit.api.clone(),
        reads: unit.reads.iter().map(|path| Read::of(path, disk)).collect(),
        at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| {
                i64::try_from(since.as_nanos()).unwrap_or(i64::MAX)
            }),
        notices: unit.notices.clone(),
        incomplete: unit
            .incomplete
            .iter()
            .map(|part| (part.path.clone(), part.reason.clone()))
            .collect(),
        sources: !unit.sources.is_empty(),
        payload: lighthouse_graph::digest(&payload)?,
    };
    Ok((meta, payload))
}
