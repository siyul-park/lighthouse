//! Proposing fixes: which findings a fix run takes up, the fixer each is
//! given to, and what the fixer proposes, lowered to text edits.
//!
//! The fixes a run leaves for a hand to apply. A fix the run was not permitted
//! to write is kept in the graph with the digests of the files it was
//! verified over, whoever made it: a rule, a command, a plugin or an agent.
//! Applying it later is writing exactly what was shown, if the files are still
//! as they were, and never making the fix again.

use lighthouse_model::ucm::CodeModel;
use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use lighthouse_graph::{Durability, Graph, Input};
use lighthouse_model::{
    Diagnostic, Fingerprint, Safety,
    ucm::{Capability, Requirements, SymbolId, Unmet},
};
use lighthouse_plugin::FixRule;
use lighthouse_protocol::hash;
use lighthouse_spec::{FixScope, Program};
use serde::{Deserialize, Serialize};

use super::{
    DeclinedFix, FixBinding, FixPlan, FixRun, FixedBy,
    edits::{TextEdit, moved},
    lower::Sources,
    model::{Class, Event, ModelFixer},
    node::{Ask, FIX, FIXING, Fixed, Fixing, Made, NO_CHANGE, Subject},
    program::is_filter,
};
use crate::{Engine, Error, Outcome, Overlays, Place, engine::Scopes, tools};

/// Why a fix by a model is left to review when the run asks no model.
const NO_MODELS: &str =
    "left for review: models are off (`--no-models`); `review show` gives the brief";

/// Why a fix to apply has no preview kept.
pub(super) const NOT_KEPT: &str = "the preview is not kept (run without --no-cache, or fix again)";

/// The previews of the fixes a run withholds, by fingerprint, as JSON. They
/// are what the user was shown, so the graph keeps them until they have not
/// been read for as long as it keeps anything.
static PREVIEW: Input<String, String> = Input::new("preview").persisted();

/// Whose findings a round proposes fixes for: the rules, which derive a fix
/// from the finding, or a model, which is asked for one only once the rules
/// have had their say.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    Rules,
    Models,
}

/// Which findings a call of [`Proposer::propose`] takes up.
#[derive(Clone, Copy)]
pub(super) enum Taking<'a> {
    /// Those the run selected, in the files it fixes.
    Selected,
    /// Those of them whose fix, at its safest, the run may write: what a round
    /// that writes has a use for.
    Writable,
    /// Whatever the run selected, those of `findings` in `files`: the
    /// findings that a change introduced, for the safe fixes that follow it.
    Introduced {
        files: &'a [PathBuf],
        findings: &'a BTreeSet<Fingerprint>,
    },
}

/// What a fix run asks of fixers: the findings it takes up and the proposals
/// the fixers make of them.
pub(super) struct Proposer<'e> {
    pub(super) engine: &'e Engine,
    pub(super) plan: &'e FixPlan,
    pub(super) run: &'e FixRun,
    /// The fixer of the model fixes; `None` when no model is to be asked.
    pub(super) models: Option<ModelFixer<'e>>,
    /// Whether the fixes a run withholds are kept for a later run.
    keeping: bool,
    /// The previews to keep when the run ends.
    pending: RefCell<Vec<Proposal>>,
    /// What was hidden in any round of the run: a fix that moves what stands
    /// around a declaration can end its finding, and it still stays.
    hidden: RefCell<Hidden>,
    /// The time the programs of command fixes ran.
    pub(super) command_time: Cell<Duration>,
}

/// The declarations of the hidden findings of each rule.
type Hidden = BTreeMap<String, BTreeSet<SymbolId>>;

/// A finding's fix, lowered and ready to apply.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Proposal {
    pub(super) fingerprint: Fingerprint,
    pub(super) rule_id: String,
    /// Where the finding is, for reports.
    pub(super) file: PathBuf,
    pub(super) line: u32,
    pub(super) fixer: FixedBy,
    pub(super) description: String,
    pub(super) safety: Safety,
    /// Which proposal wins when those of a round overlap: the higher.
    pub(super) priority: i32,
    /// Shared by the proposals of one node.
    pub(super) edits: Arc<Vec<TextEdit>>,
    /// The files the edits are in, sorted.
    pub(super) files: Vec<PathBuf>,
    /// For a fix by a model, the place of its group in the chain of the
    /// pass: the later the group, the later it ran.
    pub(super) chain: usize,
    /// The digest of each file the edits are in, as the fix was made over it:
    /// the edits apply only over that text.
    pub(super) bases: BTreeMap<PathBuf, String>,
    /// The edits come from operations that only move declarations, so that the
    /// edits of a round on one file must keep its declarations together.
    pub(super) moves_only: bool,
}

impl Proposal {
    /// Its finding, left without the fix.
    pub(super) fn declined(&self, reason: String) -> DeclinedFix {
        DeclinedFix {
            fingerprint: self.fingerprint.clone(),
            rule_id: self.rule_id.clone(),
            file: self.file.clone(),
            line: self.line,
            reason,
        }
    }
}

/// The proposals that have the same edits: one change, for the findings of
/// them all.
#[derive(Debug, Clone)]
pub(super) struct Change {
    /// The first of them, which the change is shown and judged by.
    pub(super) proposal: Proposal,
    pub(super) others: Vec<Proposal>,
}

impl Change {
    /// Every proposal of the change, the first first.
    pub(super) fn all(&self) -> impl Iterator<Item = &Proposal> {
        std::iter::once(&self.proposal).chain(&self.others)
    }
}

impl<'e> Proposer<'e> {
    /// A proposer that asks the agents the project binds, and keeps the
    /// fixes the run withholds in the graph when the engine has a cache.
    pub(super) fn new(engine: &'e Engine, plan: &'e FixPlan, run: &'e FixRun) -> Self {
        Self {
            engine,
            plan,
            run,
            models: ModelFixer::new(engine, plan),
            keeping: engine.cache.is_some(),
            pending: RefCell::default(),
            hidden: RefCell::default(),
            command_time: Cell::new(Duration::ZERO),
        }
    }

    /// Counts `event` for the fix by a model of `rule`.
    pub(super) fn note_model(&self, rule: &str, event: Event) {
        if let Some(models) = &self.models {
            models.account.add(rule, event);
        }
    }

    /// The proposals this round can try over the files as `texts` stand in for
    /// the disk, with the findings that cannot be fixed declined. `taking`
    /// says which findings are taken up.
    pub(super) fn propose(
        &self,
        outcome: &Outcome,
        overlays: &Overlays,
        phase: Phase,
        taking: Taking<'_>,
    ) -> Result<(Vec<Proposal>, BTreeMap<Fingerprint, DeclinedFix>), Error> {
        let sources = Sources::new(&self.engine.ws.root, &outcome.project, overlays);
        let mut slots = Vec::new();
        let (mut proposals, mut declined) = (Vec::new(), BTreeMap::new());
        let mut asked_to_edit = Vec::new();
        let mut decline = |finding: &Diagnostic, reason: String| {
            declined.insert(finding.fingerprint.clone(), declining(finding, reason));
        };
        let (scopes, _) = Scopes::new(&self.run.paths, &self.engine.ws.root)?;
        let mut asks: Vec<Ask> = Vec::new();
        self.note_hidden(outcome);
        let selected = self.select(outcome, &scopes, taking);
        // A named finding stands for every finding its file's fix is for.
        let named =
            !matches!(taking, Taking::Introduced { .. }) && !self.run.fingerprints.is_empty();
        let mut taken: BTreeSet<&Fingerprint> = selected.iter().map(|d| &d.fingerprint).collect();
        for finding in selected {
            let binding = self.binding(&finding.rule_id);
            let model = binding.as_ref().is_some_and(|b| b.fixer == FixedBy::Model);
            if model != (phase == Phase::Models) {
                continue;
            }
            let Some(binding) = binding else {
                decline(finding, "the rule has no fix".to_owned());
                continue;
            };
            // A fix that cannot run here is declined before it is asked for.
            // What the run may write of the rest is settled after the checks.
            let place = Place {
                rule: &finding.rule_id,
                language: None,
            };
            if let Some(why) = self.engine.host().why_not(&place, &binding.requirements) {
                decline(
                    finding,
                    format!("left for review: {why}; `review show` gives the brief"),
                );
                continue;
            }
            match self.applied_preview(finding, &binding, &sources) {
                Some(Ok(proposal)) => {
                    let edits = proposal.edits.clone();
                    proposals.push(proposal);
                    if named {
                        let others = siblings(outcome, finding, &self.run.skip, &mut taken);
                        proposals.extend(others.into_iter().filter_map(|other| {
                            let kept = self.applied_preview(other, &binding, &sources)?.ok()?;
                            (kept.edits == edits).then_some(kept)
                        }));
                    }
                    continue;
                }
                Some(Err((class, reason))) => {
                    if model {
                        self.note_model(&finding.rule_id, Event::Declined(class));
                    }
                    decline(finding, reason);
                    continue;
                }
                None => {}
            }
            if model && self.models.is_none() {
                decline(finding, NO_MODELS.to_owned());
                continue;
            }
            if model {
                asked_to_edit.push((finding, binding));
                continue;
            }
            let at = (&sources, overlays);
            let slot = self.slot(outcome, finding, &binding, at, &mut asks);
            slots.push((finding, binding, slot));
        }
        let fixed = self.pull(outcome, overlays, &asks)?;
        for (finding, binding, slot) in slots {
            let mut of_file = None;
            let made = match slot {
                Slot::Asked(at) => match fixed[at].as_deref() {
                    Ok(Fixed::Made(made)) => {
                        if named && matches!(asks[at].subject, Subject::File { .. }) {
                            of_file = Some(made);
                        }
                        self.assembled(finding, &binding, made)
                    }
                    Ok(Fixed::Declined(reason)) | Err(reason) => Err(reason.clone()),
                },
                Slot::Done(made) => *made,
            };
            match made {
                Ok(proposal) => proposals.push(proposal),
                Err(reason) => {
                    decline(finding, reason);
                    continue;
                }
            }
            if let Some(made) = of_file {
                let others = siblings(outcome, finding, &self.run.skip, &mut taken);
                proposals.extend(
                    others
                        .into_iter()
                        .filter_map(|other| self.assembled(other, &binding, made).ok()),
                );
            }
        }
        proposals.extend(self.propose_edits(
            outcome,
            overlays,
            &sources,
            asked_to_edit,
            &mut decline,
        )?);
        Ok((proposals, declined))
    }

    /// The findings the run was asked to fix. A finding of a rule without a
    /// fix is left out unless the selection names it. The findings that a
    /// change introduced are taken up whatever rules the run selected.
    fn select<'o>(
        &self,
        outcome: &'o Outcome,
        scopes: &Scopes,
        taking: Taking<'_>,
    ) -> Vec<&'o Diagnostic> {
        let introduced = matches!(taking, Taking::Introduced { .. });
        let explicit =
            !introduced && (!self.run.rules.is_empty() || !self.run.fingerprints.is_empty());
        outcome
            .diagnostics
            .iter()
            .filter(|d| scopes.contains(&d.file))
            .filter(|d| match taking {
                Taking::Selected => true,
                Taking::Writable => self.binding(&d.rule_id).is_none_or(|binding| {
                    self.permits(self.plan.safety(&d.rule_id, Safety::Safe, binding.cap))
                }),
                Taking::Introduced { files, findings } => {
                    files.contains(&d.file) && findings.contains(&d.fingerprint)
                }
            })
            .filter(|d| {
                introduced || self.run.rules.is_empty() || self.run.rules.contains(&d.rule_id)
            })
            .filter(|d| {
                introduced
                    || self.run.fingerprints.is_empty()
                    || self
                        .run
                        .fingerprints
                        .iter()
                        .any(|p| d.fingerprint.as_str().starts_with(p.as_str()))
            })
            .filter(|d| !self.run.skip.contains(&d.fingerprint))
            .filter(|d| explicit || self.binding(&d.rule_id).is_some())
            .collect()
    }

    /// Adds the declarations a finding about which is hidden now, by a
    /// directive or a judgment.
    fn note_hidden(&self, outcome: &Outcome) {
        let mut hidden = self.hidden.borrow_mut();
        for d in self.hidden_findings(outcome).into_values() {
            if let Some(id) = d.symbol.as_deref().and_then(SymbolId::parse) {
                hidden.entry(d.rule_id.clone()).or_default().insert(id);
            }
        }
    }

    fn binding(&self, rule: &str) -> Option<Cow<'e, FixBinding>> {
        match &self.run.fixer {
            Some(fixer) => Some(Cow::Owned(FixBinding {
                fixer: FixedBy::Fixer(fixer.clone()),
                cap: Safety::Unsafe,
                languages: Vec::new(),
                // A named command fixer needs what its fix needs.
                requirements: self
                    .plan
                    .get(fixer)
                    .map(|named| named.requirements.clone())
                    .unwrap_or_default(),
                by: self.plan.get(fixer).map_or("cel", |named| named.by),
                rule: FixRule {
                    id: rule.to_owned(),
                    requirement: String::new(),
                    context: String::new(),
                },
            })),
            None => self.plan.get(rule).map(Cow::Borrowed),
        }
    }

    /// The first capability `requirements` need of the provider of `language`
    /// that it does not offer.
    pub(super) fn lacking(
        &self,
        rule: &str,
        language: &str,
        requirements: &Requirements,
    ) -> Option<Capability> {
        let place = Place {
            rule,
            language: Some(language),
        };
        let unmet = self.engine.host().gated(&place, requirements).err()?;
        Unmet::first_capability(&unmet)
    }

    /// Why an edit of a file in `language` cannot be verified before it is
    /// written, if it cannot.
    pub(super) fn overlay_gap(&self, language: &str) -> Option<String> {
        (!self
            .engine
            .registry
            .provides(language, Capability::Overlays)).then(|| {
            format!(
                "the provider of `{language}` does not analyze overlays, so an edit cannot be verified before it is written"
            )
        })
    }

    /// Where the fix of `finding` is made: the position of its ask among
    /// `asks`, else what came of it without the graph.
    fn slot(
        &self,
        outcome: &Outcome,
        finding: &Diagnostic,
        binding: &FixBinding,
        (sources, overlays): (&Sources, &Overlays),
        asks: &mut Vec<Ask>,
    ) -> Slot {
        let program = self
            .plan
            .command(self.run.fixer.as_deref().unwrap_or(&finding.rule_id));
        let made = match program {
            Some(command) => self.ask_command(outcome, finding, command, sources),
            None => self.ask_fixer(outcome, finding, binding, sources),
        };
        match (made, program) {
            (Ok(Some(mut ask)), _) => {
                if program.is_none() {
                    let hidden = self.hidden.borrow();
                    let held = hidden.get(&finding.rule_id);
                    ask.held = held.into_iter().flatten().cloned().collect();
                }
                asks.push(ask);
                Slot::Asked(asks.len() - 1)
            }
            (Ok(None), Some(command)) => Slot::Done(Box::new(self.propose_command(
                outcome,
                finding,
                (binding, command),
                (sources, overlays),
            ))),
            (Ok(None), None) => Slot::Done(Box::new(Err("the fix has no command".to_owned()))),
            (Err(reason), _) => Slot::Done(Box::new(Err(reason))),
        }
    }

    /// What a fix by a registered fixer is asked, or why it cannot be.
    fn ask_fixer(
        &self,
        outcome: &Outcome,
        finding: &Diagnostic,
        binding: &FixBinding,
        sources: &Sources,
    ) -> Result<Option<Ask>, String> {
        let engine = self.engine;
        let FixedBy::Fixer(id) = &binding.fixer else {
            return Err("a fix by a model is made by an agent that edits".to_owned());
        };
        let fixer = engine
            .registry
            .fixer(id)
            .ok_or_else(|| format!("fixer `{id}` is not registered"))?;
        let (overlay, analysis) = gate_languages(outcome.project.file(&finding.file));
        if let Some(part) = self.overlay_gap(overlay) {
            return Err(part);
        }
        if let Some(missing) =
            self.lacking(&finding.rule_id, analysis, &fixer.requirements_in(analysis))
        {
            return Err(format!(
                "language `{analysis}` lacks the capability `{missing}` the fix needs"
            ));
        }
        sources.text(&finding.file)?;
        let mut ask = self.asked(outcome, finding, None);
        let name = self.run.fixer.as_deref().unwrap_or(&finding.rule_id);
        if fixer.per_file(analysis) && self.plan.scope(name) != FixScope::Symbol {
            // The findings of the file then ask one thing, which the graph
            // answers once.
            ask.subject = Subject::File {
                rule: finding.rule_id.clone(),
                file: finding.file.clone(),
            };
        }
        Ok(Some(ask))
    }

    /// What a fix by a command is asked, or why it cannot be; `None` for a
    /// program that is not a filter, which the graph cannot stand for.
    fn ask_command(
        &self,
        outcome: &Outcome,
        finding: &Diagnostic,
        fix: &super::CommandRun,
        sources: &Sources,
    ) -> Result<Option<Ask>, String> {
        let language = outcome
            .project
            .file(&finding.file)
            .map_or("", |f| f.language.as_str());
        let program = fix.of_language(language).map(|block| &block.program);
        if !program.is_some_and(is_filter) {
            return Ok(None);
        }
        let block = self.block_of((&finding.rule_id, language), fix)?;
        sources.text(&finding.file)?;
        Ok(Some(self.asked(
            outcome,
            finding,
            Some(block.program.clone()),
        )))
    }

    fn asked(&self, outcome: &Outcome, finding: &Diagnostic, program: Option<Program>) -> Ask {
        Ask {
            subject: Subject::Finding {
                finding: Box::new(finding.clone()),
                attributes: outcome
                    .attributes
                    .get(&finding.fingerprint)
                    .cloned()
                    .unwrap_or_default(),
            },
            params: outcome
                .params
                .get(&finding.fingerprint)
                .cloned()
                .unwrap_or_default(),
            program,
            held: Vec::new(),
        }
    }

    /// The fixes the graph holds for `asks`, in order, made over `texts`
    /// where they are not held. The fixes by a command are pulled first, and
    /// their time is the time of the commands.
    fn pull(
        &self,
        outcome: &Outcome,
        overlays: &Overlays,
        asks: &[Ask],
    ) -> Result<Vec<Result<Arc<Fixed>, String>>, Error> {
        let mut guard = self.engine.lock_graph();
        let graph = guard.as_mut().ok_or_else(Error::not_open)?;
        // The nodes read the texts of the graph: they are those of the round.
        self.engine
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .set_overlays(graph, overlays)?;
        let rules: BTreeSet<&str> = asks.iter().map(|a| a.subject.rule()).collect();
        for rule in rules {
            if let Some(fixing) = self.fixing(rule) {
                graph.set_input(&FIXING, &rule.to_owned(), fixing, Durability::Stable)?;
            }
        }
        let programs: Vec<String> = asks
            .iter()
            .filter_map(|a| a.program.as_ref()?.command.first().cloned())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        for (tool, identity) in tools::identities(
            graph,
            &self.engine.ws.root,
            &outcome.project.files,
            &programs,
        )? {
            graph.set_input(
                &lighthouse_plugin::TOOL,
                &tool,
                identity,
                Durability::Stable,
            )?;
        }
        let graph: &Graph = graph;
        let mut fixed: Vec<Option<Result<Arc<Fixed>, String>>> = vec![None; asks.len()];
        for commands in [true, false] {
            let at: Vec<usize> = (0..asks.len())
                .filter(|&n| asks[n].program.is_some() == commands)
                .collect();
            let keys: Vec<(String, String)> = at.iter().map(|&n| asks[n].key()).collect();
            let started = Instant::now();
            let pulled = crate::engine::in_pool(|| {
                graph.par_map(keys, |graph, key| {
                    graph
                        .query(&FIX, key)
                        .map_err(|e| format!("the fixer failed: {e}"))
                })
            });
            if commands {
                self.command_time
                    .set(self.command_time.get() + started.elapsed());
            }
            for (n, made) in at.into_iter().zip(pulled) {
                fixed[n] = Some(made);
            }
        }
        Ok(fixed.into_iter().flatten().collect())
    }

    /// How the fix of `rule` is declared to the graph.
    fn fixing(&self, rule: &str) -> Option<Fixing> {
        let name = self.run.fixer.as_deref().unwrap_or(rule);
        let binding = self.binding(rule)?;
        let command = self.plan.command(name);
        let mut hasher = hash::Hasher::new();
        hasher.update(self.engine.setting());
        hasher.update(self.plan.revision(name));
        Some(Fixing {
            fixer: match (&binding.fixer, command) {
                (FixedBy::Fixer(id), None) => id.clone(),
                _ => String::new(),
            },
            scope: command.map_or_else(|| self.plan.scope(name), |c| c.scope),
            description: command.map(|c| c.description.clone()).unwrap_or_default(),
            requirement: binding.rule.requirement.clone(),
            context: binding.rule.context.clone(),
            revision: hasher.hex(),
        })
    }

    /// The proposal a fix is, else why there is none.
    pub(super) fn assembled(
        &self,
        finding: &Diagnostic,
        binding: &FixBinding,
        made: &Made,
    ) -> Result<Proposal, String> {
        let subject = finding.symbol.as_deref().and_then(SymbolId::parse);
        if let Some(why) = subject.and_then(|id| made.left.get(&id)) {
            return Err(why.clone());
        }
        // The fix left declarations where they are and edits nothing else.
        if made.edits.is_empty() && !made.left.is_empty() {
            return Err(NO_CHANGE.to_owned());
        }
        let safety = self.plan.safety(&finding.rule_id, made.safety, binding.cap);
        if safety == Safety::Unsafe && self.applies_previews() {
            return Err(NOT_KEPT.to_owned());
        }
        Ok(Proposal {
            fingerprint: finding.fingerprint.clone(),
            rule_id: finding.rule_id.clone(),
            file: finding.file.clone(),
            line: finding.span.start.line,
            fixer: binding.fixer.clone(),
            description: made.description.clone(),
            safety,
            priority: self.plan.priority(&finding.rule_id),
            edits: made.edits.clone(),
            files: made.bases.keys().cloned().collect(),
            chain: 0,
            bases: made.bases.clone(),
            moves_only: made.moves_only,
        })
    }
}

impl Proposer<'_> {
    /// Whether the run applies previews: it names findings and asks for
    /// `unsafe` fixes while the project does not write them unasked, where an
    /// `unsafe` fix is written only as it was shown. With `[fix] unsafe` the
    /// same words write a fix as it is made.
    pub(super) fn applies_previews(&self) -> bool {
        !self.run.fingerprints.is_empty()
            && self.run.unsafe_fixes == Some(true)
            && !self.engine.config.fix().unsafe_fixes
    }

    /// What applying previews makes of `finding`, if the run does: its kept
    /// preview, else why it has none. A fix that was never shown and may be
    /// unsafe is not made, and `None` leaves the finding to be fixed as ever.
    pub(super) fn applied_preview(
        &self,
        finding: &Diagnostic,
        binding: &FixBinding,
        sources: &Sources,
    ) -> Option<Result<Proposal, (Class, String)>> {
        if !self.applies_previews() {
            return None;
        }
        match self.kept(&finding.fingerprint, sources) {
            Ok(Some(proposal)) => Some(Ok(proposal)),
            Err(reason) => Some(Err((Class::Conflict, reason))),
            Ok(None) if binding.fixer == FixedBy::Model || binding.cap == Safety::Unsafe => {
                Some(Err((Class::Unanswered, NOT_KEPT.to_owned())))
            }
            Ok(None) => None,
        }
    }

    /// Keeps `proposal`, which the run withholds, for an application.
    pub(super) fn keep(&self, proposal: &Proposal) {
        if self.keeping {
            self.pending.borrow_mut().push(proposal.clone());
        }
    }

    /// Whether the run may write a fix of this safety, whoever makes it: a
    /// `safe` fix always, an `unsafe` one as the run asks (`--unsafe-fixes`,
    /// `--no-unsafe-fixes`) or else as the project's `[fix] unsafe` says.
    pub(super) fn permits(&self, safety: Safety) -> bool {
        let asked = self.run.unsafe_fixes;
        safety == Safety::Safe || asked.unwrap_or(self.engine.config.fix().unsafe_fixes)
    }

    /// The preview kept for the finding `fingerprint`, if the graph has one.
    fn shown(&self, fingerprint: &Fingerprint) -> Option<Proposal> {
        let shown = self.keeping.then(|| {
            let guard = self.engine.lock_graph();
            let graph = guard.as_ref()?;
            graph
                .input(&PREVIEW, &fingerprint.as_str().to_owned())
                .ok()?
        });
        shown
            .flatten()
            .and_then(|shown| serde_json::from_str(&shown).ok())
    }

    /// Why an application of previews writes nothing, if it must not: the
    /// findings it names no longer share one shown change, or that change is
    /// also for a finding hidden since it was shown.
    pub(super) fn unapproved(&self, outcome: &Outcome) -> Vec<DeclinedFix> {
        if !self.applies_previews() {
            return Vec::new();
        }
        let named: Vec<&Diagnostic> = outcome
            .diagnostics
            .iter()
            .chain(outcome.suppressed.iter().map(|s| &s.diagnostic))
            .filter(|d| {
                let print = d.fingerprint.as_str();
                self.run.fingerprints.iter().any(|p| print.starts_with(p))
            })
            .collect();
        let kept: Vec<Option<Proposal>> =
            named.iter().map(|d| self.shown(&d.fingerprint)).collect();
        let Some(first) = kept.iter().flatten().next() else {
            return Vec::new();
        };
        let same = |other: &Proposal| other.edits == first.edits && other.bases == first.bases;
        let hidden = self.hidden_findings(outcome);
        let shown_for_hidden = hidden
            .iter()
            .any(|(print, _)| self.shown(print).is_some_and(|p| same(&p)));
        let unshown = named.iter().zip(&kept).any(|(d, p)| {
            p.is_none()
                && self
                    .binding(&d.rule_id)
                    .is_some_and(|b| b.fixer == FixedBy::Model || b.cap == Safety::Unsafe)
        });
        let why = if !kept.iter().flatten().all(same) || unshown {
            "the findings named were shown different changes, or some none: apply one preview at a time, or fix again"
        } else if shown_for_hidden || named.iter().any(|d| hidden.contains_key(&d.fingerprint)) {
            "the change shown is also for a finding that a directive or a judgment hides now: fix again for a new preview"
        } else {
            return Vec::new();
        };
        named
            .iter()
            .map(|d| declining(d, format!("nothing is written: {why}")))
            .collect()
    }

    /// The findings a directive or a judgment hides.
    fn hidden_findings<'o>(
        &self,
        outcome: &'o Outcome,
    ) -> BTreeMap<&'o Fingerprint, &'o Diagnostic> {
        outcome
            .suppressed
            .iter()
            .map(|s| &s.diagnostic)
            .chain(
                outcome
                    .diagnostics
                    .iter()
                    .filter(|d| self.run.skip.contains(&d.fingerprint)),
            )
            .map(|d| (&d.fingerprint, d))
            .collect()
    }

    /// The preview kept for the finding `fingerprint`: `None` when none was
    /// made or the graph keeps nothing, and why not when a file it changes is
    /// not as it was verified over.
    pub(super) fn kept(
        &self,
        fingerprint: &Fingerprint,
        sources: &Sources,
    ) -> Result<Option<Proposal>, String> {
        let Some(proposal) = self.shown(fingerprint) else {
            return Ok(None);
        };
        let stale = proposal.bases.iter().find(|(file, base)| {
            let text = sources.text(file).ok();
            moved(base, text.as_ref().map(|text| text.as_str()))
        });
        match stale {
            Some((file, _)) => Err(format!(
                "`{}` is not as it was when the preview was made: apply the safe fixes first, or fix again for a new preview",
                file.display()
            )),
            None => Ok(Some(proposal)),
        }
    }

    /// Writes what the run kept, and the graph with it; why it could not, if
    /// it could not. A preview kept for a finding hidden now, of a change that
    /// is shown again without it, is dropped: the new one is what was shown.
    pub(super) fn finish_kept(&self, outcome: &Outcome) -> Option<String> {
        let kept = self.pending.take();
        let dropped: Vec<&Fingerprint> = self
            .hidden_findings(outcome)
            .into_keys()
            .filter(|print| {
                self.shown(print).is_some_and(|old| {
                    kept.iter()
                        .any(|new| new.edits == old.edits && new.bases == old.bases)
                })
            })
            .collect();
        let mut guard = self.engine.lock_graph();
        let graph = guard.as_mut()?;
        let written = dropped
            .into_iter()
            .map(|print| (print, Ok::<_, serde_json::Error>(String::new())))
            .chain(
                kept.iter()
                    .map(|p| (&p.fingerprint, serde_json::to_string(p))),
            )
            .try_for_each(|(fingerprint, shown)| {
                let Ok(shown) = shown else { return Ok(()) };
                graph.set_input(
                    &PREVIEW,
                    &fingerprint.as_str().to_owned(),
                    shown,
                    Durability::Stable,
                )
            });
        written
            .and_then(|()| graph.commit())
            .err()
            .map(|e| format!("the previews were not kept: {e}"))
    }
}

/// Where the fix of a finding is made.
enum Slot {
    /// In the graph: the position of its ask.
    Asked(usize),
    /// Without it, or not at all.
    Done(Box<Result<Proposal, String>>),
}

/// The languages a fix of `file` is gated by: the language of the host file,
/// whose provider analyzes the overlay the edit is verified in, and the
/// language the file is analyzed as, whose capabilities the fix needs.
pub(super) fn gate_languages(file: Option<&lighthouse_model::ucm::File>) -> (&str, &str) {
    file.map_or(("", ""), |f| (f.language.as_str(), f.analysis_language()))
}

/// The finding left without a fix, and why.
pub(super) fn declining(finding: &Diagnostic, reason: String) -> DeclinedFix {
    DeclinedFix {
        fingerprint: finding.fingerprint.clone(),
        rule_id: finding.rule_id.clone(),
        file: finding.file.clone(),
        line: finding.span.start.line,
        reason,
    }
}

#[cfg(test)]
mod tests;

/// The findings of the rule of `of` in its file that are neither `taken`,
/// which they are then, nor hidden.
fn siblings<'o>(
    outcome: &'o Outcome,
    of: &Diagnostic,
    skip: &BTreeSet<Fingerprint>,
    taken: &mut BTreeSet<&'o Fingerprint>,
) -> Vec<&'o Diagnostic> {
    outcome
        .diagnostics
        .iter()
        .filter(|d| d.rule_id == of.rule_id && d.file == of.file)
        .filter(|d| !skip.contains(&d.fingerprint) && taken.insert(&d.fingerprint))
        .collect()
}
