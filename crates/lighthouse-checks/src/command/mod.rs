//! The `command` check: a program under the process contract. It runs
//! without a shell in the project root, bounded in time and output, with the
//! one environment. What it printed is read as its `output` says: `lines`
//! (one finding per line), `sarif` (a SARIF log) or `status` (one finding
//! when the exit code is not in `success`). A code outside `success`, a
//! signal, a timeout or a program that cannot start is an error that leaves
//! the analysis incomplete, never clean. stderr is for people and only ever
//! explains an error, unless it is where a program prints what it found:
//! under `stream: stderr` (`go vet`, `gcassert`) the `lines` are read from
//! it, where only a line that places itself in a file of the project is a
//! finding and the rest is the program's chatter.

mod arms;
mod batch;
pub mod sarif;

use lighthouse_model::ucm::CodeModel;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use lighthouse_model::{Diagnostic, Position, RunScope, Span, slashed, squash};
use lighthouse_plugin::{
    CheckerManifest, Context, Error as PluginError, PATHS, PROJECT_STATE, READS, THIS_RUN,
};
use lighthouse_process::{
    Environment, Home, Job, Policy, context, copy_project, expand, referenced,
};
use lighthouse_protocol::hash::Hasher;
use lighthouse_spec::{
    Batching, Cwd, Output, Point, Program, Stdin, Stream, file_attribute,
    request::{FILE, FILES, RULE},
};

pub(crate) use arms::Arms;
use serde_json::{Map, Value, json};
use tempfile::TempDir;
use url::Url;

use crate::library::Absent;

/// The most bytes of arguments one run is given; more files go to more runs.
const ARGUMENT_BUDGET: usize = 96 * 1024;
/// The most characters of what a program printed that a message shows.
const SHOWN: usize = 400;

/// A `command` check, compiled.
pub(crate) struct CommandChecker {
    arms: Arms,
    /// What the rule says when a line only names a file.
    title: String,
    /// The program belongs to the bundled catalog, so its findings may be
    /// batched and cached as Lighthouse's own programs are.
    bundled: bool,
    /// The copy of the project with the texts of a fix run in place of its
    /// files, which a program that reads files is run in, and the digest of
    /// the texts it holds.
    copy: Mutex<Option<(String, Arc<TempDir>)>>,
    /// The attributes of a file that some languages have not.
    absent: Absent,
}

/// The params of a language over the rule's own (`None`: the rule's).
pub(crate) type ParamsIn<'a> = dyn Fn(Option<&str>) -> Result<Map<String, Value>, PluginError> + 'a;

impl CommandChecker {
    pub(crate) fn new(arms: Arms, title: &str, bundled: bool, absent: Absent) -> Self {
        Self {
            arms,
            title: title.to_owned(),
            bundled,
            copy: Mutex::new(None),
            absent,
        }
    }

    /// The findings of the rule over the file in `ctx`, or over the project;
    /// `params_in` gives the params of a language over the rule's own.
    pub(crate) fn check(
        &self,
        meta: &CheckerManifest,
        ctx: &Context,
        params_in: &ParamsIn,
    ) -> Result<Vec<Diagnostic>, PluginError> {
        let found = self.run_programs(meta, ctx, params_in)?;
        // What the program read is not known, so only a clean answer is kept:
        // one that finds something may be the doing of something outside the
        // project, which nothing here would see change.
        if !self.cacheable(meta.scope) && !found.is_empty() {
            ctx.queries.pull(THIS_RUN.name(), "")?;
        }
        Ok(found)
    }

    /// What the programs of the rule find, run as the scope asks.
    fn run_programs(
        &self,
        meta: &CheckerManifest,
        ctx: &Context,
        params_in: &ParamsIn,
    ) -> Result<Vec<Diagnostic>, PluginError> {
        if meta.scope == RunScope::File {
            let Some((file, text)) = ctx.file else {
                return Ok(Vec::new());
            };
            // A program reads the file itself, so it is the one of the language
            // the file is written in, whatever its regions are analyzed as.
            let language = file.language.as_str();
            let Some(block) = self.arms.of(language) else {
                return Ok(Vec::new());
            };
            if !block.selects(&file.path) {
                return Ok(Vec::new());
            }
            // A command line that names what the language of the file has not
            // is not applicable to it.
            if let Some(field) = self.lacking(&block.program, language) {
                ctx.notices.not_applicable(&meta.id, language, field);
                return Ok(Vec::new());
            }
            let params = params_in(Some(language))?;
            let held = self.root_for(ctx, Some(file.path.as_path()))?;
            let root = Self::root_of(ctx, &held);
            let program = &block.program;
            if self.siblings(meta.scope, language) {
                // What the file names may be any file of the project.
                ctx.queries.pull(PATHS, "")?;
            }
            if let Some(found) = self.answered((meta, ctx, &params), &file.path)? {
                return Ok(found);
            }
            let mut found = Vec::new();
            for run in self.invocations(program, (meta, ctx, &params), &root)? {
                found.extend(run.in_item(run.one(&file.path, Some(text.get())))?);
            }
            return Ok(found);
        }
        let held = self.root_for(ctx, None)?;
        let root = Self::root_of(ctx, &held);
        let mut found = Vec::new();
        for (language, program, files) in self.assigned(ctx) {
            let params = params_in(language.as_deref())?;
            for run in self.invocations(program, (meta, ctx, &params), &root)? {
                found.extend(run.in_item(self.over(&run, program, &files, ctx))?);
            }
        }
        Ok(found)
    }

    /// The attribute of a file that `program` names and `language` has not.
    fn lacking<'p>(&self, program: &'p Program, language: &str) -> Option<&'p str> {
        program
            .command
            .iter()
            .chain(&program.batch)
            .filter_map(|arg| file_attribute(arg))
            .find(|field| self.absent.lacks(field, language))
    }

    /// The directory the programs run in: the copy of the project, if any,
    /// else the project.
    fn root_of(ctx: &Context, held: &Option<Arc<TempDir>>) -> PathBuf {
        held.as_ref()
            .map_or_else(|| ctx.workspace.root.clone(), |dir| dir.path().to_owned())
    }

    /// The findings of one run of `program` over `files`, as many files per
    /// command as it takes.
    fn over(
        &self,
        run: &Invocation,
        program: &Program,
        files: &[PathBuf],
        ctx: &Context,
    ) -> Result<Vec<Diagnostic>, PluginError> {
        match program.batching() {
            Batching::Files => run.all(files.to_vec()),
            Batching::File => {
                let mut found = Vec::new();
                for file in files {
                    let text = program.stdin == Stdin::File;
                    let content = text.then(|| ctx.workspace.read(file)).transpose()?;
                    found.extend(run.one(file, content.as_deref())?);
                }
                Ok(found)
            }
            Batching::Once => run.collect(&run.invoke(&run.arguments(&[])?, &[], None)?, None),
        }
    }

    /// The findings in each of `files` that one run of the program over the
    /// batch tells.
    pub(crate) fn batch(
        &self,
        meta: &CheckerManifest,
        ctx: &Context,
        params: &Map<String, Value>,
        files: &[PathBuf],
    ) -> Result<BTreeMap<PathBuf, Vec<Diagnostic>>, PluginError> {
        self.answers((meta, ctx, params), files)
    }

    /// The runs of `program` for the rule `meta` over `ctx`, in `root`: one,
    /// or one for each item of its `matrix`, which may be none.
    fn invocations<'a>(
        &'a self,
        program: &'a Program,
        check: (&'a CheckerManifest, &'a Context<'a>, &Map<String, Value>),
        root: &Path,
    ) -> Result<Vec<Invocation<'a>>, PluginError> {
        let Some(name) = &program.matrix else {
            return Ok(vec![self.invocation(program, check, root, None)?]);
        };
        let (_, _, params) = check;
        let incomplete = PluginError::Incomplete;
        let items = match params.get(name) {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => items.clone(),
            Some(_) => return Err(incomplete(format!("param `{name}` is not a list"))),
        };
        items
            .iter()
            .map(|item| {
                let item = item
                    .as_object()
                    .and_then(|pairs| {
                        pairs
                            .iter()
                            .map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                            .collect::<Option<BTreeMap<String, String>>>()
                    })
                    .ok_or_else(|| {
                        incomplete(format!("an item of `{name}` is not an object of strings"))
                    })?;
                self.invocation(program, check, root, Some(item))
            })
            .collect()
    }

    /// The run of `program` for the rule `meta` over `ctx`, in `root`, for
    /// one `item` of its matrix.
    fn invocation<'a>(
        &'a self,
        program: &'a Program,
        (meta, ctx, params): (&'a CheckerManifest, &'a Context<'a>, &Map<String, Value>),
        root: &Path,
        item: Option<BTreeMap<String, String>>,
    ) -> Result<Invocation<'a>, PluginError> {
        let incomplete = PluginError::Incomplete;
        let mut declared = program.env.clone();
        let (mut label, mut values) = (String::new(), String::new());
        if let Some(item) = item {
            if let Some(why) = program.item_problem(&item) {
                return Err(incomplete(why));
            }
            values = json!(item).to_string();
            label = item
                .iter()
                .map(|(key, value)| format!("{key}={value}"))
                .collect::<Vec<_>>()
                .join(" ");
            declared.extend(item);
        }
        // A program whose findings may not be stored may read any file of the
        // project, unless it says which.
        if !self.cacheable(meta.scope) {
            let reads = json!(program.reads).to_string();
            match program.reads.is_empty() {
                true => ctx.queries.pull(PROJECT_STATE.name(), "")?,
                false => ctx.queries.pull(READS.name(), &reads)?,
            };
        }
        // A variable taken from the host is not in any key.
        if !referenced(&declared).is_empty() {
            ctx.queries.pull(THIS_RUN.name(), "")?;
        }
        let environment = Environment::new(
            &ctx.workspace.sandbox.plugin_env,
            &declared,
            context(
                &json!({ "id": meta.id }).to_string(),
                &Value::Object(params.clone()).to_string(),
            ),
            Home::User,
            |name| std::env::var(name).ok(),
        )
        .map_err(incomplete)?;
        Ok(Invocation {
            program,
            title: &self.title,
            meta,
            ctx,
            environment,
            label,
            values,
            root: root.to_owned(),
        })
    }

    /// Each program that runs over the project, with the files it is run for:
    /// the files it selects, whose language it is the program of. A program
    /// that names no file runs once, for no file.
    fn assigned(&self, ctx: &Context) -> Vec<(Option<String>, &Program, Vec<PathBuf>)> {
        let mut by: BTreeMap<Option<&str>, Vec<PathBuf>> = BTreeMap::new();
        for file in ctx.model.files() {
            let language = file.language.as_str();
            if self
                .arms
                .of(language)
                .is_some_and(|b| b.selects(&file.path))
            {
                let key = self.arms.is_language(language).then_some(language);
                by.entry(key).or_default().push(file.path.clone());
            }
        }
        let own = self.arms.own();
        if own.is_some_and(|b| b.program.batching() == Batching::Once) {
            by.entry(None).or_default();
        }
        by.into_iter()
            .filter_map(|(key, files)| {
                let block = match key {
                    Some(language) => self.arms.of(language),
                    None => own,
                }?;
                Some((key.map(str::to_owned), &block.program, files))
            })
            .collect()
    }

    /// The copy of the project the program is run in, when the run stands
    /// texts in place of files (a fix run checking candidate edits) and the
    /// program reads files: a program cannot read an overlay from the disk.
    /// One copy serves every run over the same texts.
    fn root_for(
        &self,
        ctx: &Context,
        file: Option<&Path>,
    ) -> Result<Option<Arc<TempDir>>, PluginError> {
        let overlays = &ctx.workspace.overlays;
        let relevant = file.map_or(!overlays.is_empty(), |file| overlays.contains_key(file));
        if !relevant {
            return Ok(None);
        }
        let mut digest = Hasher::new();
        for (path, text) in overlays {
            digest.update(path.to_string_lossy().as_bytes());
            digest.update(text.as_bytes());
        }
        let digest = digest.hex();
        let mut held = self.copy.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((same, dir)) = held.as_ref()
            && *same == digest
        {
            return Ok(Some(dir.clone()));
        }
        let failed = |e: std::io::Error| {
            PluginError::Incomplete(format!("the copy of the project failed: {e}"))
        };
        let dir = TempDir::new().map_err(failed)?;
        let root = &ctx.workspace.root;
        let files = lighthouse_spec::ProjectFiles::new(root, &ctx.workspace.ignores)
            .map_err(|e| PluginError::Incomplete(e.to_string()))?
            .list()
            .files;
        copy_project(root, &files, dir.path(), overlays).map_err(failed)?;
        let dir = Arc::new(dir);
        *held = Some((digest, dir.clone()));
        Ok(Some(dir))
    }
}

/// What a program that ran printed, and the exit code it ended with.
struct Printed {
    stdout: String,
    stderr: String,
    code: i32,
}

impl Printed {
    /// The non-blank lines of `stream`.
    fn lines(&self, stream: Stream) -> Vec<String> {
        self.on(stream)
            .lines()
            .map(str::trim_end)
            .filter(|l| !l.trim().is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// What `stream` holds.
    fn on(&self, stream: Stream) -> &str {
        match stream {
            Stream::Stdout => &self.stdout,
            Stream::Stderr => &self.stderr,
        }
    }
}

/// What a run of a program is started with.
struct Launch<'a> {
    program: &'a Program,
    /// Where the program runs, see [`Invocation`].
    root: &'a Path,
    sandbox: &'a Policy,
    environment: &'a Environment,
}

impl Launch<'_> {
    /// Runs `command` and keeps what it printed, unless it did not run as
    /// the program says.
    fn run(
        &self,
        command: &[String],
        stdin: &[u8],
        file: Option<&Path>,
    ) -> Result<Printed, PluginError> {
        let shown = command.join(" ");
        let incomplete = |what: String| PluginError::Incomplete(format!("`{shown}` {what}"));
        let program = self.program;
        let root = self.root;
        let dir = match (program.cwd, file) {
            (Cwd::File, Some(file)) => root.join(file.parent().unwrap_or(Path::new(""))),
            _ => root.to_owned(),
        };
        // A file at a path whose directory is not on disk yet (an unsaved
        // buffer) is judged from the root.
        let dir = if dir.is_dir() { dir } else { root.to_owned() };
        let policy = program.policy(self.sandbox);
        let profile = policy.profile(root, root).caching();
        let ran = Job {
            command,
            dir: &dir,
            stdin,
            environment: self.environment,
            timeout: program.timeout(Point::Check),
            policy: &policy,
            profile: &profile,
        }
        .run()
        .map_err(incomplete)?;
        let success = program.success(Point::Check);
        let output = program.output(Point::Check);
        // A `status` program fails by its code, which is its finding.
        let code = match (output, ran.code) {
            (Output::Status, Some(code)) => code,
            _ => ran.exit(&success).map_err(incomplete)?,
        };
        if ran.truncated {
            return Err(incomplete(
                "printed more than the output cap, or a read of it failed, so its findings are not all here".to_owned(),
            ));
        }
        Ok(Printed {
            code,
            stderr: String::from_utf8_lossy(&ran.stderr).into_owned(),
            stdout: String::from_utf8(ran.stdout)
                .map_err(|_| incomplete("printed output that is not UTF-8".to_owned()))?,
        })
    }
}

struct Invocation<'a> {
    program: &'a Program,
    /// What the rule says when a line only names a file.
    title: &'a str,
    meta: &'a CheckerManifest,
    ctx: &'a Context<'a>,
    environment: Environment,
    /// The `KEY=value` pairs of the item of the matrix this run is for, or
    /// nothing.
    label: String,
    /// The item itself as JSON, or nothing: two items can have one label.
    values: String,
    /// Where the program runs: the project, or its copy with overlays.
    root: PathBuf,
}

impl Invocation<'_> {
    /// `result` with an error saying which item of the matrix it was for.
    fn in_item<T>(&self, result: Result<T, PluginError>) -> Result<T, PluginError> {
        match result {
            Err(PluginError::Incomplete(why)) if !self.label.is_empty() => {
                Err(PluginError::Incomplete(format!("{}: {why}", self.label)))
            }
            other => other,
        }
    }

    /// One invocation for one file.
    fn one(&self, file: &Path, text: Option<&str>) -> Result<Vec<Diagnostic>, PluginError> {
        let command = self.arguments(std::slice::from_ref(&file.to_path_buf()))?;
        let stdin = match self.program.stdin {
            Stdin::None => Vec::new(),
            Stdin::File => text.unwrap_or_default().as_bytes().to_vec(),
        };
        let printed = self.invoke(&command, &stdin, Some(file))?;
        self.collect(&printed, Some(file))
    }

    /// Invocations over every file the program is run for, as many files per
    /// run as the argument list allows.
    fn all(&self, files: Vec<PathBuf>) -> Result<Vec<Diagnostic>, PluginError> {
        let mut found = Vec::new();
        for group in self.grouped(files)? {
            for chunk in chunks(&self.program.command, &group) {
                let command = self.arguments(chunk)?;
                let printed = self.invoke(&command, &[], None)?;
                found.extend(self.collect(&printed, None)?);
            }
        }
        Ok(found)
    }

    /// `files` in the runs the command asks for: one group when it names no
    /// attribute of a file, else one group per combination of the attributes it names,
    /// since a run has one value of each.
    fn grouped(&self, files: Vec<PathBuf>) -> Result<Vec<Vec<PathBuf>>, PluginError> {
        let natives = self.natives();
        if natives.is_empty() {
            return Ok(vec![files]);
        }
        let mut groups: BTreeMap<Vec<String>, Vec<PathBuf>> = BTreeMap::new();
        for file in files {
            let values = natives
                .iter()
                .map(|native| self.native(&file, native))
                .collect::<Result<Vec<_>, _>>()?;
            groups.entry(values).or_default().push(file);
        }
        Ok(groups.into_values().collect())
    }

    /// The attributes of a file the command names, as `{{ request.file.<attribute> }}`.
    fn natives(&self) -> Vec<&str> {
        let mut natives: Vec<&str> = self
            .program
            .command
            .iter()
            .chain(&self.program.batch)
            .filter_map(|arg| file_attribute(arg))
            .collect();
        natives.sort_unstable();
        natives.dedup();
        natives
    }

    /// What the provider says of `file` under `attribute`; a file it says nothing
    /// of is an error, not a run without a value.
    fn native(&self, file: &Path, native: &str) -> Result<String, PluginError> {
        self.ctx
            .model
            .file(file)
            .and_then(|f| f.attribute_text(native))
            .ok_or_else(|| {
                PluginError::Incomplete(format!(
                    "`{}` has no `{native}` attribute: the provider of its language states none",
                    file.display()
                ))
            })
    }

    /// The command line: `{{ request.file.path }}`, `{{ request.files }}`, `{{ request.file.<attribute> }}` (the value the
    /// files of the run share) and `{{ request.rule.id }}` fill whole arguments.
    fn arguments(&self, files: &[PathBuf]) -> Result<Vec<String>, PluginError> {
        self.arguments_of(&self.program.command, files)
    }

    /// `command` with its placeholders filled for `files`.
    fn arguments_of(
        &self,
        command: &[String],
        files: &[PathBuf],
    ) -> Result<Vec<String>, PluginError> {
        let natives: BTreeMap<&str, String> = match files.first() {
            Some(first) => self
                .natives()
                .into_iter()
                .map(|native| Ok((native, self.native(first, native)?)))
                .collect::<Result<_, PluginError>>()?,
            None => BTreeMap::new(),
        };
        expand(command, &self.root, |arg| match arg {
            // Under `cwd: file` the file is named from its own directory.
            FILE if self.program.cwd == Cwd::File => Some(
                files
                    .iter()
                    .filter_map(|f| f.file_name())
                    .map(|name| name.to_string_lossy().into_owned())
                    .collect(),
            ),
            FILE | FILES => Some(files.iter().map(|f| slashed(f)).collect()),
            RULE => Some(vec![self.meta.id.clone()]),
            _ => file_attribute(arg)
                .and_then(|native| natives.get(native))
                .map(|value| vec![value.clone()]),
        })
        .map_err(PluginError::Incomplete)
    }

    /// Runs the command and reads what it printed as the program says.
    fn invoke(
        &self,
        command: &[String],
        stdin: &[u8],
        file: Option<&Path>,
    ) -> Result<Printed, PluginError> {
        self.launch().run(command, stdin, file)
    }

    /// What starting the program takes, which threads may share.
    fn launch(&self) -> Launch<'_> {
        Launch {
            program: self.program,
            root: &self.root,
            sandbox: &self.ctx.workspace.sandbox,
            environment: &self.environment,
        }
    }

    /// What the program printed, read as its `output` says.
    fn collect(
        &self,
        printed: &Printed,
        file: Option<&Path>,
    ) -> Result<Vec<Diagnostic>, PluginError> {
        let program = &self.program;
        match program.output(Point::Check) {
            Output::Lines => {
                let lines = self.read_lines(printed, file)?;
                Ok(self.findings(&lines, file))
            }
            Output::Status => self.failure(printed, file),
            _ => {
                let read = sarif::Reading {
                    ctx: self.ctx,
                    root: &self.root,
                    meta: self.meta,
                    sarif: program.sarif.as_ref(),
                    found: printed.code != 0,
                };
                read.diagnostics(&printed.stdout).map_err(|e| {
                    PluginError::Incomplete(format!(
                        "`{}` {e}: {}",
                        program.shown(),
                        head(&printed.stderr)
                    ))
                })
            }
        }
    }

    /// The lines of what the program printed that are its findings: under
    /// `stream: stderr` the ones that place themselves in a file; none, with
    /// a code other than `0`, is an error.
    fn read_lines(
        &self,
        printed: &Printed,
        file: Option<&Path>,
    ) -> Result<Vec<String>, PluginError> {
        let stream = self.program.stream.unwrap_or_default();
        let mut lines = printed.lines(stream);
        if stream == Stream::Stderr {
            lines.retain(|line| self.places(line, file));
        }
        if lines.is_empty() && printed.code != 0 {
            let what = match stream {
                Stream::Stderr => format!(
                    "printed no finding on stderr: {}",
                    tail(printed.stderr.trim())
                ),
                Stream::Stdout => format!("reported nothing: {}", head(&printed.stderr)),
            };
            return Err(PluginError::Incomplete(format!(
                "`{}` exited {} and {what}",
                self.program.shown(),
                printed.code,
            )));
        }
        Ok(lines)
    }

    /// The one finding of a `status` program whose code is not a success. Its
    /// identity is the program and its matrix item, never what it printed. That is its evidence
    /// (without a `stream`, both streams) and the end of it its message. A
    /// program with a `stream` that printed nothing there did not run as it
    /// should.
    fn failure(
        &self,
        printed: &Printed,
        file: Option<&Path>,
    ) -> Result<Vec<Diagnostic>, PluginError> {
        if self.program.success(Point::Check).contains(&printed.code) {
            return Ok(Vec::new());
        }
        let shown = self.program.shown();
        let [out, err] = [&printed.stdout, &printed.stderr].map(|s| self.relative(s.trim()));
        let (said, all) = match self.program.stream {
            Some(Stream::Stdout) => (&out, out.clone()),
            Some(Stream::Stderr) => (&err, err.clone()),
            None => {
                let both = [err.as_str(), out.as_str()];
                let both: Vec<_> = both.into_iter().filter(|s| !s.is_empty()).collect();
                (if err.is_empty() { &out } else { &err }, both.join("\n"))
            }
        };
        if said.is_empty() && self.program.stream.is_some() {
            return Err(PluginError::Incomplete(format!(
                "`{shown}` exited {} and printed no finding: {}",
                printed.code,
                tail(printed.stderr.trim())
            )));
        }
        let tail = tail(said);
        let message = format!(
            "`{shown}` exited {}{}{tail}",
            printed.code,
            if tail.is_empty() { "" } else { ": " },
        );
        let mut found = self.finding(
            (&message, &format!("`{shown}`{}", self.values)),
            file.map_or_else(|| PathBuf::from("."), Path::to_owned),
            (1, 1),
        );
        found.evidence = json!({ "output": all });
        Ok(vec![found])
    }

    /// `said` with the files under the project, or its copy, named from the
    /// root, as paths and as `file:` URLs, so that it is the same wherever
    /// the project is.
    fn relative(&self, said: &str) -> String {
        let mut forms: Vec<String> = self
            .roots()
            .flat_map(|root| {
                let url = Url::from_directory_path(&root).map(String::from).ok();
                let url = url.map(|url| url.trim_end_matches('/').to_owned());
                let path = root.display().to_string();
                [url, Some(format!("file://{path}")), Some(path)]
            })
            .flatten()
            .collect();
        // The longest first: one name of a root may end with another.
        forms.sort_by_key(|form| std::cmp::Reverse(form.len()));
        forms
            .iter()
            .fold(said.to_owned(), |said, form| from_root(&said, form))
    }

    /// The directories that are the project's root: where the program runs and
    /// the project, by the name each is given and by the one the file system
    /// resolves it to.
    fn roots(&self) -> impl Iterator<Item = PathBuf> {
        [&self.root, &self.ctx.workspace.root]
            .into_iter()
            .flat_map(|root| [Some(root.clone()), root.canonicalize().ok()])
            .flatten()
    }

    /// Whether `line` places itself in a file of the project: by a leading
    /// `path:line[:col]:`, or as only the path of one.
    fn places(&self, line: &str, file: Option<&Path>) -> bool {
        let from = self.relative_to(file);
        self.located(line, from).is_some() || self.named(line, file, from).is_some()
    }

    /// The directory a relative path the program prints is relative to, when
    /// it is not the root: under `cwd: file`, the file's.
    fn relative_to<'f>(&self, file: Option<&'f Path>) -> Option<&'f Path> {
        file.filter(|_| self.program.cwd == Cwd::File)
            .and_then(Path::parent)
    }

    /// One finding per line: a leading `path:line[:col]: ` of a file of the
    /// project places it; a line that is only the path of a file of the
    /// project places it at line 1 of that file, with the title of the
    /// rule as its message; any other line attaches to the file the
    /// command was run for, or to the project.
    fn findings(&self, lines: &[String], file: Option<&Path>) -> Vec<Diagnostic> {
        let mut named = BTreeSet::new();
        // Under `cwd: file` a relative path is the file's directory's.
        let from = self.relative_to(file);
        lines
            .iter()
            .filter_map(|line| {
                let (path, position, message) = match self.located(line, from) {
                    Some(placed) => placed,
                    None => match self.named(line, file, from) {
                        // A file is named once, though a tool that follows
                        // `mod` declarations (rustfmt) lists it once for each
                        // way it reached it.
                        Some((path, ..)) if !named.insert(path.clone()) => return None,
                        Some(placed) => placed,
                        None => (
                            file.map_or_else(|| PathBuf::from("."), Path::to_owned),
                            (1, 1),
                            line.trim(),
                        ),
                    },
                };
                Some(self.finding((message, message), path, position))
            })
            .collect()
    }

    /// A finding that says `message` of `path`, told from others by
    /// `identity`.
    fn finding(
        &self,
        (message, identity): (&str, &str),
        path: PathBuf,
        (line, col): (u32, u32),
    ) -> Diagnostic {
        let at = Position { line, col };
        let labelled = |text: &str| {
            if self.label.is_empty() {
                text.to_owned()
            } else {
                format!("{}: {text}", self.label)
            }
        };
        // Where the line is does not identify the finding: moving code must
        // not make it a new one. The engine tells repeats of the same text
        // apart.
        let fingerprint = self
            .meta
            .fingerprint(&slashed(&path), &squash(&labelled(identity)));
        Diagnostic::new(
            &self.meta.id,
            self.meta.severity,
            labelled(message),
            &path,
            Span { start: at, end: at },
            fingerprint,
        )
    }

    fn located<'l>(
        &self,
        line: &'l str,
        from: Option<&Path>,
    ) -> Option<(PathBuf, (u32, u32), &'l str)> {
        let (path, rest) = line.split_once(':')?;
        let (number, rest) = rest.split_once(':')?;
        let row: u32 = number.trim().parse().ok().filter(|n| *n > 0)?;
        let (col, message) = match rest.split_once(':') {
            Some((col, message)) => match col.trim().parse::<u32>() {
                Ok(col) if col > 0 => (col, message),
                _ => (1, rest),
            },
            None => (1, rest),
        };
        let path = self.project_path(path, from)?;
        Some((path, (row, col), message.trim()))
    }

    /// A line that is only the path of a file of the project, as `gofmt -l`,
    /// `rustfmt -l` and `prettier --list-different` print.
    fn named(
        &self,
        line: &str,
        file: Option<&Path>,
        from: Option<&Path>,
    ) -> Option<(PathBuf, (u32, u32), &str)> {
        if line.trim() == "<stdin>" {
            return Some((file?.to_owned(), (1, 1), self.title));
        }
        let path = self.project_path(line.trim(), from)?;
        Some((path, (1, 1), self.title))
    }

    /// `path` as a file of the project: relative to the root, or absolute
    /// inside it, by the name the root is given or by the one the file system
    /// resolves it to (rustfmt prints the latter for the files of a `mod`).
    fn project_path(&self, path: &str, from: Option<&Path>) -> Option<PathBuf> {
        let joined = from
            .filter(|_| Path::new(path).is_relative())
            .map(|dir| dir.join(path));
        let candidate = joined.as_deref().unwrap_or(Path::new(path));
        let relative = self
            .roots()
            .find_map(|root| candidate.strip_prefix(root).ok().map(Path::to_owned))
            .unwrap_or_else(|| candidate.to_owned())
            .components()
            .fold(PathBuf::new(), |mut kept, part| {
                match part {
                    std::path::Component::CurDir => {}
                    std::path::Component::ParentDir if kept.pop() => {}
                    other => kept.push(other),
                }
                kept
            });
        known(self.ctx.model, &relative).then_some(relative)
    }
}

/// `said` with each mention of the directory `root` taken away from what is
/// below it, and `.` for a mention of the directory itself. A longer path
/// that only holds or starts with `root` (`root.log`) stands; a full stop
/// after it ends a sentence.
fn from_root(said: &str, root: &str) -> String {
    let name = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
    let mut out = String::new();
    let mut kept = 0;
    for (at, _) in said.match_indices(root) {
        let after = &said[at + root.len()..];
        let goes_on = after.strip_prefix('.').unwrap_or(after).starts_with(name);
        if said[..at].ends_with(|c| name(c) || c == '/' || c == '.') || goes_on {
            continue;
        }
        out.push_str(&said[kept..at]);
        kept = at + root.len();
        if after.starts_with('/') {
            kept += 1;
        } else {
            out.push('.');
        }
    }
    out + &said[kept..]
}

/// The last `SHOWN` characters of what a program said.
fn tail(said: &str) -> String {
    let skipped = said.chars().count().saturating_sub(SHOWN);
    said.chars().skip(skipped).collect()
}

/// The start of what a program said.
fn head(said: &str) -> String {
    said.trim().chars().take(SHOWN).collect()
}

fn known(project: &dyn CodeModel, path: &Path) -> bool {
    project.file(path).is_some()
}

/// Splits `files` into runs whose arguments fit the budget.
fn chunks<'f>(command: &[String], files: &'f [PathBuf]) -> Vec<&'f [PathBuf]> {
    let fixed: usize = command.iter().map(|a| a.len() + 1).sum();
    let mut out = Vec::new();
    let mut start = 0;
    let mut used = fixed;
    for (at, file) in files.iter().enumerate() {
        let size = file.as_os_str().len() + 1;
        if at > start && used + size > ARGUMENT_BUDGET {
            out.push(&files[start..at]);
            start = at;
            used = fixed;
        }
        used += size;
    }
    if start < files.len() {
        out.push(&files[start..]);
    }
    out
}
