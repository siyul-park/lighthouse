//! What every check or fix block answers, whatever its `type`. This is the
//! only place that maps a kind to its questions: a consumer asks the block,
//! never the kind. A new kind is one struct, one impl of [`CheckBlock`] or
//! [`FixBlock`] and one arm of [`CheckKind::block`] or [`FixKind::block`];
//! the compiler lists every question it has yet to answer.
#![deny(clippy::wildcard_enum_match_arm)]

use std::borrow::Cow;

use lighthouse_model::{
    Safety, Task,
    ucm::{Capability, Requirement, Requirements},
};

use crate::{
    CelCheck, Check, CheckKind, Env, Fix, FixKind, FixScope, Program, RuleSpec, Select, Subject,
};

/// What every check or fix block answers.
pub trait Block {
    /// The `type` as written in a rule file.
    fn name(&self) -> &'static str;
    /// What it needs of the place it runs in: the block's declared
    /// capabilities and what its own kind implies. With `cel`, the
    /// capabilities that the edits of a CEL fix imply are read in it; `None`
    /// leaves them out, and is only for a caller that discards the
    /// capabilities.
    fn requirements(&self, declared: &[Capability], cel: Option<&Env>) -> Requirements;
    /// Whether the same input always gives the same result. Only a model is
    /// not.
    fn deterministic(&self) -> bool;
    /// The CEL expressions it evaluates, in a fixed order.
    fn sources(&self) -> Vec<&str>;
    /// What a model is told: the prompt of a check, or the instruction of a
    /// fix.
    fn prompt(&self) -> Option<&str>;
    /// The program it runs, if it is a command.
    fn program(&self) -> Option<&Program>;
}

/// What a check block answers besides [`Block`].
pub trait CheckBlock: Block {
    /// What it looks at for a rule about `subject`; `None` for a command.
    fn select(&self, subject: Subject) -> Option<Select>;
    /// The CEL check that runs it in this process: its own, or the one a
    /// model check stands on.
    fn as_cel(&self, subject: Subject) -> Option<Cow<'_, CelCheck>>;
    /// Whether it reads files that it names itself, so that it needs no
    /// example to run on.
    fn names_files(&self) -> bool;
    /// Whether it never reports without a model.
    fn model_only(&self) -> bool;
    /// Whether it may stand for a rule judged over the project.
    fn judges_project(&self) -> bool;
    /// Whether the engine runs it as a program of its own, without a model.
    fn runs_in_process(&self) -> bool;
    /// What is wrong with it, for a rule about `subject`.
    fn problem(&self, cel: &Env, subject: Subject) -> Option<String>;
}

/// Who makes the proposals of a fix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Server {
    /// A registered fixer.
    Fixer,
    /// The program the fix run itself runs.
    Program,
    /// An agent that edits.
    Agent,
    /// Nobody yet.
    None,
}

/// What a fix block answers besides [`Block`].
pub trait FixBlock: Block {
    /// How far its change may go when the project allows up to `cap`: the
    /// narrower of the two, and nobody widens.
    fn scope(&self, cap: FixScope) -> FixScope;
    /// Who serves it.
    fn served_by(&self) -> Server;
    /// Whether a language may give its own block of this kind.
    fn per_language(&self) -> bool;
    /// What is wrong with it, for a fix of `safety`.
    fn problem(&self, cel: &Env, safety: Safety) -> Option<String>;
}

/// The requirements of the capabilities `declared`.
pub(crate) fn capabilities(declared: &[Capability]) -> Requirements {
    Requirements::of_capabilities(declared)
}

impl CheckKind {
    /// The block of this kind.
    pub fn block(&self) -> &dyn CheckBlock {
        match self {
            Self::Cel(block) => block,
            Self::Command(block) => block,
            Self::Model(block) => block,
        }
    }

    /// The `type` as written in a rule file.
    pub fn name(&self) -> &'static str {
        self.block().name()
    }

    /// Whether the same input always gives the same findings.
    pub fn deterministic(&self) -> bool {
        self.block().deterministic()
    }

    /// The program of a `command` check.
    pub fn program(&self) -> Option<&Program> {
        self.block().program()
    }
}

impl FixKind {
    /// The block of this kind.
    pub fn block(&self) -> &dyn FixBlock {
        match self {
            Self::Cel(block) => block,
            Self::Command(block) => block.as_ref(),
            Self::Model(block) => block,
            Self::Rpc(block) => block,
        }
    }

    /// The `type` as written in a rule file.
    pub fn name(&self) -> &'static str {
        self.block().name()
    }

    /// The program of a `command` fix.
    pub fn program(&self) -> Option<&Program> {
        self.block().program()
    }
}

impl Check {
    /// What the check needs, with `cel` to read the capabilities its
    /// expressions imply.
    pub fn requirements(&self, cel: Option<&Env>) -> Requirements {
        self.kind.block().requirements(&self.requires, cel)
    }
}

impl Fix {
    /// What the fix needs, with `cel` to read the capabilities its edits
    /// imply.
    pub fn requirements(&self, cel: Option<&Env>) -> Requirements {
        self.kind.block().requirements(&self.requires, cel)
    }

    /// How far the fix may go when the project allows up to `cap`.
    pub fn scope(&self, cap: FixScope) -> FixScope {
        self.kind.block().scope(cap)
    }

    /// Whether the fix is made without a model, so that the same finding
    /// always gets the same proposal.
    pub fn deterministic(&self) -> bool {
        self.kind.block().deterministic()
    }
}

impl RuleSpec {
    /// What the check of the rule needs in `language`. Without a language,
    /// what every block of the rule needs besides capabilities: there is no
    /// provider to ask.
    pub(crate) fn check_requirements(
        &self,
        language: Option<&str>,
        cel: Option<&Env>,
    ) -> Requirements {
        match language {
            Some(language) => self
                .check_in(language)
                .map(|check| check.requirements(cel))
                .unwrap_or_default(),
            None => union(self.checks().map(|check| check.requirements(None))),
        }
    }

    /// What the fix of the rule needs in `language`; see
    /// [`RuleSpec::check_requirements`].
    pub(crate) fn fix_requirements(
        &self,
        language: Option<&str>,
        cel: Option<&Env>,
    ) -> Requirements {
        match language {
            Some(language) => self
                .fix_in(language)
                .map(|fix| fix.requirements(cel))
                .unwrap_or_default(),
            None => union(self.fixes().map(|fix| fix.requirements(None))),
        }
    }

    /// Whether a block of the rule asks a model to classify.
    pub fn asks_model(&self) -> bool {
        self.check_requirements(None, None)
            .contains(&Requirement::Model(Task::Classification))
    }

    /// The fix a rule has when the project lists it for a model and the rule
    /// has none of its own: an agent that edits, under the defaults.
    pub fn fix_by_model(&self) -> Fix {
        Fix {
            safety: Safety::Unsafe,
            requires: Vec::new(),
            priority: 0,
            kind: FixKind::Model(crate::ModelFix {
                prompt: None,
                scope: None,
            }),
        }
    }
}

/// What all of `blocks` need, besides capabilities.
fn union(blocks: impl Iterator<Item = Requirements>) -> Requirements {
    let mut all = Requirements::default();
    for block in blocks {
        all.extend(block.without_capabilities().iter().cloned());
    }
    all
}
