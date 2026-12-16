//! The fix orchestrator: the only component that writes. A rule judges, a
//! fixer proposes, the orchestrator executes: it asks the fixer the catalog
//! names for each selected finding, lowers the proposals to text edits, orders
//! them by priority and drops overlapping ones, applies the rest, re-indexes
//! and re-checks, applies the safe fixes of the findings the change
//! introduced, rolls back every file that got worse and repeats until nothing
//! is left to do.

mod batch;
pub mod brief;
mod command;
mod context;
mod edits;
mod lower;
mod model;
mod node;
mod preview;
mod program;
mod propose;
mod rewrite;
mod run;
mod scan;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use lighthouse_model::{
    Fingerprint, Preview, Safety, Task,
    ucm::{Requirement, Requirements},
};
use lighthouse_plugin::FixRule;
use lighthouse_protocol::hash;
use lighthouse_spec::{Catalog, Fix, FixScope, Program, Rule, Server};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub use edits::unified_diff;
use model::AgentBrief;
pub use model::{BatchTrace, ModelCounts, ToolCounts};
pub(crate) use run::fix;

use crate::{FixTimings, Outcome};

/// The most apply-and-recheck rounds a run takes. A run ends sooner: at a
/// fixpoint, where no fix is left to apply; when files come back to a text
/// they had, or the texts of a round are those of an earlier one (fixes that
/// undo each other). The cap only keeps a run that does none of these from
/// going on for ever, and says so when it ends a run.
pub const MAX_ROUNDS: usize = 50;

/// The fixer of each rule, by rule id. Built from the catalog by the caller:
/// the engine knows no rules.
#[derive(Debug, Clone, Default)]
pub struct FixPlan {
    bindings: BTreeMap<String, FixBinding>,
    /// What the rules whose fix is by a model add to the brief, and how far
    /// they may go.
    models: BTreeMap<String, AgentBrief>,
    /// The rules whose fix is a command the run runs itself.
    commands: BTreeMap<String, CommandRun>,
    /// How far the edits of the fixes by CEL may go, by rule.
    scopes: BTreeMap<String, FixScope>,
    /// The priority of the fix of the rules that set one: the higher goes
    /// first when proposals of a round overlap.
    priorities: BTreeMap<String, i32>,
    /// The safety the project gives the fixes of a rule, whoever makes them.
    configured: BTreeMap<String, Safety>,
    /// What the fix of each rule is made of, hashed: the rule as the
    /// catalog has it. The fix of a finding is run again when it moves.
    revisions: BTreeMap<String, String>,
}

impl FixPlan {
    /// The fixer of every rule whose rule has a `fix` that is not by a
    /// model: the rule's id, under which its fixer is registered (a
    /// command is run by the fix run itself), with the cap its `safety` puts
    /// on what the fixer may claim.
    pub fn from_catalog(catalog: &Catalog) -> Self {
        let mut plan = Self::default();
        for rule in catalog.rules() {
            let Some(fix) = rule.primary_fix() else {
                continue;
            };
            if fix.kind.block().served_by() == Server::Agent {
                continue;
            }
            plan.insert(
                rule.id(),
                FixBinding {
                    fixer: FixedBy::Fixer(rule.id().to_owned()),
                    cap: rule.fix_safety(None),
                    languages: languages_of(rule),
                    requirements: rule.fix_requirements(None, None),
                    rule: rule_of(rule),
                },
            );
            plan.prioritize(rule.id(), fix.priority);
            plan.revisions.insert(
                rule.id().to_owned(),
                hash::sha256(serde_json::to_string(rule).unwrap_or_default()),
            );
            if fix.kind.block().served_by() == Server::Fixer {
                plan.scopes
                    .insert(rule.id().to_owned(), fix.scope(FixScope::Files));
            }
            if fix.kind.block().served_by() == Server::Program {
                plan.commands
                    .insert(rule.id().to_owned(), CommandRun::of(rule, fix));
            }
        }
        plan
    }

    /// Also gives the rules of `permitted` (the rules the project lets a
    /// model fix) the fix by a model, when they have a check and no fix of
    /// their own, or a fix of type `model`. `cap` is the widest scope the
    /// project allows any of them.
    #[must_use]
    pub fn with_model_fixes(
        mut self,
        catalog: &Catalog,
        permitted: &BTreeSet<String>,
        cap: FixScope,
    ) -> Self {
        for rule in catalog.rules() {
            let by_model = rule
                .fixes()
                .all(|fix| fix.kind.block().served_by() == Server::Agent);
            if !rule.has_check() || !by_model || !permitted.contains(rule.id()) {
                continue;
            }
            self.insert(
                rule.id(),
                FixBinding {
                    fixer: FixedBy::Model,
                    cap: rule.fix_safety(None),
                    languages: Vec::new(),
                    requirements: rule
                        .primary_fix()
                        .map_or_else(
                            || rule.fix_by_model().requirements(None),
                            |fix| fix.requirements(None),
                        )
                        .without_capabilities(),
                    rule: rule_of(rule),
                },
            );
            self.models.insert(
                rule.id().to_owned(),
                AgentBrief::of(rule.fix.as_ref(), &rule.examples, cap),
            );
            self.prioritize(rule.id(), rule.fix.as_ref().map_or(0, |f| f.priority));
        }
        self
    }

    /// Limits how far the edits of the fix of `rule` may go.
    #[must_use]
    pub fn with_scope(mut self, rule: &str, scope: FixScope) -> Self {
        self.scopes.insert(rule.to_owned(), scope);
        self
    }

    /// Gives the fixes of the rules of `safety` the safety the project says,
    /// whoever makes them and whatever the rule and the provider claim:
    /// the last word of the effective safety of a fix.
    #[must_use]
    pub fn with_safety(mut self, safety: impl IntoIterator<Item = (String, Safety)>) -> Self {
        for (rule, safe) in safety {
            if let Some(binding) = self.bindings.get_mut(&rule) {
                binding.cap = safe;
            }
            self.configured.insert(rule, safe);
        }
        self
    }

    fn prioritize(&mut self, rule: &str, priority: i32) {
        if priority != 0 {
            self.priorities.insert(rule.to_owned(), priority);
        }
    }

    /// The priority of the fix of `rule`: the higher goes first.
    pub(super) fn priority(&self, rule: &str) -> i32 {
        self.priorities.get(rule).copied().unwrap_or_default()
    }

    /// The safety of a fix of `rule` that its fixer says is `claimed`, under
    /// the `cap` of its rule: the project's word if it gave one, else the
    /// less safe of the two.
    pub(super) fn safety(&self, rule: &str, claimed: Safety, cap: Safety) -> Safety {
        self.configured
            .get(rule)
            .copied()
            .unwrap_or_else(|| claimed.max(cap))
    }

    /// How far the edits of the fix of `rule` may go: what a CEL fix declares
    /// or `references`, as for any fixer that declares nothing.
    pub(super) fn scope(&self, rule: &str) -> FixScope {
        self.scopes.get(rule).copied().unwrap_or_default()
    }

    /// What the fix of `rule` is made of, hashed.
    pub(super) fn revision(&self, rule: &str) -> &str {
        self.revisions.get(rule).map_or("", String::as_str)
    }

    /// The command the run itself runs to fix `rule`, if its fix is one.
    pub(super) fn command(&self, rule: &str) -> Option<&CommandRun> {
        self.commands.get(rule)
    }

    /// Names `binding` as the fix of `rule`.
    pub fn insert(&mut self, rule: impl Into<String>, binding: FixBinding) {
        self.bindings.insert(rule.into(), binding);
    }

    /// The rules with a fix, and how each is fixed, in the order of their ids.
    pub fn bindings(&self) -> impl Iterator<Item = (&str, &FixBinding)> {
        self.bindings.iter().map(|(rule, b)| (rule.as_str(), b))
    }

    /// How the findings of `rule` are fixed, if they are.
    pub fn get(&self, rule: &str) -> Option<&FixBinding> {
        self.bindings.get(rule)
    }
}

/// The fix by a command of a rule: the program the fix run itself runs for a
/// finding, through the rewrite path it shares with an agent.
#[derive(Debug, Clone)]
pub(super) struct CommandRun {
    /// The rule's own, which serves every language that gives none.
    default: Option<CommandBlock>,
    languages: BTreeMap<String, CommandBlock>,
    /// How far the change may go: the blocks of a rule agree.
    scope: FixScope,
    /// What the fix does, in the words of the rule's title.
    description: String,
}

/// One command block of a fix: the program and what holds it.
#[derive(Debug, Clone)]
pub(super) struct CommandBlock {
    program: Program,
    /// What the language of the file must provide for the fix to be made.
    requires: Requirements,
}

impl CommandBlock {
    fn new(fix: &Fix) -> Option<Self> {
        let program = fix.kind.block().program()?;
        Some(Self {
            program: program.clone(),
            requires: fix.requirements(None),
        })
    }
}

impl CommandRun {
    /// The command fix of `rule`, whose `primary` fix is a command.
    fn of(rule: &Rule, primary: &Fix) -> Self {
        let languages = rule
            .languages
            .iter()
            .filter_map(|(id, l)| Some((id.clone(), CommandBlock::new(l.fix.as_ref()?)?)))
            .collect();
        Self {
            default: rule.fix.as_ref().and_then(CommandBlock::new),
            languages,
            scope: primary.scope(FixScope::Files),
            description: rule.title.clone(),
        }
    }

    /// The block that fixes the files of `language`: the one the language
    /// gives, else the rule's own.
    pub(super) fn of_language(&self, language: &str) -> Option<&CommandBlock> {
        self.languages.get(language).or(self.default.as_ref())
    }
}

/// How one rule's findings are fixed, as the catalog says.
#[derive(Debug, Clone)]
pub struct FixBinding {
    /// What serves the rule.
    pub fixer: FixedBy,
    /// The effective safety of the fix at best, [`RuleSpec::fix_safety`]: what
    /// the fixer claims can only be as safe as this, unless the project gives
    /// the rule a safety of its own (see [`FixPlan::with_safety`]).
    pub cap: Safety,
    /// The languages of the examples of the rule: where its fix is known
    /// to apply.
    pub languages: Vec<String>,
    /// What the fix needs to run wherever the file is: when the
    /// [`Environment`](crate::Environment) cannot meet it, the rule's findings
    /// are declined with the reason.
    pub requirements: Requirements,
    pub rule: FixRule,
}

impl FixBinding {
    /// Who serves the fix, from what it needs: an agent when it needs a model,
    /// nobody when nothing serves it, the fix run itself when it needs a
    /// program, else a registered fixer.
    pub fn served_by(&self) -> Server {
        let needs = &self.requirements;
        if needs.contains(&Requirement::Model(Task::Agent)) {
            Server::Agent
        } else if needs.contains(&Requirement::Unserved) {
            Server::None
        } else if needs.program().is_some() {
            Server::Program
        } else {
            Server::Fixer
        }
    }
}

/// What makes a fix: a registered fixer, derived from the rule, or the
/// project's agent that edits, which guesses and is held to the checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FixedBy {
    /// The registered fixer with this id.
    Fixer(String),
    /// The agent `[models] agent` binds.
    Model,
}

/// What a fix run is asked to do.
#[derive(Debug, Clone, Default)]
pub struct FixRun {
    /// Fix findings under these paths; empty means the whole project.
    pub paths: Vec<PathBuf>,
    /// Fix findings of these rules; empty means every rule.
    pub rules: Vec<String>,
    /// Fix the findings with these fingerprints or unambiguous prefixes.
    pub fingerprints: Vec<String>,
    /// Findings to leave alone, such as those a judgment hides.
    pub skip: BTreeSet<Fingerprint>,
    /// Do everything but leave the files as they were.
    pub dry_run: bool,
    /// Whether `unsafe` fixes are written: `Some(true)` as `--unsafe-fixes`
    /// asks, `Some(false)` as `--no-unsafe-fixes` does, `None` as the
    /// project's `[fix] unsafe` says.
    pub unsafe_fixes: Option<bool>,
    /// Use this registered fixer for every selected finding instead of the
    /// catalog's; needs `rules` or `fingerprints`. Its proposals are
    /// `unsafe`.
    pub fixer: Option<String>,
    /// The check of the project as it stands on disk, made by the same engine,
    /// when the caller already has it: the first round takes it for its own
    /// instead of checking again.
    pub initial: Option<Outcome>,
}

/// What a fix run did.
#[derive(Debug, Default)]
pub struct FixReport {
    pub applied: Vec<AppliedFix>,
    pub declined: Vec<DeclinedFix>,
    /// Files whose text differs from the start, sorted by path. With
    /// `dry_run` they are what the run would have written.
    pub changes: Vec<FileChange>,
    /// Rounds that applied something.
    pub rounds: usize,
    /// What the user should know: files rolled back, rounds exhausted.
    pub notes: Vec<String>,
    /// The `unsafe` fixes, by any provider, that the checks accepted and the
    /// run left for a hand to apply: no `[fix] unsafe` and no `unsafe_fixes`,
    /// or a failing `[fix] verify` program, withheld them. With `dry_run` they
    /// are the same.
    pub previews: Vec<PreviewedFix>,
    /// What became of the findings given to a model, by rule; empty when
    /// no model was asked.
    pub models: BTreeMap<String, ModelCounts>,
    /// Requests that went to a model this run (kept answers are not counted),
    /// and what they cost.
    pub usage: lighthouse_model::Usage,
    /// Present when the model is an agent that edits: its runs and the time
    /// they took.
    pub model_edits: Option<EditUsage>,
    /// The check of the state the run ended in. After a dry run it describes
    /// the fixed text, which is no longer on disk.
    pub finished: Outcome,
    /// Where the time of the run went.
    pub timings: FixTimings,
}

/// What the runs of an agent that edits took, and did.
#[derive(Debug, Clone, PartialEq)]
pub struct EditUsage {
    /// Runs of the agent; answers kept from earlier runs are not counted.
    pub runs: usize,
    pub seconds: f64,
    /// What each run did, when its harness reported it.
    pub batches: Vec<BatchTrace>,
}

/// An `unsafe` fix that the checks accepted and the run was not permitted to
/// write, kept for a hand to apply: only if the files are still as it was
/// verified over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewedFix {
    pub rule_id: String,
    pub fixer: FixedBy,
    pub preview: Preview,
    /// The digest of each file the fix changes, as it was verified over.
    pub bases: BTreeMap<PathBuf, String>,
    /// The findings the fix was made for, this one among them: a run of a
    /// model is made for all the findings of a file, and applied for them
    /// all.
    pub batch: Vec<Fingerprint>,
}

/// A file's text before and after the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: PathBuf,
    pub before: String,
    pub after: String,
}

/// A finding that was left as it was, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct DeclinedFix {
    #[schemars(with = "String")]
    pub fingerprint: Fingerprint,
    #[serde(rename = "rule")]
    pub rule_id: String,
    #[serde(rename = "path", serialize_with = "slashed_path")]
    #[schemars(with = "String")]
    pub file: PathBuf,
    pub line: u32,
    pub reason: String,
}

/// A fix that was applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedFix {
    pub fingerprint: Fingerprint,
    pub rule_id: String,
    pub fixer: FixedBy,
    pub description: String,
    pub safety: Safety,
    /// Every file the fix changed.
    pub files: Vec<PathBuf>,
    pub round: usize,
    /// What the fix changes, kept only in a dry run, where no fix is written:
    /// `None` when it could not be shown.
    pub preview: Option<Preview>,
    /// Whether it is a safe fix of what the change of others introduced, in a
    /// file several of them edited: what it writes belongs to no one of them.
    /// In a file one fix edited it is part of that fix.
    pub follow_up: bool,
}

/// The languages of the examples of `rule`, sorted.
fn languages_of(rule: &Rule) -> Vec<String> {
    let languages: BTreeSet<&str> = rule.examples.iter().map(|e| e.language.as_str()).collect();
    languages.into_iter().map(str::to_owned).collect()
}

/// The rule as a fixer is told about it.
fn rule_of(rule: &Rule) -> FixRule {
    FixRule {
        id: rule.id().to_owned(),
        requirement: rule.requirement.clone(),
        context: rule.context.clone(),
    }
}

/// A path as the reports write it, with `/` on every platform.
fn slashed_path<S: serde::Serializer>(path: &Path, out: S) -> Result<S::Ok, S::Error> {
    out.serialize_str(&lighthouse_model::slashed(path))
}
