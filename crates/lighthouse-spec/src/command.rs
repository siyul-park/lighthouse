//! The `command` check: a program (see [`crate::Program`]) whose result is
//! findings, and the files it is run for.

use std::borrow::Cow;

use lighthouse_model::ucm::{Capability, Requirement, Requirements};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    Block, CelCheck, CheckBlock, Env, Point, Program, SubjectKind, block::capabilities, glob_set,
};

/// An external program that checks files, by the process contract. Its
/// `output` says what it prints (`lines`, `sarif` or `status`); with `lines`,
/// exit `0` ran and found nothing and `1` ran and printed findings, one per
/// line, anything else (a signal, a timeout, a code outside `success`) is an
/// error that leaves the analysis incomplete, never clean. stderr is for
/// people, unless `stream: stderr` says the findings are on it (`go vet`):
/// only the lines that place themselves in a file of the project are findings
/// then. It runs without a shell in the project root, read-only by
/// contract. `{{ request.file.path }}` runs it once per file, `{{ request.files }}` over as many files as
/// the argument list allows, neither once over the project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CommandCheck {
    #[serde(flatten)]
    pub program: Program,
    /// Globs of project-relative paths the program is run for, such as
    /// `**/*.go`. Default: every file the rule's scope applies to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
}

impl Block for CommandCheck {
    fn name(&self) -> &'static str {
        "command"
    }

    fn requirements(&self, declared: &[Capability], _cel: Option<&Env>) -> Requirements {
        let program = self.program.command.first().cloned().unwrap_or_default();
        capabilities(declared).with(Requirement::Program(program))
    }

    fn deterministic(&self) -> bool {
        true
    }

    fn sources(&self) -> Vec<&str> {
        Vec::new()
    }

    fn prompt(&self) -> Option<&str> {
        None
    }

    fn program(&self) -> Option<&Program> {
        Some(&self.program)
    }
}

impl CheckBlock for CommandCheck {
    fn select(&self, _subject: SubjectKind) -> Option<SubjectKind> {
        None
    }

    fn as_cel(&self, _subject: SubjectKind) -> Option<Cow<'_, CelCheck>> {
        None
    }

    fn names_files(&self) -> bool {
        !self.files.is_empty()
    }

    fn model_only(&self) -> bool {
        false
    }

    fn judges_project(&self) -> bool {
        true
    }

    fn runs_in_process(&self) -> bool {
        true
    }

    /// The first problem with the command, described.
    fn problem(&self, _cel: &Env, subject: SubjectKind) -> Option<String> {
        self.program
            .problem_in(Point::Check, subject)
            .map(|why| format!("check: {why}"))
            .or_else(|| {
                glob_set(&self.files)
                    .err()
                    .map(|why| format!("check: `files`: {why}"))
            })
    }
}

/// The keys a `command` check may have besides the common ones.
pub(crate) fn fields() -> Vec<&'static str> {
    let mut own = crate::program::FIELDS.to_vec();
    own.push("files");
    own
}
