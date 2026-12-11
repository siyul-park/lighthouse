//! The program: how Lighthouse runs any external tool, whatever it is run
//! for. One shape is read at every binding point (a decision's `check` and
//! `fix` of type `command`, the programs of `[fix] verify`, and the `command`
//! of a model provider), and what its `output` says it prints decides what
//! the result is. The contract the program runs under is in
//! [`lighthouse_process`]; the binding point decides which placeholders it
//! accepts and which outputs it may have.

use std::{collections::BTreeMap, fmt, time::Duration as Limit};

use lighthouse_model::Duration;
use lighthouse_process::{Policy, check_host, check_write, variables};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de::Error as _};
use serde_json::Value;

use crate::{OptionType, OptionsSchema, Subject};

/// How long a program may run when it names no `timeout`.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);
/// How long an agent and a verification command may run when they name none.
pub const LONG_TIMEOUT: Duration = Duration::from_secs(600);

/// The levels SARIF defines for a result.
const LEVELS: [&str; 4] = ["error", "warning", "note", "none"];
/// The placeholders of a command line that fill from the request.
pub mod request {
    /// The files of a run (`request.files`): as many per run as the argument list
    /// allows.
    pub const FILES: &str = "{{ request.files }}";
    /// The one file of a run (`request.file.path`).
    pub const FILE: &str = "{{ request.file.path }}";
    /// The id of the decision the program serves (`request.decision.id`).
    pub const DECISION: &str = "{{ request.decision.id }}";
    /// The line of the finding a fix is for (`request.finding.line`).
    pub const LINE: &str = "{{ request.finding.line }}";
    /// The symbol of the finding a fix is for (`request.finding.symbol`).
    pub const SYMBOL: &str = "{{ request.finding.symbol }}";
}

use request::{DECISION, FILE, FILES, LINE, SYMBOL};
/// The model a provider command or an agent runs for; not a request path.
const MODEL: &str = "{model}";
/// What opens and closes the fact of a file, `{{ request.file.<fact> }}`.
const FACT: (&str, &str) = ("{{ request.file.", " }}");
/// Every placeholder a command line may have at some binding point.
const PLACEHOLDERS: [&str; 6] = [FILES, FILE, DECISION, LINE, SYMBOL, MODEL];
/// The one-word placeholders the request paths replaced, with their spellings.
const RENAMED: [(&str, &str); 5] = [
    ("file", FILE),
    ("files", FILES),
    ("line", LINE),
    ("symbol", SYMBOL),
    ("decision", DECISION),
];
/// Names that were placeholders once, so that the refusal can say they are gone.
const RETIRED: [&str; 3] = ["rule", "path", "root"];

/// The keys a program table may have, for the loaders that read it beside
/// others.
pub(crate) const FIELDS: [&str; 14] = [
    "command",
    "batch",
    "env",
    "matrix",
    "timeout",
    "stdin",
    "cwd",
    "output",
    "stream",
    "success",
    "independent",
    "follows",
    "sarif",
    "sandbox",
];

/// The places a program is bound at, which decide the placeholders it accepts
/// and the outputs it may have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Point {
    /// A decision's `check`: findings, per file, per batch or once.
    Check,
    /// A decision's `fix`: changes, per finding.
    Fix,
    /// `[fix] verify`: findings, once per fix run.
    Verify,
    /// The `command` of a model provider that answers (`protocol`).
    Provider,
    /// The `command` of a model provider that changes files, an agent: no
    /// `protocol`.
    Agent,
}

/// How many files a run of a program is given, which its placeholders say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Batching {
    /// `{{ request.files }}`: as many files per run as the argument list allows.
    Files,
    /// `{{ request.file.path }}`: one run per file.
    File,
    /// Neither: one run over the project.
    Once,
}

/// The programs a decision binds at one point: its own, and the ones of the
/// languages that give their own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Programs {
    own: Program,
    languages: BTreeMap<String, Program>,
}

impl Programs {
    pub(crate) fn new(own: &Program, languages: BTreeMap<String, Program>) -> Self {
        Self {
            own: own.clone(),
            languages,
        }
    }

    /// The program for the files of `language`: the one the language gives,
    /// else the decision's own; `None` where neither has a command.
    pub fn of(&self, language: &str) -> Option<&Program> {
        self.languages
            .get(language)
            .or_else(|| (!self.own.command.is_empty()).then_some(&self.own))
    }

    /// Whether `language` gives a program of its own.
    pub fn is_language(&self, language: &str) -> bool {
        self.languages.contains_key(language)
    }

    /// The decision's own program, which has no command when every language
    /// gives its own.
    pub fn own(&self) -> &Program {
        &self.own
    }

    /// Every program, the decision's own first when it has a command.
    pub fn all(&self) -> impl Iterator<Item = &Program> {
        (!self.own.command.is_empty())
            .then_some(&self.own)
            .into_iter()
            .chain(self.languages.values())
    }
}

/// A program as the files write it. Where a program is a table of its own
/// (a `check` or a `fix`), its fields stand beside the others.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "program")]
pub struct Program {
    /// The program and its arguments, run without a shell. `{{ request.file.path }}`,
    /// `{{ request.files }}`, `{{ request.finding.line }}`, `{{ request.finding.symbol }}`, `{{ request.decision.id }}` and `{model}` fill whole
    /// arguments where the binding point accepts them; they say how many
    /// files a run is given. A decision's `check` and `fix` may leave it out
    /// when each language it covers gives its own program under
    /// `languages.<id>`.
    #[serde(default)]
    pub command: Vec<String>,
    /// The command that tells many files at once, for a check whose `command`
    /// takes the text of one file on stdin (`stdin: file`): a run over `{{ request.files }}`
    /// that names the files it finds something in. A bundled check uses it
    /// for the files of a run that have no stored findings, and `command` for
    /// the one file an edit changed. Only bundled, and only with `independent`
    /// findings. What it names outside the files it was given is left out, and a
    /// file it names is run alone with `command`: only the files it does not
    /// name are answered from it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub batch: Vec<String>,
    /// Variables the program is given besides the one allowlist. A value may
    /// hold `${NAME}`, the user's variable `NAME`, which is never written
    /// into a command line, a note, a log or a cache key; a variable that is
    /// not set fails the run, naming it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// The name of an option of the decision, a list of objects that map
    /// variable names to strings, as `strategy.matrix.include` of GitHub
    /// Actions does. The program runs once for each item, with the item added
    /// to its `env` (a name `env` has is refused), and each finding's message
    /// starts with the item's `KEY=value` pairs. An empty list runs nothing,
    /// and finds nothing. Only for a check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matrix: Option<String>,
    /// How long it may run, such as `30s` or `2m`. Default: `2m`; `10m` for
    /// an agent and for a `[fix] verify` program.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout: Option<Duration>,
    /// What it reads on stdin: nothing, or the text of `{{ request.file.path }}`.
    #[serde(default, skip_serializing_if = "Stdin::is_none")]
    pub stdin: Stdin,
    /// Where it runs: the project's root, or the directory of `{{ request.file.path }}`, which
    /// a tool that looks for its configuration from where it runs needs
    /// (`rustfmt` on stdin). `file` needs `stdin: file` or `{{ request.file.path }}` in `command`,
    /// or a check of a decision whose scope subject is `file`: a run has one
    /// file. `{{ request.file.path }}` is then the file's name from that directory, and a
    /// relative path the program prints is relative to it. A directory not on
    /// disk runs at the root.
    #[serde(default, skip_serializing_if = "Cwd::is_root")]
    pub cwd: Cwd,
    /// What it prints, which decides the result. Default: `lines` for a
    /// check, `files` for a fix, `status` for a `[fix] verify` program.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<Output>,
    /// Which stream holds the program's findings: `stdout`, or `stderr`, where
    /// `go vet` and `gcassert` print theirs. Only with `output: lines` at a
    /// check. Under `stderr`, a line that places itself in a file of the
    /// project is a finding and any other line is the program's chatter.
    #[serde(default, skip_serializing_if = "Stream::is_stdout")]
    pub stream: Stream,
    /// The exit codes that mean the program ran; any other code, a signal or
    /// a timeout is an error. Default: `[0, 1]` for `lines` and `sarif`
    /// (linters exit 1 with findings), `[0]` otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub success: Option<Vec<i32>>,
    /// What the program finds in a file depends on that file and the
    /// program's configuration alone, as `gofmt -l` and `markdownlint-cli2`
    /// do; not so for a program that follows what a file names, as `rustfmt`
    /// follows `mod` and `lychee` follows links. A run over several files
    /// (`{{ request.files }}`) then finds in each what a run over it alone finds, which
    /// lets a check run one program for the files of a batch and tell each
    /// file its findings. A bundled check that is `independent` keeps the
    /// findings of a file for as long as the file, the program and its
    /// configuration are as they were.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub independent: bool,
    /// The program reads what a file names besides the file (the file a link
    /// points to, the modules a `mod` declares), as `lychee` does. A bundled
    /// check keeps the findings of a file while the project's files, the text
    /// of its files of the same language, the program and its configuration
    /// are as they were. A check that is neither `independent` nor `follows`
    /// is run every time, unless it is bundled with Lighthouse.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub follows: bool,
    /// How a SARIF log is read; only with `output: sarif`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sarif: Option<Sarif>,
    /// What it may reach besides the project's `[sandbox]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<Sandbox>,
}

impl Program {
    /// A program that is only a command line.
    pub fn of(command: Vec<String>) -> Self {
        Self {
            command,
            batch: Vec::new(),
            env: BTreeMap::new(),
            matrix: None,
            timeout: None,
            stdin: Stdin::None,
            cwd: Cwd::Root,
            output: None,
            stream: Stream::Stdout,
            success: None,
            independent: false,
            follows: false,
            sarif: None,
            sandbox: None,
        }
    }

    /// What it prints, at `point`.
    pub fn output(&self, point: Point) -> Output {
        self.output.unwrap_or(point.outputs().0)
    }

    /// The exit codes that mean it ran, at `point`.
    pub fn success(&self, point: Point) -> Vec<i32> {
        self.success
            .clone()
            .unwrap_or_else(|| match self.output(point) {
                Output::Lines | Output::Sarif => vec![0, 1],
                _ => vec![0],
            })
    }

    /// How long it may run, at `point`.
    pub fn timeout(&self, point: Point) -> Limit {
        let default = match point {
            Point::Verify | Point::Agent => LONG_TIMEOUT,
            Point::Check | Point::Fix | Point::Provider => DEFAULT_TIMEOUT,
        };
        self.timeout.unwrap_or(default).get()
    }

    /// How many files a run is given.
    pub fn batching(&self) -> Batching {
        let uses = |placeholder: &str| self.command.iter().any(|arg| arg == placeholder);
        if uses(FILES) {
            Batching::Files
        } else if uses(FILE) || self.stdin == Stdin::File {
            Batching::File
        } else {
            Batching::Once
        }
    }

    /// The command that runs over many files at once: `batch`, else `command`.
    pub fn together(&self) -> &[String] {
        match self.batch.is_empty() {
            true => &self.command,
            false => &self.batch,
        }
    }

    /// The command line, shown.
    pub fn shown(&self) -> String {
        self.command.join(" ")
    }

    /// The sandbox policy of the program: the project's with its own lists
    /// added.
    pub fn policy(&self, project: &Policy) -> Policy {
        match &self.sandbox {
            Some(own) => project.with(&own.network, &own.write),
            None => project.clone(),
        }
    }

    /// The first problem with the program bound at `point`, described, when
    /// a run has not the file of a decision's scope.
    pub fn problem(&self, point: Point) -> Option<String> {
        self.problem_for(point, false)
    }

    /// The first problem with the program bound at `point`, described, for a
    /// decision about `subject`: a check of a `file` decision is run for one
    /// file, which `cwd: file` needs. A fix has the file of its finding.
    pub fn problem_in(&self, point: Point, subject: Subject) -> Option<String> {
        self.problem_for(point, point == Point::Check && subject == Subject::File)
    }

    fn problem_for(&self, point: Point, file_scope: bool) -> Option<String> {
        let first = self.command.first().map(|p| p.trim());
        if first.is_none_or(str::is_empty) {
            return Some("`command` needs a program".to_owned());
        }
        if first.is_some_and(|p| placeholder(p).is_some() || file_fact(p).is_some()) {
            return Some("the program cannot be a placeholder".to_owned());
        }
        self.command
            .iter()
            .chain(&self.batch)
            .find_map(|arg| refused(arg, point))
            .or_else(|| self.batch_problem(point, file_scope))
            .or_else(|| self.fact_problem(point))
            .or_else(|| self.output_problem(point))
            .or_else(|| self.env_problem())
            .or_else(|| self.matrix_problem(point))
            .or_else(|| self.sandbox_problem())
    }

    /// `batch` is a check's, tells files from `{{ request.files }}`, and goes with a
    /// `command` that reads one file; `cwd: file` too, which a run of one file
    /// has: `stdin: file`, `{{ request.file.path }}`, or the check of a decision of scope `file`.
    fn batch_problem(&self, point: Point, file_scope: bool) -> Option<String> {
        if !self.batch.is_empty() {
            if point != Point::Check {
                return Some("`batch` is for a check".to_owned());
            }
            if self.stdin != Stdin::File {
                return Some(
                    "`batch` needs `stdin: file`: it tells many files what `command` tells one"
                        .to_owned(),
                );
            }
            if !self.independent {
                return Some("`batch` needs `independent`: its answer for a file is what `command` finds in that file alone".to_owned());
            }
            if !self.batch.iter().any(|arg| arg == FILES) {
                return Some(format!("`batch` needs `{FILES}`"));
            }
        }
        let one_file =
            file_scope || self.stdin == Stdin::File || self.command.iter().any(|arg| arg == FILE);
        (self.cwd == Cwd::File && !one_file).then(|| {
            format!(
                "`cwd: file` needs `stdin: file`, `{FILE}` or a decision of scope `file`: a run has one file"
            )
        })
    }

    /// A check reads a fact of a file for the files of a run, so the run must
    /// have them: `{{ request.file.path }}` or `{{ request.files }}` must be there too. A fix has the file
    /// of its finding.
    fn fact_problem(&self, point: Point) -> Option<String> {
        if point != Point::Check {
            return None;
        }
        let fact = self.command.iter().find(|arg| file_fact(arg).is_some())?;
        let has_files =
            self.stdin == Stdin::File || self.command.iter().any(|arg| arg == FILE || arg == FILES);
        (!has_files)
            .then(|| format!("`{fact}` needs `{FILE}`, `{FILES}` or `stdin: file` in the command"))
    }

    fn output_problem(&self, point: Point) -> Option<String> {
        let (_, allowed) = point.outputs();
        let output = self.output(point);
        if !allowed.contains(&output) {
            let names: Vec<&str> = allowed.iter().map(|o| o.as_str()).collect();
            return Some(format!(
                "a {point} has `output` {}, not `{}`",
                names.join(" or "),
                output.as_str()
            ));
        }
        if self.stdin == Stdin::File && self.batching() == Batching::Files {
            return Some(format!(
                "`stdin: file` needs one file: use `{FILE}`, not `{FILES}`"
            ));
        }
        if (self.independent || self.follows) && self.batching() == Batching::Once {
            return Some(format!(
                "`independent` and `follows` are for a program run over `{FILES}` or `{FILE}`"
            ));
        }
        if self.independent && self.follows {
            return Some("`independent` and `follows` exclude each other".to_owned());
        }
        if self.stream == Stream::Stderr && (point != Point::Check || output != Output::Lines) {
            return Some("`stream: stderr` needs `output: lines` in a check".to_owned());
        }
        if self.sarif.is_some() && output != Output::Sarif {
            return Some("`sarif` needs `output: sarif`".to_owned());
        }
        let names_file = self.stdin == Stdin::File || self.command.iter().any(|arg| arg == FILE);
        if point == Point::Fix && output == Output::Stdout && !names_file {
            return Some(format!(
                "`output: stdout` is the new text of `{FILE}`: it needs `{FILE}` or `stdin: file`"
            ));
        }
        let bad_level = self
            .sarif
            .iter()
            .flat_map(|s| &s.levels)
            .find(|l| !LEVELS.contains(&l.as_str()));
        if let Some(level) = bad_level {
            return Some(format!(
                "`sarif.levels` has `{level}`; SARIF levels are error, warning, note and none"
            ));
        }
        if self.success.as_ref().is_some_and(Vec::is_empty) {
            return Some("`success` needs at least one exit code".to_owned());
        }
        None
    }

    fn env_problem(&self) -> Option<String> {
        self.env.iter().find_map(|(key, value)| {
            env_name_problem("env", key).or_else(|| {
                variables(value)
                    .err()
                    .map(|why| format!("`env.{key}`: {why}"))
            })
        })
    }

    /// `matrix` is a check's.
    fn matrix_problem(&self, point: Point) -> Option<String> {
        self.matrix.as_ref()?;
        if point != Point::Check {
            return Some("`matrix` is for a check".to_owned());
        }
        (self.output(point) == Output::Sarif)
            .then(|| "`matrix` needs `output: lines` or `status`".to_owned())
    }

    /// What is wrong with `matrix` against the options the decision declares:
    /// it names a list of objects whose values are strings.
    pub fn matrix_option_problem(&self, options: &OptionsSchema) -> Option<String> {
        let name = self.matrix.as_deref()?;
        let Some(option) = options.properties.get(name) else {
            return Some(format!("`matrix` names `{name}`, which is not an option"));
        };
        let items = option.items.as_deref().filter(|items| {
            option.kind == Some(OptionType::Array) && items.kind == Some(OptionType::Object)
        });
        let Some(items) = items else {
            return Some(format!(
                "`matrix` names `{name}`, which must be a list of objects"
            ));
        };
        items
            .properties
            .iter()
            .any(|(_, value)| value.kind != Some(OptionType::String))
            .then(|| format!("`matrix` names `{name}`, whose items must have string values"))
    }

    /// What is wrong with one item of `matrix`: its names follow the rules of
    /// `env`'s, and none is a name `env` has.
    pub fn item_problem(&self, item: &BTreeMap<String, String>) -> Option<String> {
        item.keys().find_map(|key| {
            env_name_problem("matrix", key).or_else(|| {
                self.env
                    .contains_key(key)
                    .then(|| format!("`matrix` item sets `{key}`, which `env` has"))
            })
        })
    }

    fn sandbox_problem(&self) -> Option<String> {
        let own = self.sandbox.as_ref()?;
        let hosts = own.network.iter().find_map(|h| {
            check_host(h)
                .err()
                .map(|why| format!("`sandbox.network` entry `{h}`: {why}"))
        });
        hosts.or_else(|| {
            own.write.iter().find_map(|w| {
                check_write(w)
                    .err()
                    .map(|why| format!("`sandbox.write` entry `{w}`: {why}"))
            })
        })
    }
}

impl From<ProgramSpec> for Program {
    fn from(spec: ProgramSpec) -> Self {
        match spec {
            ProgramSpec::Command(command) => Self::of(command),
            ProgramSpec::Program(program) => *program,
        }
    }
}

/// What a program is given on stdin.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Stdin {
    #[default]
    None,
    /// The text of `{{ request.file.path }}`.
    File,
}

impl Stdin {
    fn is_none(&self) -> bool {
        *self == Self::None
    }
}

/// Where a program runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Cwd {
    /// The root of the project.
    #[default]
    Root,
    /// The directory of `{{ request.file.path }}`.
    File,
}

impl Cwd {
    fn is_root(&self) -> bool {
        *self == Self::Root
    }
}

/// Which stream of a program holds its findings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Stream {
    /// Standard output.
    #[default]
    Stdout,
    /// Standard error.
    Stderr,
}

impl Stream {
    fn is_stdout(&self) -> bool {
        *self == Self::Stdout
    }
}

/// What a program prints, which decides what its result is. A program has one
/// of two results: findings (`lines`, `sarif`, `status`) or changes (`files`,
/// `stdout`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Output {
    /// One finding per line of stdout; a leading `path:line[:col]: ` places it,
    /// and a line that is only a path of the project places it at line 1 of
    /// that file, with the decision's title as the message.
    Lines,
    /// A SARIF 2.1.0 log: one finding per result.
    Sarif,
    /// One finding when the exit code is not in `success`, with the tail of
    /// stderr or stdout as its message.
    Status,
    /// The files the program changed in its scratch copy of the project.
    Files,
    /// The new text of `{{ request.file.path }}`, on stdout.
    Stdout,
}

impl Output {
    /// The word a file writes it as.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lines => "lines",
            Self::Sarif => "sarif",
            Self::Status => "status",
            Self::Files => "files",
            Self::Stdout => "stdout",
        }
    }

    /// Whether the result is findings, as opposed to changes.
    pub fn finds(self) -> bool {
        matches!(self, Self::Lines | Self::Sarif | Self::Status)
    }
}

/// How a SARIF log is read, under SARIF's own names. A result must pass both
/// lists.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Sarif {
    /// Globs over the result's `ruleId`, such as `errcheck` or `govet:*`: `*`
    /// is any run of characters inside one segment, segments being separated
    /// by `/` or `::`, and `**` is any number of segments, as in module path
    /// globs. Default: every rule.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<String>,
    /// SARIF `level`s to keep: `error`, `warning`, `note` or `none`; a result
    /// without a level is a `warning`. Default: every level.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub levels: Vec<String>,
    /// The unit the program counts columns in, when its log does not say or
    /// says wrongly. Default: the log's `columnKind`, else `utf16CodeUnits`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub columns: Option<SarifColumns>,
}

/// The unit a SARIF log counts columns in (`columnKind`, plus the bytes that
/// tools such as golangci-lint count without saying so).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SarifColumns {
    /// UTF-16 code units.
    Utf16CodeUnits,
    /// Unicode code points.
    UnicodeCodePoints,
    /// Bytes.
    Bytes,
}

/// What a program may reach besides what the project's `[sandbox]` lets every
/// program reach: its lists are added to the project's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Sandbox {
    /// Hosts the program may reach, through the proxy of the run: a name, or
    /// `*.suffix` for every host below it, either with `:port`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub network: Vec<String>,
    /// Places besides its own that it may write: paths below the project, or
    /// below the home directory with `~/` in front. Never a secret.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub write: Vec<String>,
}

impl Point {
    /// The placeholders a command line may have here.
    pub fn accepts(self) -> &'static [&'static str] {
        match self {
            Self::Check => &[FILE, FILES, DECISION],
            Self::Fix => &[FILE, LINE, SYMBOL, DECISION],
            Self::Verify => &[],
            Self::Provider | Self::Agent => &[MODEL],
        }
    }

    /// What the output is when the program names none, and the outputs it
    /// may name.
    fn outputs(self) -> (Output, &'static [Output]) {
        match self {
            Self::Check => (
                Output::Lines,
                &[Output::Lines, Output::Sarif, Output::Status],
            ),
            Self::Fix => (Output::Files, &[Output::Files, Output::Stdout]),
            Self::Verify => (Output::Status, &[Output::Lines, Output::Status]),
            Self::Provider | Self::Agent => (Output::Stdout, &[Output::Stdout]),
        }
    }
}

impl fmt::Display for Point {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Check => "check",
            Self::Fix => "fix",
            Self::Verify => "`[fix] verify` program",
            Self::Provider => "provider",
            Self::Agent => "agent",
        })
    }
}

/// A program as a list of arguments (a program with only a `command`) or as
/// a table: the form where either is accepted, such as the programs of
/// `[fix] verify`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum ProgramSpec {
    Command(Vec<String>),
    Program(Box<Program>),
}

impl<'de> Deserialize<'de> for ProgramSpec {
    /// Names what was expected, which an untagged enum's own error does not.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match Value::deserialize(deserializer)? {
            list @ Value::Array(_) => serde_json::from_value(list)
                .map(Self::Command)
                .map_err(D::Error::custom),
            Value::Object(table) => {
                if let Some(stray) = table.keys().find(|k| !FIELDS.contains(&k.as_str())) {
                    return Err(D::Error::custom(format!(
                        "unknown field `{stray}` for a program"
                    )));
                }
                serde_json::from_value(Value::Object(table))
                    .map(Self::Program)
                    .map_err(D::Error::custom)
            }
            other => Err(D::Error::custom(format!(
                "a program is a list of arguments or a table with a `command`, not {other}"
            ))),
        }
    }
}

impl From<&Program> for ProgramSpec {
    fn from(program: &Program) -> Self {
        ProgramSpec::Program(Box::new(program.clone()))
    }
}

/// The name of the fact of a file that `arg` is the placeholder of, when it
/// is one of its own: `edition` for `{{ request.file.edition }}`, and nothing
/// for `{{ request.file.path }}` or `--edition={{ request.file.edition }}`.
pub fn file_fact(arg: &str) -> Option<&str> {
    let name = arg.strip_prefix(FACT.0)?.strip_suffix(FACT.1)?;
    let mut chars = name.chars();
    (chars.next()?.is_ascii_lowercase() && chars.all(|c| c.is_ascii_alphanumeric()))
        .then_some(name)
        .filter(|name| *name != "path")
}

/// What is wrong with `key` as the name of a variable `field` sets.
fn env_name_problem(field: &str, key: &str) -> Option<String> {
    if key.is_empty() || key.contains('=') {
        return Some(format!(
            "`{field}` has the name `{key}`, which is not a variable"
        ));
    }
    key.starts_with("LIGHTHOUSE_")
        .then(|| format!("`{field}` cannot set `{key}`: Lighthouse sets it"))
}

/// `arg` as a placeholder, when it is one of its own: `{{ request.file.path }}`
/// and not `--file={{ request.file.path }}`.
fn placeholder(arg: &str) -> Option<&str> {
    PLACEHOLDERS.contains(&arg).then_some(arg)
}

/// Why `arg` is not a command-line argument at `point`: it has a placeholder
/// the point does not accept, mixes one into other text, or spells one the
/// way it was spelled before.
fn refused(arg: &str, point: Point) -> Option<String> {
    let accepted = point.accepts();
    if arg.contains("{file.") {
        return Some(format!(
            "`{arg}` is gone; a fact of the file is `{}<fact>{}`",
            FACT.0, FACT.1
        ));
    }
    for hole in holes_in(arg) {
        let (own, fact) = (arg == hole, file_fact(hole));
        let name = match fact {
            Some(_) => FILE,
            None if PLACEHOLDERS.contains(&hole) => hole,
            None if hole.starts_with(FACT.0) => {
                return Some(format!(
                    "`{arg}` is not a placeholder of its own: `{}<fact>{}` fills a whole argument, and a fact is a name such as `edition`",
                    FACT.0, FACT.1
                ));
            }
            None => continue,
        };
        if accepted.contains(&name) {
            if !own {
                return Some(format!(
                    "`{arg}` is not a placeholder of its own: `{hole}` fills a whole argument"
                ));
            }
        } else if fact.is_some() {
            return Some(format!("`{arg}` is not a placeholder of a {point}"));
        } else {
            return Some(format!(
                "`{hole}` is not a placeholder of a {point}; it accepts {}",
                listed(accepted)
            ));
        }
    }
    for name in names_in(arg) {
        let renamed = RENAMED.iter().find(|(old, _)| *old == name);
        if renamed.is_none() && !RETIRED.contains(&name) && name != "model" {
            continue;
        }
        if name == "model" {
            if accepted.contains(&MODEL) {
                if arg != MODEL {
                    return Some(format!(
                        "`{arg}` is not a placeholder of its own: `{MODEL}` fills a whole argument"
                    ));
                }
            } else {
                return Some(format!(
                    "`{MODEL}` is not a placeholder of a {point}; it accepts {}",
                    listed(accepted)
                ));
            }
            continue;
        }
        let now = match renamed {
            Some((_, now)) => format!("it is `{now}` now"),
            None => "it is gone".to_owned(),
        };
        return Some(format!(
            "`{{{name}}}` is not a placeholder of a {point} ({now}); it accepts {}",
            listed(accepted)
        ));
    }
    None
}

/// The placeholders of a list, as the refusals name them.
fn listed(accepted: &[&str]) -> String {
    if accepted.is_empty() {
        return "none".to_owned();
    }
    let list: Vec<String> = accepted.iter().map(|p| format!("`{p}`")).collect();
    list.join(", ")
}

/// The `{{ hole }}` words in `text`, each as spelled, braces included.
fn holes_in(text: &str) -> Vec<&str> {
    let mut holes = Vec::new();
    let mut from = 0;
    while let Some(open) = text[from..].find("{{").map(|at| from + at) {
        let Some(close) = text[open + 2..].find("}}").map(|at| open + 2 + at + 2) else {
            break;
        };
        holes.push(&text[open..close]);
        from = close;
    }
    holes
}

/// The `{name}` words in `text`.
fn names_in(text: &str) -> Vec<&str> {
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find('{') {
        let after = &rest[at + 1..];
        match after.find('}') {
            Some(end) if after[..end].chars().all(|c| c.is_ascii_lowercase()) && end > 0 => {
                names.push(&after[..end]);
                rest = &after[end + 1..];
            }
            _ => rest = after,
        }
    }
    names
}
