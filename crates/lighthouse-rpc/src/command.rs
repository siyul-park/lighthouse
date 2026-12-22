//! A model that is any program, declared as a `command` provider. With
//! `protocol = "typesafe"` it reads TypeSafe's System One request on stdin and
//! prints the response (classification); without a protocol it serves `agent`:
//! it reads the prompt as text on stdin and changes the files of the directory
//! it is run in. The program runs under the process contract of every
//! program.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use lighthouse_plugin::{
    Answer, Capabilities, EditRequest, Edited, Error, Model, ModelClient, SystemOneRequest,
    SystemOneResponse,
};
use lighthouse_process::{Environment, Home, Job, Lines, Policy, Profile, Ran, referenced};
use lighthouse_protocol::{canonical, hash, prompt::json_in};
use lighthouse_spec::{CommandProtocol, Env, ModelProvider, Point, Program};
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::events::{Events, NOTES_BYTES, Reading, Scrubber, tail};

/// A program run as a model.
pub struct CommandModel {
    manifest: Model,
    model: String,
    protocol: CommandProtocol,
    /// The program, with `{model}` filled in.
    program: Program,
    pointer: Option<String>,
    /// How the agent's stdout becomes events, when the provider says.
    events: Option<Result<Arc<Events>, String>>,
    dir: PathBuf,
    /// How the program runs: the project's `[sandbox]` with the lists of the
    /// provider's own added.
    policy: Policy,
    /// The user's variables that `${NAME}` in the program's `env` expands.
    lookup: Lookup,
}

impl CommandModel {
    /// The model `model` of a `command` provider, named `name` (the whole
    /// reference), run from `dir` in the sandbox the project's `sandbox`
    /// says, with the user's variables as `lookup` gives them; `None` for a
    /// provider of another kind.
    pub fn new(
        cel: &Env,
        dir: &Path,
        name: &str,
        model: &str,
        provider: &ModelProvider,
        sandbox: &Policy,
        lookup: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Option<Self> {
        let ModelProvider::Command {
            protocol,
            program,
            pointer,
            events,
            cost,
        } = provider
        else {
            return None;
        };
        Some(Self {
            model: model.to_owned(),
            manifest: Model {
                id: name.to_owned(),
                object: "model".to_owned(),
                created: 0,
                owned_by: name.to_owned(),
                capabilities: match protocol {
                    CommandProtocol::TypeSafe => Capabilities::classifier(false),
                    CommandProtocol::PlainText => Capabilities::default(),
                },
                version: hash::short(
                    &canonical(&json!({
                        "protocol": format!("{protocol:?}"),
                        "program": program,
                        "model": model,
                        "pointer": pointer,
                        "secrets": secrets(program, &lookup),
                        "binary": program_hash(dir, &program.command),
                    })),
                    6,
                ),
                deterministic: false,
                abstains: true,
                cost: *cost,
            },
            protocol: *protocol,
            program: Program {
                command: program
                    .command
                    .iter()
                    .map(|a| a.replace("{model}", model))
                    .collect(),
                ..Program::clone(program)
            },
            pointer: pointer.clone(),
            events: events
                .as_deref()
                .map(|spec| Events::new(cel, spec).map(Arc::new)),
            dir: dir.to_owned(),
            policy: program.policy(sandbox),
            lookup: Arc::new(lookup),
        })
    }

    /// Runs the program in `dir` for at most `limit` over `input` and returns
    /// what it printed. Sandboxed, it keeps its own state in a home directory
    /// of the run, and changes the files of `dir` only when it `edits`.
    /// Returns what it printed, and the environment it ran in, which can tell
    /// a value of a secret from the text around it. When `lines` gives a
    /// receiver for the environment, stdout goes to it a line at a time as it
    /// is printed, and is not kept.
    fn run(
        &self,
        dir: &Path,
        input: &[u8],
        edits: bool,
        lines: impl FnOnce(&Environment) -> Option<Lines>,
    ) -> Result<(Ran, Environment), Error> {
        let failed = |reason: String| Error::model(&self.manifest.id, reason);
        let (_home, environment, mut profile) = confine(
            &self.policy,
            &self.program.env,
            &*self.lookup,
            (&self.dir, dir),
        )
        .map_err(failed)?;
        if edits {
            profile.writes.push(dir.to_owned());
        }
        let job = Job {
            command: &self.program.command,
            dir,
            stdin: input,
            environment: &environment,
            timeout: self.program.timeout(self.point()),
            policy: &self.policy,
            profile: &profile,
        };
        let ran = match lines(&environment) {
            Some(lines) => job.run_lines(lines),
            None => job.run(),
        }
        .map_err(failed)?;
        ran.exit(&self.program.success(self.point()))
            .map_err(failed)?;
        Ok((ran, environment))
    }

    /// Where the program is bound: an agent when it edits.
    fn point(&self) -> Point {
        match self.protocol {
            CommandProtocol::PlainText => Point::Agent,
            CommandProtocol::TypeSafe => Point::Provider,
        }
    }
}

impl ModelClient for CommandModel {
    fn manifest(&self) -> &Model {
        &self.manifest
    }

    /// Output that does not fit the shape of an answer is a provider error.
    fn classify(&self, params: &SystemOneRequest) -> Result<SystemOneResponse, Error> {
        let failed = |reason: String| Error::model(&self.manifest.id, reason);
        if self.protocol != CommandProtocol::TypeSafe {
            return Err(failed("it does not classify".to_owned()));
        }
        let mut asked = params.clone();
        asked.model.clone_from(&self.model);
        let input = serde_json::to_vec(&asked).map_err(|e| failed(e.to_string()))?;
        let (ran, _) = self.run(&self.dir, &input, false, |_| None)?;
        let printed = printed_answer(&ran.stdout, self.pointer.as_deref())
            .ok_or_else(|| failed("its output is not a JSON answer".to_owned()))?;
        let answers = printed
            .get("answers")
            .map(|answers| {
                answers
                    .as_object()
                    .ok_or_else(|| failed("its `answers` is not an object".to_owned()))
            })
            .transpose()?;
        if answers.is_none() && printed.get("noul").is_none() {
            return Err(failed(
                "its output has no `answers` map or `noul` value".to_owned(),
            ));
        }
        let answers = params
            .questions
            .keys()
            .map(|id| {
                let value = match answers {
                    Some(answers) => answers.get(id),
                    None => Some(&printed),
                };
                let Some(value) = value else {
                    return Ok(None);
                };
                if value
                    .get("type")
                    .is_some_and(|kind| kind.as_str() != Some("noul"))
                {
                    return Err(failed(format!("its answer for `{id}` has an unknown type")));
                }
                let noul = value
                    .get("noul")
                    .and_then(Value::as_f64)
                    .filter(|p| (0.0..=1.0).contains(p))
                    .ok_or_else(|| failed(format!("its output has no valid `noul` for `{id}`")))?;
                Ok(Some((
                    id.clone(),
                    Answer {
                        kind: "noul".to_owned(),
                        noul,
                    },
                )))
            })
            .collect::<Result<Vec<_>, Error>>()?
            .into_iter()
            .flatten()
            .collect();
        Ok(SystemOneResponse {
            model: self.manifest.id.clone(),
            answers,
            usage: Value::Null,
        })
    }

    /// The program run in the directory of the request with the prompt on
    /// stdin. What it printed is kept for the notes, cut to a few kilobytes,
    /// unless the provider maps it to events: then it is a stream of data,
    /// not speech, which is read a line at a time as it is printed, and the
    /// events are what is kept of it, with what the mapping takes for the
    /// agent's words.
    fn edit(&self, request: &EditRequest<'_>) -> Result<Edited, Error> {
        if self.protocol != CommandProtocol::PlainText {
            return Err(Error::model(&self.manifest.id, "it does not edit"));
        }
        let prompt = request.prompt.as_bytes();
        match &self.events {
            Some(Ok(events)) => {
                let mut reading: Option<Reading> = None;
                let (ran, _) = self.run(request.dir, prompt, true, |environment| {
                    let environment = environment.clone();
                    let scrub: Scrubber = Arc::new(move |text| environment.scrub(text));
                    let started = Reading::new(events, request.dir, scrub);
                    let lines = started.lines();
                    reading = Some(started);
                    Some(lines)
                })?;
                let mapped = reading
                    .map(|r| r.finish(ran.truncated))
                    .ok_or_else(|| Error::model(&self.manifest.id, "its output was not read"))?;
                Ok(Edited {
                    said: mapped.said,
                    events: mapped.events,
                    incomplete: mapped.incomplete,
                })
            }
            Some(Err(reason)) => Err(Error::model(&self.manifest.id, reason)),
            None => {
                let (ran, environment) = self.run(request.dir, prompt, true, |_| None)?;
                let printed = environment.scrub(String::from_utf8_lossy(&ran.stdout).trim());
                Ok(Edited {
                    said: tail(&printed, NOTES_BYTES).to_owned(),
                    ..Edited::default()
                })
            }
        }
    }
}

/// Where the variables of the user are read: by name.
type Lookup = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// What a run in `dir` of a model's program, of the project at `root`, is
/// held to under `policy`: a home of its own when sandboxed, which lasts as
/// long as the first value, the environment with the program's `env` over the
/// plugins', and the places it may read and write.
pub(crate) fn confine(
    policy: &Policy,
    env: &BTreeMap<String, String>,
    lookup: impl Fn(&str) -> Option<String>,
    (root, dir): (&Path, &Path),
) -> Result<(Option<TempDir>, Environment, Profile), String> {
    let home = policy
        .enabled
        .then(tempfile::tempdir)
        .transpose()
        .map_err(|e| e.to_string())?;
    let environment = Environment::new(
        &policy.plugin_env,
        env,
        Vec::new(),
        home.as_ref().map_or(Home::User, |h| Home::Own(h.path())),
        lookup,
    )?;
    let mut profile = policy.profile(root, dir);
    profile
        .writes
        .extend(home.iter().map(|h| h.path().to_owned()));
    Ok((home, environment, profile))
}

/// The content hash of the program a command runs from `root`, so that a
/// changed program is a changed model; empty when it is no file there (a
/// program found on the `PATH`).
fn program_hash(root: &Path, argv: &[String]) -> String {
    let Some(program) = argv.first() else {
        return String::new();
    };
    let file = root.join(program);
    // Reading anything else, such as a pipe, may never return.
    if !file.is_file() {
        return String::new();
    }
    std::fs::read(file).map(hash::sha256).unwrap_or_default()
}

/// The variables a program's `env` expands, with a hash of the value of each:
/// what the model's version holds of a secret, never the value.
fn secrets(program: &Program, lookup: &impl Fn(&str) -> Option<String>) -> Value {
    referenced(&program.env)
        .into_iter()
        .map(|name| {
            let hashed = lookup(&name).map(hash::sha256).unwrap_or_default();
            (name, Value::from(hashed))
        })
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// The answer in what a program printed: JSON, at the pointer if there is
/// one, and text holding JSON when the pointer leads to a string.
fn printed_answer(stdout: &[u8], pointer: Option<&str>) -> Option<Value> {
    let printed = serde_json::from_slice::<Value>(stdout).ok()?;
    let inner = match pointer {
        Some(pointer) => printed.pointer(pointer).cloned()?,
        None => printed,
    };
    match inner {
        Value::String(text) => json_in(&text),
        other => Some(other),
    }
}
