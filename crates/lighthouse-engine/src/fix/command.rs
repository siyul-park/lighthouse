//! The fix by a command: the program of a rule's `fix` runs for one
//! finding, through the rewrite path it shares with an agent that edits (see
//! [`super::rewrite`]). A program that reads the file on stdin and prints its
//! new text (`output: stdout`) is a filter and needs no copy of the project:
//! its fix is a node of the graph (see [`super::node`]). Every other program
//! runs in a scratch copy of the project and leaves its change there, which
//! no file-sized node can stand for. A change within the scope of the fix is
//! the proposal; a run that changed nothing declines the finding, with what
//! the program said as the reason.

use std::time::Instant;

use lighthouse_model::{Diagnostic, ucm::CodeModel};
use lighthouse_spec::{Output, Point};

use super::{
    CommandBlock, CommandRun, FixBinding,
    lower::Sources,
    program::{Launch, command_fix, filtered, run, unchanged},
    propose::{Proposal, Proposer},
    rewrite::{Changes, Scratch, World, collect},
};
use crate::{Outcome, Overlays};

impl Proposer<'_> {
    /// The block of `fix` for the files of `language`, or why the fix cannot
    /// be made in them.
    pub(super) fn block_of<'f>(
        &self,
        (rule, language): (&str, &str),
        fix: &'f CommandRun,
    ) -> Result<&'f CommandBlock, String> {
        if let Some(part) = self.overlay_gap(language) {
            return Err(part);
        }
        let block = fix
            .of_language(language)
            .ok_or_else(|| format!("the fix has no program for language `{language}`"))?;
        if let Some(missing) = self.lacking(rule, language, &block.requires) {
            return Err(format!(
                "language `{language}` lacks the capability `{missing}` the fix needs"
            ));
        }
        Ok(block)
    }

    /// The proposal of the command `fix` for `finding`, or why there is none.
    pub(super) fn propose_command(
        &self,
        outcome: &Outcome,
        finding: &Diagnostic,
        (binding, fix): (&FixBinding, &CommandRun),
        (sources, overlays): (&Sources, &Overlays),
    ) -> Result<Proposal, String> {
        let language = outcome
            .project
            .file(&finding.file)
            .map_or("", |f| f.language.as_str());
        let block = self.block_of((&finding.rule_id, language), fix)?;
        let text = sources.text(&finding.file)?;
        let params = outcome
            .params
            .get(&finding.fingerprint)
            .cloned()
            .unwrap_or_default();
        let world = World::new(&self.engine.files, outcome, overlays);
        let made = command_fix(
            (&block.program, finding, text.as_str(), &params),
            (fix.scope, &fix.description),
            &world,
            |launch| {
                let started = Instant::now();
                let changes = self.run_program(launch, &world);
                self.command_time
                    .set(self.command_time.get() + started.elapsed());
                changes
            },
        )?;
        self.assembled(finding, binding, &made)
    }

    /// Runs the program in a scratch copy of the project and gathers what it
    /// changed there.
    fn run_program(&self, launch: &Launch<'_>, world: &World<'_>) -> Result<Changes, String> {
        let program = launch.program;
        let workspace = &self.engine.ws;
        let scratch = Scratch::new(&self.engine.files, world.overlays)
            .map_err(|e| format!("the scratch copy of the project failed: {e}"))?;
        let ran = run(launch, workspace, scratch.path(), Some(scratch.path()))?;
        match program.output(Point::Fix) {
            Output::Stdout => filtered(launch, ran),
            _ => {
                let (changes, _) = collect(&scratch, world)?;
                if changes.is_empty() {
                    return Err(unchanged(&ran));
                }
                Ok(changes)
            }
        }
    }
}
