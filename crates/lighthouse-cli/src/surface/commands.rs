//! The commands an agent also uses, as the command line spells them. The
//! first line of a doc comment is the command's one-line summary (its MCP
//! `title`), the whole comment its long help (its MCP `description`).

use lighthouse_session::take_skipped;
use std::sync::OnceLock;

use clap::{Args, Subcommand};

use crate::surface::{
    Result,
    args::{
        CheckArgs, ConfigShowArgs, DocumentArgs, FingerprintArgs, FixOptions, ModelAttachArgs,
        ModelDetachArgs, ModelListArgs, ModelRebuildArgs, ModelTrainArgs, ReviewAcceptArgs,
        ReviewConvertArgs, ReviewListArgs, ReviewResolveArgs, ReviewShowArgs, RuleAskArgs,
        RuleCheckArgs, RuleEvalArgs, RuleListArgs, RuleShowArgs, RuleSignalsArgs, RuleTestArgs,
        SignalDismissArgs,
    },
    check, config, model,
    reply::{CheckFormat, Context, FormatArg, Reply},
    review, rule,
};

const CHECK_EXAMPLES: &str = "\
Examples:
  lighthouse check
  lighthouse check src/ --rule 'design/*' --format json --limit 10
  lighthouse check --changed --strict
  lighthouse check --fix --dry-run --rule design/exported-doc";

const RESOLVE_EXAMPLES: &str = "\
Examples:
  lighthouse review resolve 3fa9c1e --judgment pass --reason 'the helper is generated'
  lighthouse review resolve 3fa9c1e --judgment fail --suppress 'tracked in #214'
  lighthouse review resolve 3fa9c1e --judgment notApplicable --attributed-to agent:claude";

const ACCEPT_EXAMPLES: &str = "\
Examples:
  lighthouse review list --status proposed
  lighthouse review accept 3fa9c1e --reason 'tracked in #214'
  lighthouse review accept 3fa9c1e --attributed-to agent:opus-review";

const EVAL_EXAMPLES: &str = "\
Examples:
  lighthouse rule eval design/prefer-method
  lighthouse rule eval design/prefer-method --check candidate.yaml --format json
  lighthouse rule eval design/prefer-method --repo cel=../cel --audit 50";

const ASK_EXAMPLES: &str = "\
Examples:
  git diff | lighthouse rule ask --edit -
  lighthouse rule ask --edit change.patch src/store --format json
  lighthouse rule ask --edit change.patch --detail full --format json";

const TRAIN_EXAMPLES: &str = "\
Examples:
  lighthouse model train design/prefer-method
  lighthouse model train design/prefer-method --model local/learned --repo cel=../cel
  lighthouse model train design/prefer-method --from-model openai/gpt-5 --format json";

const REBUILD_EXAMPLES: &str = "\
Examples:
  lighthouse model rebuild
  lighthouse model rebuild 'design/*' --repo cel=../cel
  lighthouse model rebuild design/prefer-method --format json";

const ATTACH_EXAMPLES: &str = "\
Examples:
  lighthouse model attach design/prefer-method --model local/learned@sha256:3f2a9c1e
  lighthouse model attach design/prefer-method --model local/learned@sha256:3f2a9c1e --repo cel=../cel
  lighthouse model attach design/prefer-method --model local/learned@sha256:3f2a9c1e --attributed-to agent:claude --format json";

const SIGNALS_EXAMPLES: &str = "\
Examples:
  lighthouse rule signals
  lighthouse rule signals --all --limit 50 --format json
  lighthouse rule signal dismiss 3fa9c1e --reason 'a request, not a rule'";

const SHOW_EXAMPLES: &str = "\
Examples:
  lighthouse config show
  lighthouse config show --origin
  lighthouse config show --origin --format json";

/// `check`.
#[derive(Debug, Default, Args)]
pub struct CheckCommand {
    #[command(flatten)]
    pub(crate) args: CheckArgs,
    /// `text`, `json` (findings grouped by rule) or `sarif`.
    #[arg(long, value_enum, default_value_t)]
    pub(crate) format: CheckFormat,
    #[command(flatten)]
    pub process: Process,
    /// Fix what the catalog's fixers can fix, then report what is left. Only
    /// safe fixes are written, whatever makes them (a rule, a command, a
    /// plugin); unsafe ones, which every fix by a model is, are shown as
    /// previews with how to apply them. Each
    /// fix is verified (re-checked, with the safe fixes of what it introduced)
    /// and a file that gets worse is rolled back. PATHS and --rule select which findings are fixed.
    #[arg(long)]
    pub(crate) fix: bool,
    /// With --fix: fix only the findings with these fingerprints (repeatable;
    /// prefixes of at least 7 characters allowed). With --unsafe-fixes it
    /// applies the one change shown for them, kept by the run that made it: a
    /// fix is never made again, a preview that is not kept is declined, a file
    /// that changed since gives a conflict, and nothing is written for
    /// findings shown different changes or a change for a hidden finding.
    #[arg(long, requires = "fix", value_name = "FINGERPRINT")]
    pub(crate) fingerprint: Vec<String>,
    #[command(flatten)]
    pub(crate) options: FixOptions,
}

/// How a `check` runs, besides what it checks.
#[derive(Debug, Default, Args)]
pub struct Process {
    /// Print where the time went to stderr, phase by phase: reading, each
    /// language provider, merging, the slowest rules, identity,
    /// the store and the report. With --fix it also reports the fix loop first:
    /// rounds, the checks of each round, proposing, applying, settling,
    /// rolling back, command fixes and writing. Findings and exit code do not
    /// change.
    #[arg(long)]
    pub(crate) timings: bool,
    /// Run the check in this process even when a `lighthouse serve` is running
    /// for the project.
    #[arg(
        long,
        env = "LIGHTHOUSE_NO_SERVE",
        hide_env_values = true,
        value_parser = clap::builder::BoolishValueParser::new(),
        action = clap::ArgAction::SetTrue
    )]
    pub no_serve: bool,
}

/// `rule <verb>`.
#[derive(Debug, Subcommand)]
pub enum RuleCommand {
    /// List the rules that are checked.
    List {
        #[command(flatten)]
        args: RuleListArgs,
        #[command(flatten)]
        output: FormatArg,
    },
    /// Show a rule: context, requirement, examples and status.
    Show {
        #[command(flatten)]
        args: RuleShowArgs,
        #[command(flatten)]
        output: FormatArg,
    },
    /// Add a project-local rule from a Rule document.
    ///
    /// The document is YAML or JSON, from a file or stdin (`-`). Nothing is
    /// written unless the candidate validates, compiles, every example
    /// passes the whole engine or is listed for review (a model decides it:
    /// the reply lists it and the rule is written) and it makes no order
    /// rules contradict that did not (as `rule check` finds them, without the runs
    /// behind `impliedBy`; a contradiction a rule settles by
    /// superseding is not one): exit 1 and the witness, or with `--format json`
    /// the `RuleCheck` in place of `Authored`; the tool answers `isError`
    /// with the text. A rejection leaves the project untouched. There is no
    /// flag to write it anyway. A
    /// document without `spec.status` is written as `proposed`: it produces no
    /// findings until a person accepts it. Rules that may repeat it are named
    /// in the reply ("possible duplicate"), and the signals named in
    /// `provenance.wasDerivedFrom` as `signal:<id>` become recorded. The
    /// rule also needs the `local` plugin in lighthouse.toml to run in
    /// `check`.
    Create {
        #[command(flatten)]
        args: DocumentArgs,
        #[command(flatten)]
        output: FormatArg,
    },
    /// Replace a project-local rule with a Rule document.
    ///
    /// The same gate as `rule create` applies, and nothing is written when
    /// it fails; only a contradiction the old version did not have open refuses
    /// an update (exit 1 and the witness, as for `create`). The signals the document names in `provenance.wasDerivedFrom`
    /// become linked. A bundled rule is not changed in place: its level and
    /// params are the `rules` of lighthouse.toml, and different wording or
    /// examples are a local rule.
    Update {
        #[command(flatten)]
        args: DocumentArgs,
        #[command(flatten)]
        output: FormatArg,
    },
    /// List the session signals: what the hooks heard of design decisions.
    ///
    /// The hooks classify each prompt of a person (directive, correction,
    /// preference, none, or an abstention when no rule decides) and record the
    /// findings an agent's edits introduced or resolved, locally and never in
    /// git. By default the open signals that state a rule are listed; --all
    /// lists every one. The counts are by class, by rule that fired, by
    /// abstention and by status, and the measures of the loop are the share of
    /// signals recorded or linked, of proposals named a possible duplicate and of
    /// proposals a person accepted, each with a Wilson 95% interval. Retention
    /// and whether the agent is told are `[signals]` in lighthouse.toml.
    #[command(after_long_help = SIGNALS_EXAMPLES)]
    Signals {
        #[command(flatten)]
        args: RuleSignalsArgs,
        #[command(flatten)]
        output: FormatArg,
    },
    /// Settle the session signals.
    Signal {
        #[command(subcommand)]
        command: SignalCommand,
    },
    /// Check a rule against the rules in force.
    ///
    /// FILE is a Rule document, `-` for stdin, or the id of a rule of
    /// the catalog (a name that is both a file and an id is refused; the tool
    /// takes the document only). A
    /// document is laid over the project's rules in memory and never
    /// written. Order rules are held to each other on every shape of up
    /// to two declarations: a contradiction is shown with the code that
    /// proves it (`contradicts`); where the search finds none
    /// it says what it covered (`bounded`), never that the rules are
    /// consistent. Rules are also compared by running them, at the params of
    /// the project and before suppression: `impliedBy` lists the rules in
    /// force that report every subject this one does on the project (not on
    /// the examples), when it reports at least 5 there, and `changed`, for a
    /// document whose id the project has and that judges otherwise, where
    /// the rule reports otherwise than that version on the project and the
    /// examples. Both say how many subjects the rules report, and `changed`,
    /// with no witness in under 5, that this is too few to tell; neither is a
    /// proof or a finding. The verdict is
    /// `contradicts`, `incomplete`, `conflicts`, `undecided` (the rule could
    /// not be held to the other rules, and `reason` says why) or
    /// `independent`. Exits 0 independent, undecided or conflicts, 1 a contradiction no rule
    /// settles, 2 a usage error, 3 an analysis involving this rule that did
    /// not finish.
    ///
    /// It costs a check of the whole project (kept in the cache) and the
    /// examples; a comparison that did not finish is told in `incomplete` and
    /// does not change the exit code. The tool takes a document only: for a
    /// rule of the catalog, pass its document (`rule_show` has it).
    Check {
        #[command(flatten)]
        args: RuleCheckArgs,
        #[command(flatten)]
        output: FormatArg,
    },
    /// Run the examples of checked rules through the whole engine.
    ///
    /// The bundled catalog and the project's `.lighthouse/rules`. Examples
    /// run in each language whose plugin the config lists (or only in
    /// --language); a rule needs an example for every language run. Each
    /// example runs in a project of its own, so it does not depend on the
    /// project that runs it, but for the `versionFiles` that exist at the
    /// project root, which each example gets so that a version manager's shim
    /// finds its toolchain; no rule of the example judges those copies. One that cannot run here (a plugin that is not
    /// available, a command that is not installed) is reported as SKIP with
    /// the reason and counted in `skipped`; it is not a failure. No model is
    /// asked: the subject a model would judge is asserted as selected and
    /// counted in `review`, which is neither a pass nor a failure (`rule eval`
    /// measures those verdicts). Exits 1 when any example fails.
    Test {
        #[command(flatten)]
        args: RuleTestArgs,
        #[command(flatten)]
        output: FormatArg,
    },
    /// Measure a rule's check against its labels.
    ///
    /// Reports precision, FPR, recall, FNR, selector precision and coverage,
    /// each with a Wilson 95% interval; the Brier score, ECE and
    /// AUROC of the probabilities models gave, with how many subjects they answered;
    /// the model calls and their cost, and a verdict against the rule's evaluation policy
    /// (`rules."<id>".evaluation`). With --check, a candidate rule file is
    /// measured beside it and their agreement is reported. Labelled positives
    /// come mostly from flagged findings, so recall is an upper bound; --audit
    /// writes unflagged selected subjects for a person to label.
    #[command(after_long_help = EVAL_EXAMPLES)]
    Eval {
        #[command(flatten)]
        args: RuleEvalArgs,
        #[command(flatten)]
        output: FormatArg,
    },
    /// Ask what a proposed edit would do: which rules fire or clear.
    ///
    /// The edit is a unified diff (git's format, paths relative to the
    /// project root; edits and new files only). The project is checked as it
    /// is and as it would be with the edit applied in memory, and the
    /// findings are compared by fingerprint: `fired` are the ones the edit
    /// adds, `cleared` the ones it removes, in the files it touches and in
    /// PATHS. No file is written and nothing is remembered. The verdict is
    /// `forbidden` when a rule at `error` or `warn` fires, `permitted`
    /// when none does (or only at `info`), and `unknown` when the analysis was
    /// incomplete; it is open-world: `permitted` means no enabled rule
    /// fires within what ran, and `undecided` lists the enabled rules a model
    /// decides some part of, which this answer cannot cover. `fired` and `cleared` are
    /// each the report `check` gives of those findings; grouped by rule, a
    /// group says how the fix of its rule runs. Exits 0 permitted, 1
    /// forbidden, 3 unknown.
    #[command(after_long_help = ASK_EXAMPLES)]
    Ask {
        #[command(flatten)]
        args: RuleAskArgs,
        #[command(flatten)]
        output: FormatArg,
    },
}

/// `rule signal <verb>`.
#[derive(Debug, Subcommand)]
pub enum SignalCommand {
    /// Dismiss a signal: it is not a design decision.
    ///
    /// A dismissed signal stays in `rule signals --all` with its reason
    /// and who gave it, and is not asked about again. The reason is the label
    /// that a later evaluation of the classifier learns from. The signal id is
    /// the one `rule signals` shows, or a unique prefix of at least 7
    /// characters.
    #[command(after_long_help = SIGNALS_EXAMPLES)]
    Dismiss {
        #[command(flatten)]
        args: SignalDismissArgs,
        #[command(flatten)]
        output: FormatArg,
    },
}

/// `review <verb>`.
#[derive(Debug, Subcommand)]
pub enum ReviewCommand {
    /// List the findings that ask for review.
    ///
    /// By default the open findings of rules that authored `warn` or
    /// `info` and that no judgment stands for. A finding's `last seen` is the
    /// `--seen` evidence `review resolve` takes.
    List {
        #[command(flatten)]
        args: ReviewListArgs,
        #[command(flatten)]
        output: FormatArg,
    },
    /// Show one finding: where it is, its evidence and its latest review.
    ///
    /// With --detail full, also why it is as it is: how its severity was
    /// reached layer by layer (the rule's own, the projects it extends,
    /// the project's `rules`, the `[[overrides]]` that matched), the judgment
    /// that hides it or does not, and the judgments on other findings of its
    /// rule. A finding an in-source directive allows is shown with the
    /// directive's file, line and reason.
    Show {
        #[command(flatten)]
        args: ReviewShowArgs,
        #[command(flatten)]
        output: FormatArg,
    },
    /// Record a judgment on a finding.
    ///
    /// `fail` means the finding is right; add --suppress with a justification
    /// to leave it in place on purpose (a SARIF `external` suppression).
    /// `pass` means the code conforms (a false positive); `notApplicable`
    /// means the rule does not apply here, a hint to narrow it. A
    /// judgment that is not `fail`, or a `fail` with a suppression, keeps the
    /// finding out of later reports while its rule and evidence stay as
    /// they are; an error is recorded but never hidden. Judgments are appended
    /// to .lighthouse/judgments.jsonl, which is meant to be committed, and
    /// never edited: a later one replaces the standing of the finding.
    ///
    /// --seen is the `last seen` time of the finding as you read it; the
    /// judgment is refused if the finding has been seen again since.
    #[command(after_long_help = RESOLVE_EXAMPLES)]
    Resolve {
        #[command(flatten)]
        args: ReviewResolveArgs,
        #[command(flatten)]
        output: FormatArg,
    },
    /// Accept the suppression an agent proposed for a finding.
    ///
    /// An agent's `review resolve --judgment fail --suppress` is a proposal:
    /// it hides nothing until another reviewer accepts it here. Accepting
    /// records a `fail` by you with the proposed justification, and puts the
    /// suppression where the finding is (a directive in the code when the
    /// target holds one, else an external suppression). The proposer cannot
    /// accept its own proposal, and an agent must name itself with
    /// --attributed-to agent:<id>.
    #[command(after_long_help = ACCEPT_EXAMPLES)]
    Accept {
        #[command(flatten)]
        args: ReviewAcceptArgs,
        #[command(flatten)]
        output: FormatArg,
    },
    /// Move the external suppressions of a project into the code, once.
    ///
    /// Each finding a judgment keeps out of the report, on a file that can
    /// hold a directive, gets one; a file is converted whole or not at all,
    /// and a refused file is listed. The suppression records of what was
    /// converted leave the log, every judgment stays, and the decisions of
    /// agents are attributed to --attributed-to. Temporary: removed after the
    /// conversion of the projects that need it.
    #[command(hide = true)]
    Convert {
        #[command(flatten)]
        args: ReviewConvertArgs,
        #[command(flatten)]
        output: FormatArg,
    },
    /// Show every judgment recorded on a finding, oldest first.
    History {
        #[command(flatten)]
        args: FingerprintArgs,
        #[command(flatten)]
        output: FormatArg,
    },
    /// Delete resolved and inactive findings that nobody judged.
    ///
    /// Findings with judgments stay, because the judgments are labels.
    Prune {
        /// Only those resolved or inactive for at least this many days.
        #[arg(long, value_name = "DAYS")]
        older_than: Option<u32>,
    },
}

/// `model <verb>`.
#[derive(Debug, Subcommand)]
pub enum ModelCommand {
    /// List the models bound to rules.
    ///
    /// The classification model, the models rules name and the trained models
    /// attached to rules, with whether asking each reaches a service
    /// outside the machine.
    List {
        #[command(flatten)]
        args: ModelListArgs,
        #[command(flatten)]
        output: FormatArg,
    },
    /// Fit a model on the labels of a rule.
    ///
    /// The labels are the rows of the labels table, the judgments recorded
    /// under its current meaning version, and optionally the answers of another model;
    /// the rule's examples ride in the question. Writes the dataset under
    /// `.lighthouse/datasets/` and the model under `.lighthouse/models/`, named
    /// by its digest; it binds nothing (bind `local/learned@sha256:<hex>`).
    #[command(after_long_help = TRAIN_EXAMPLES)]
    Train {
        #[command(flatten)]
        args: ModelTrainArgs,
        #[command(flatten)]
        output: FormatArg,
    },
    /// Make a model the first layer of a rule, by a revision.
    ///
    /// Grades the model as `rule eval --model` does and appends a
    /// `Revision` to the judgment log only when it meets the evaluation
    /// policy, loses no recall, newly fails none of the rule's examples
    /// that should pass, and decides a labelled subject the check leaves for
    /// review, and this project can ask it: a model trained into another
    /// repository's store is not there. Otherwise it exits 1 with the reasons
    /// and writes nothing; there is no way to force it. The next `check` asks
    /// the model first.
    #[command(after_long_help = ATTACH_EXAMPLES)]
    Attach {
        #[command(flatten)]
        args: ModelAttachArgs,
        #[command(flatten)]
        output: FormatArg,
    },
    /// Remove the model a revision attached to a rule.
    ///
    /// Appends a `Revision` that binds no model; exits 2 when none is
    /// attached. The model and the labels it learned from stay where they are.
    Detach {
        #[command(flatten)]
        args: ModelDetachArgs,
        #[command(flatten)]
        output: FormatArg,
    },
    /// Make the missing artifacts of attached models again, from their labels.
    ///
    /// A learned model is a file named by its digest and kept out of git; a
    /// fresh clone has the revision that attached it and not the file. Per
    /// attached model the status is `present` (the file is what its name says),
    /// `rebuilt` (training made it again, bit for bit), `differs` (a file or a
    /// training run gives another digest; nothing is deleted), `labels-changed`
    /// (the labels are no longer those it was attached with; nothing is
    /// trained), `not-rebuildable` (its trainer is not deterministic or does
    /// not learn) or `not-local` (a service, not a file). Exits 1 unless every
    /// model is `present`, `rebuilt` or `not-local`.
    #[command(after_long_help = REBUILD_EXAMPLES)]
    Rebuild {
        #[command(flatten)]
        args: ModelRebuildArgs,
        #[command(flatten)]
        output: FormatArg,
    },
}

/// `config <verb>`.
#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Show the effective environment: models, providers, bindings, fix, sandbox.
    ///
    /// Meaning is the project's alone (`lighthouse.toml`); how this machine
    /// computes and applies is read from, in order, the bundled defaults, the
    /// project, your file (`$XDG_CONFIG_HOME/lighthouse/config.toml`, default
    /// `~/.config/lighthouse/config.toml`) and the repository-local
    /// `.lighthouse/local.toml`. A later layer wins key by key; a provider is
    /// replaced whole. Shows each key that has a value, sorted; --origin names
    /// the layer each value comes from, as `git config --show-origin` does.
    /// The values a provider passes to its program (`env`) are hidden.
    #[command(after_long_help = SHOW_EXAMPLES)]
    Show {
        #[command(flatten)]
        args: ConfigShowArgs,
        #[command(flatten)]
        output: FormatArg,
    },
}

#[derive(Debug, clap::Parser)]
#[command(no_binary_name = true)]
struct Tree {
    #[command(subcommand)]
    action: Action,
}

/// A command of the agent loop, with its arguments.
#[derive(Debug, Subcommand)]
pub enum Action {
    /// Check the project and print findings.
    ///
    /// PATHS select which findings are reported, not what is analyzed: the
    /// whole project is always analyzed, because rules and language
    /// providers need more than the reported files (callers, packages, build
    /// context).
    ///
    /// Exit codes: 0 clean, 1 an error was found (or warnings fail the run:
    /// --strict, --max-warnings; info never does), 2 usage or runtime error,
    /// 3 the analysis was incomplete (a file could not be read or loaded, a
    /// plugin crashed or timed out). "Not checked" is never "passed";
    /// --allow-incomplete reports it but does not fail on it.
    ///
    /// Plugins named by the config are started and run with your privileges,
    /// like build scripts: only check projects whose config you have read. A
    /// plugin that cannot start, or that is not the protocol version or
    /// identity its entry names, is an error (exit 2); one that starts but
    /// crashes, times out or answers badly is reported as incomplete (exit 3).
    #[command(after_long_help = CHECK_EXAMPLES)]
    Check(Box<CheckCommand>),
    /// Inspect, author, test and evaluate rules.
    Rule {
        #[command(subcommand)]
        command: RuleCommand,
    },
    /// Review the findings `check` remembers and record judgments on them.
    ///
    /// Exit codes of every subcommand: 0 on success, 2 on a usage or runtime
    /// error (unknown or ambiguous fingerprint, a suppression that does not
    /// fit the judgment, a finding seen again since --seen, an unusable store).
    Review {
        #[command(subcommand)]
        command: ReviewCommand,
    },
    /// List, train, attach and detach the models that judge rules.
    Model {
        #[command(subcommand)]
        command: ModelCommand,
    },
    /// Show the configuration of this machine.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
}

/// Runs the command; the reply also says what reading a judgment log skipped.
pub fn run(ctx: &Context, action: &Action) -> Result<Reply> {
    let reply = operate(ctx, action);
    let skipped = take_skipped();
    reply.map(|reply| reply.telling(&skipped))
}

/// The clap command of the agent-loop commands, built once, to walk by path.
pub fn command() -> &'static clap::Command {
    static TREE: OnceLock<clap::Command> = OnceLock::new();
    TREE.get_or_init(|| {
        let mut tree = <Tree as clap::CommandFactory>::command();
        tree.build();
        tree
    })
}

/// The command at `path`, with the arguments it inherits built in.
pub fn command_at(path: &[&str]) -> &'static clap::Command {
    path.iter().fold(command(), |command, name| {
        command
            .find_subcommand(name)
            .unwrap_or_else(|| panic!("no command `{name}`"))
    })
}

/// The one-line summary and the long help of the command at `path`: what the
/// tool of that command has as `title` and `description`.
pub fn help(path: &[&str]) -> (String, String) {
    let command = command_at(path);
    let about = command
        .get_about()
        .map(ToString::to_string)
        .unwrap_or_default();
    let mut long = command
        .get_long_about()
        .map(ToString::to_string)
        .unwrap_or_else(|| about.clone());
    if let Some(examples) = command.get_after_long_help() {
        long = format!("{long}\n\n{examples}");
    }
    (about, long)
}

fn operate(ctx: &Context, action: &Action) -> Result<Reply> {
    match action {
        Action::Check(command) => check::check(ctx, command),
        Action::Rule { command } => match command {
            RuleCommand::List { args, output } => rule::list(ctx, args, output.format),
            RuleCommand::Show { args, output } => rule::show(ctx, args, output.format),
            RuleCommand::Create { args, output } => {
                rule::create(ctx, &rule::read_document(&args.document)?, output.format)
                    .or_else(|e| rule::refusal(e, output.format))
            }
            RuleCommand::Update { args, output } => {
                rule::update(ctx, &rule::read_document(&args.document)?, output.format)
                    .or_else(|e| rule::refusal(e, output.format))
            }
            RuleCommand::Check { args, output } => rule::check(
                ctx,
                rule::target(ctx, &args.document.document)?,
                args.detail,
                output.format,
            ),
            RuleCommand::Signals { args, output } => rule::signals(ctx, args, output.format),
            RuleCommand::Signal { command } => match command {
                SignalCommand::Dismiss { args, output } => rule::dismiss(ctx, args, output.format),
            },
            RuleCommand::Test { args, output } => rule::test(ctx, args, output.format),
            RuleCommand::Eval { args, output } => rule::eval(ctx, args, output.format),
            RuleCommand::Ask { args, output } => rule::ask(
                ctx,
                &RuleAskArgs {
                    edit: rule::read_document(&args.edit)?,
                    ..args.clone()
                },
                output.format,
            ),
        },
        Action::Review { command } => match command {
            ReviewCommand::List { args, output } => review::list(ctx, args, output.format),
            ReviewCommand::Show { args, output } => review::show(ctx, args, output.format),
            ReviewCommand::Resolve { args, output } => review::resolve(ctx, args, output.format),
            ReviewCommand::Accept { args, output } => review::accept(ctx, args, output.format),
            ReviewCommand::Convert { args, output } => review::convert(ctx, args, output.format),
            ReviewCommand::History { args, output } => review::history(ctx, args, output.format),
            ReviewCommand::Prune { older_than } => review::prune(ctx, *older_than),
        },
        Action::Model { command } => match command {
            ModelCommand::List { args, output } => model::list(ctx, args, output.format),
            ModelCommand::Train { args, output } => model::train(ctx, args, output.format),
            ModelCommand::Attach { args, output } => model::attach(ctx, args, output.format),
            ModelCommand::Detach { args, output } => model::detach(ctx, args, output.format),
            ModelCommand::Rebuild { args, output } => model::rebuild(ctx, args, output.format),
        },
        Action::Config { command } => match command {
            ConfigCommand::Show { args, output } => config::show(ctx, args, output.format),
        },
    }
}
