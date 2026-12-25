//! Formatters in batches. A bundled program that takes `{{ request.files }}` and reads
//! nothing from the environment is run once for the files of a batch, by the
//! first file of the run to be judged, and the others take its answer.
//!
//! - A program that is `independent` finds in a file what a run over the file
//!   alone finds, so each file takes the findings the batch has on it.
//! - Of another, a batch that finds nothing says that no file has a finding,
//!   which a run of each file alone would only repeat. One that finds
//!   something cannot tell whose it is: it is halved until the batches that
//!   find nothing are answered and the files with findings are left to be
//!   run one by one, as a program that follows what a file names (`rustfmt`
//!   and the modules it declares) is judged by its own run.
//!
//! A batch that fails answers nothing either. A large batch is split into
//! parts, and the programs of all batches run side by side, at most half as
//! many as there are threads; their answers are joined in the order of the
//! files.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::atomic::{AtomicUsize, Ordering},
};

use lighthouse_model::{Diagnostic, RunScope};
use lighthouse_plugin::{BATCHED, Batched, CheckerManifest, Context, Error as PluginError};
use lighthouse_spec::{Batching, Stdin};
use serde_json::{Map, Value};

use super::{CommandChecker, Invocation, Launch, Printed, chunks};

/// The fewest files of a part of a batch run side by side with the others:
/// enough that a part costs more than the start of its program.
const PART: usize = 64;

/// The findings of the files the batches of a rule held.
type Findings = BTreeMap<PathBuf, Vec<Diagnostic>>;

/// What one run of a program over several files told.
enum Answer {
    /// The findings in each file.
    Told(Findings),
    /// It ran and found something it does not attribute to a file.
    Mixed,
    /// It did not run, or what it printed cannot be read.
    Failed,
}

/// What a check needs to run a program: its rule, context and params.
type Check<'a> = (&'a CheckerManifest, &'a Context<'a>, &'a Map<String, Value>);

impl CommandChecker {
    /// Whether the findings for a file come from batches: the programs are
    /// bundled and take their files as arguments, with nothing else to read.
    pub(crate) fn batched(&self, scope: RunScope) -> bool {
        self.bundled
            && scope == RunScope::File
            && self.arms.programs().next().is_some()
            && self.arms.programs().all(|p| {
                p.env.is_empty()
                    && p.matrix.is_none()
                    && (!p.batch.is_empty()
                        || (p.stdin == Stdin::None && p.batching() == Batching::Files))
            })
    }

    /// Whether the findings for a file may be stored: no program keeps a
    /// secret in its environment, and the rule either is bundled or says
    /// what its programs read, `independent` (the file alone) or `follows`
    /// (what it names too).
    pub(crate) fn cacheable(&self, scope: RunScope) -> bool {
        scope == RunScope::File
            && self.arms.programs().next().is_some()
            && self.arms.programs().all(|p| p.env.is_empty())
            && (self.bundled || self.arms.programs().all(|p| p.independent || p.follows))
    }

    /// Whether a program keeps a variable in its environment, which may be a
    /// secret.
    pub(crate) fn has_env(&self) -> bool {
        self.arms.programs().any(|p| !p.env.is_empty())
    }

    /// The `reads` of each program that says what it reads.
    pub(crate) fn reads(&self) -> Vec<Vec<String>> {
        let said = self.arms.programs().filter(|p| !p.reads.is_empty());
        said.map(|p| p.reads.clone()).collect()
    }

    /// Whether the findings for a file of `language` also depend on which
    /// files the project has: the program is cacheable but not `independent`,
    /// so it may read what the file names.
    pub(super) fn siblings(&self, scope: RunScope, language: &str) -> bool {
        self.cacheable(scope) && self.arms.of(language).is_some() && !self.alone(scope, language)
    }

    /// Whether the findings for a file of `language` are what the program
    /// finds in that file alone: it is cacheable and `independent`, or bundled
    /// and given the text on stdin, so that no other file, complete or not,
    /// changes them.
    fn alone(&self, scope: RunScope, language: &str) -> bool {
        self.cacheable(scope)
            && self.arms.program_of(language).is_some_and(|program| {
                program.independent || (self.bundled && program.stdin == Stdin::File)
            })
    }

    /// The programs the findings come from, by name.
    pub(crate) fn tools(&self) -> Vec<String> {
        let names: BTreeSet<&String> = self
            .arms
            .programs()
            .filter_map(|p| p.command.first())
            .collect();
        names.into_iter().cloned().collect()
    }

    /// What the batch of the file found in it, when the batch ran and told
    /// it: the answer is a node of the graph, shared by the files of the
    /// batch.
    pub(super) fn answered(
        &self,
        (meta, ctx, _): Check,
        file: &Path,
    ) -> Result<Option<Vec<Diagnostic>>, PluginError> {
        if !self.batched(meta.scope) || ctx.batch.files.is_empty() {
            return Ok(None);
        }
        let key = serde_json::to_string(&(&meta.id, &ctx.batch.variant, &ctx.batch.files))
            .map_err(|e| PluginError::Failed(e.to_string()))?;
        let batched = ctx
            .queries
            .pull(BATCHED, &key)?
            .downcast::<Batched>()
            .map_err(|_| PluginError::Failed(format!("`{BATCHED}` has an unexpected value")))?;
        let name = file.to_string_lossy();
        let Some((_, json)) = batched.answered.iter().find(|(path, _)| *path == name) else {
            return Ok(None);
        };
        batched
            .notices
            .iter()
            .for_each(|notice| ctx.notices.push(notice.clone()));
        serde_json::from_str(json)
            .map(Some)
            .map_err(|e| PluginError::Failed(e.to_string()))
    }

    /// The findings in each of `files` that a run of the program over them
    /// told, for the files of the language it is the program of. Files the
    /// rule is not applied to are left out by the host.
    pub(super) fn answers(&self, check: Check, files: &[PathBuf]) -> Result<Findings, PluginError> {
        let (_, ctx, _) = check;
        let mut by: BTreeMap<Option<&str>, Vec<PathBuf>> = BTreeMap::new();
        for path in files {
            let Some(file) = ctx.model.file(path) else {
                continue;
            };
            let language = file.analysis_language();
            if self.arms.of(language).is_some_and(|b| b.selects(path)) {
                let key = self.arms.is_language(language).then_some(language);
                by.entry(key).or_default().push(path.clone());
            }
        }
        let held = self.root_for(ctx, None)?;
        let root = held
            .as_ref()
            .map_or_else(|| ctx.workspace.root.clone(), |dir| dir.path().to_owned());
        // One job for each run of a program: its invocation and its files.
        let mut jobs: Vec<Job> = Vec::new();
        for (key, files) in by {
            let program = match key {
                Some(language) => self.arms.program_of(language),
                None => self.arms.own().map(|block| &block.program),
            };
            let Some(program) = program else {
                continue;
            };
            let Ok(mut runs) = self.invocations(program, check, &root) else {
                continue;
            };
            let (Some(run), None) = (runs.pop(), runs.first()) else {
                continue;
            };
            let Ok(groups) = run.grouped(files) else {
                continue;
            };
            let run = Rc::new(run);
            for group in groups {
                jobs.extend(
                    chunks(program.together(), &group)
                        .into_iter()
                        .flat_map(parts)
                        .map(|part| (run.clone(), part.to_vec())),
                );
            }
        }
        Ok(settle(jobs))
    }
}

/// A run of a program over some files.
type Job<'a> = (Rc<Invocation<'a>>, Vec<PathBuf>);

/// `files` in parts that are run side by side, [`bound`] at most, none of
/// fewer than [`PART`] files unless that is all there are.
fn parts(files: &[PathBuf]) -> std::slice::Chunks<'_, PathBuf> {
    let parts = (files.len() / PART).clamp(1, bound());
    files.chunks(files.len().div_ceil(parts).max(1))
}

/// The findings of the files of `jobs`: the programs of a round run side by
/// side, and what a run cannot attribute is run again over its halves in the
/// next, so that the clean half is answered at once and only the files with
/// findings run alone. A file left unanswered is checked by itself.
fn settle(mut jobs: Vec<Job>) -> Findings {
    let mut answers = Findings::new();
    while !jobs.is_empty() {
        let commands: Vec<Option<Vec<String>>> = jobs
            .iter()
            .map(|(run, files)| run.arguments_of(run.program.together(), files).ok())
            .collect();
        let launches: Vec<_> = jobs.iter().map(|(run, _)| run.launch()).collect();
        let printed = side_by_side(&launches, &commands);
        drop(launches);
        let mut again = Vec::new();
        for ((run, files), printed) in jobs.into_iter().zip(printed) {
            match printed.map_or(Answer::Failed, |printed| run.answer(&files, &printed)) {
                Answer::Told(found) => answers.extend(found),
                Answer::Mixed if files.len() > 1 => {
                    let (first, second) = files.split_at(files.len() / 2);
                    again.push((run.clone(), first.to_vec()));
                    again.push((run, second.to_vec()));
                }
                Answer::Mixed | Answer::Failed => {}
            }
        }
        jobs = again;
    }
    answers
}

/// What each command printed, [`bound`] of them running at a time. The threads
/// are its own and not the pool's: a batch may be run inside a query, which
/// must not wait on the pool.
fn side_by_side(launches: &[Launch], commands: &[Option<Vec<String>>]) -> Vec<Option<Printed>> {
    let next = AtomicUsize::new(0);
    let mut printed: Vec<Option<Printed>> = launches.iter().map(|_| None).collect();
    let work = || {
        let mut done = Vec::new();
        loop {
            let at = next.fetch_add(1, Ordering::Relaxed);
            let (Some(launch), Some(command)) = (launches.get(at), commands.get(at)) else {
                return done;
            };
            let ran = command.as_ref().and_then(|c| launch.run(c, &[], None).ok());
            done.push((at, ran));
        }
    };
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..bound().min(launches.len()))
            .map(|_| scope.spawn(work))
            .collect();
        for worker in workers {
            let done = worker
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
            for (at, ran) in done {
                printed[at] = ran;
            }
        }
    });
    printed
}

/// The most programs of a round run side by side: half the threads, since a
/// formatter such as Prettier or goimports keeps more than one core busy.
fn bound() -> usize {
    (rayon::current_num_threads() / 2).max(1)
}

impl Invocation<'_> {
    /// The findings in each of `files` from one run over them that printed
    /// `printed`, when they can be told apart: those of a program that is
    /// `independent` are on the file they name, and none of another's.
    fn answer(&self, files: &[PathBuf], printed: &Printed) -> Answer {
        let Ok(found) = self.collect(printed, None) else {
            return Answer::Failed;
        };
        if !self.program.independent && !found.is_empty() {
            return Answer::Mixed;
        }
        let mut by_file: Findings = files.iter().map(|f| (f.clone(), Vec::new())).collect();
        for diagnostic in found {
            match by_file.get_mut(&diagnostic.file) {
                Some(own) => own.push(diagnostic),
                // A tool that follows `mod` names the modules of the files it
                // was given: a file the run was not given has its own answer.
                None if !self.program.batch.is_empty() => {}
                None => return Answer::Failed,
            }
        }
        if !self.program.batch.is_empty() {
            // The run reaches a module through its parent, under the parent's
            // configuration, so what it names is a guess: only the files it
            // does not name are answered, the others are run alone.
            by_file.retain(|_, own| own.is_empty());
        }
        Answer::Told(by_file)
    }
}
