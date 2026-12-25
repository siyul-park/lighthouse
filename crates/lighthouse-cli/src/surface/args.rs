//! The arguments of the commands an agent also uses. One struct per command
//! serves the command line (clap), the MCP tool (serde, JSON Schema) and the
//! docs, so that a flag and its tool argument cannot differ: a tool argument
//! is the long flag in camelCase, with the same values and default.

use std::path::{Path, PathBuf};

use clap::{Args, ValueEnum};
use lighthouse_session::{
    Judgment, head,
    model::{Labelling, Repo},
    review::NewJudgment,
};
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::surface::{Context, Result, reply::ATTRIBUTED_TO};

impl From<JudgmentArg> for Judgment {
    fn from(judgment: JudgmentArg) -> Self {
        match judgment {
            JudgmentArg::Pass => Self::Pass,
            JudgmentArg::Fail => Self::Fail,
            JudgmentArg::NotApplicable => Self::NotApplicable,
        }
    }
}

/// `check`: analyze the project and report. Analysis is always whole-project;
/// the arguments narrow what is reported and how.
#[derive(Debug, Default, Clone, Args, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct CheckArgs {
    /// Where to report findings; the whole project is analyzed anyway.
    /// Default: the whole project.
    pub(crate) paths: Vec<PathBuf>,
    /// Report only files changed in the working tree against HEAD (modified,
    /// added, renamed, untracked). A report filter like PATHS.
    #[arg(long, conflicts_with = "diff")]
    pub(crate) changed: bool,
    /// Report only files changed since the merge base of BASE and HEAD,
    /// including the working tree and untracked files. A report filter.
    #[arg(long, value_name = "BASE")]
    pub(crate) diff: Option<String>,
    /// Run only these rules: ids, comma-separated or repeated, and globs
    /// such as `design/*`.
    #[arg(long, value_delimiter = ',', value_name = "ID")]
    pub(crate) rule: Vec<String>,
    /// Report at most this many findings, errors first, and say how many were
    /// left out. Default: 25 with `--format json`, all otherwise.
    #[arg(long, value_name = "N")]
    pub(crate) limit: Option<usize>,
    /// With `--format json`: compact groups findings by rule and states a
    /// rule's text once; full gives one self-contained record per finding.
    #[arg(long, value_enum, default_value_t)]
    pub(crate) detail: Detail,
    /// Do not record this run in `.lighthouse/lighthouse.db` and do not apply
    /// judgments. By default a run is recorded: findings it no longer reports
    /// are marked resolved (never when the analysis was incomplete), and
    /// findings a judgment hides stay out of the report.
    #[arg(long)]
    pub(crate) no_store: bool,
    /// Run every rule instead of reusing the findings of earlier runs kept in
    /// `.lighthouse/cache`. The findings and the exit code are the same.
    #[arg(long)]
    pub(crate) no_cache: bool,
    /// Ask no model: a notice names the rules whose model check did not run,
    /// and what they would judge is left to review. With `--all-models` the
    /// subjects are listed for review instead, and no notice names the rules.
    #[arg(long)]
    pub(crate) no_models: bool,
    /// Ask models that cost about the whole project, not only the files the
    /// run reports; the subjects of a rule with no bound model are then listed
    /// for review.
    #[arg(long)]
    pub(crate) all_models: bool,
    /// Record what models fail as judgments attributed to them, so that
    /// training can reproduce them from `judgments.jsonl`.
    #[arg(long)]
    pub(crate) record_model_labels: bool,
    /// Fail on warnings too.
    #[arg(long)]
    pub(crate) strict: bool,
    /// Fail when there are more than N warnings (errors always fail).
    #[arg(long, value_name = "N")]
    pub(crate) max_warnings: Option<usize>,
    /// Exit by findings even when the analysis was incomplete; the
    /// incompleteness is still reported.
    #[arg(long)]
    pub(crate) allow_incomplete: bool,
}

/// How much each item of a report carries.
#[derive(
    Debug, Default, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Detail {
    /// Grouped by rule, a rule's text said once.
    #[default]
    Compact,
    /// One self-contained record per item.
    Full,
}

impl From<Detail> for lighthouse_report::Detail {
    fn from(detail: Detail) -> Self {
        match detail {
            Detail::Compact => Self::Compact,
            Detail::Full => Self::Full,
        }
    }
}

/// `fix`, the tool of `check --fix`: which findings, and how to fix them.
/// Name at least one of `paths`, `rule` and `fingerprints`: a fix through
/// MCP never defaults to the whole project.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct FixArgs {
    /// Fix findings under these paths.
    pub(crate) paths: Vec<PathBuf>,
    /// Fix the findings of these rules: ids or globs.
    pub(crate) rule: Vec<String>,
    /// Fix these findings: fingerprints or unique prefixes of at least 7
    /// characters.
    pub(crate) fingerprints: Vec<String>,
    /// Ask no model: what they would fix is left to review.
    pub(crate) no_models: bool,
    #[serde(flatten)]
    pub(crate) options: FixOptions,
}

/// How `check --fix` fixes (the `fix` tool takes the same).
#[derive(Debug, Default, Clone, Args, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct FixOptions {
    /// Print the unified diff and leave every file as it was.
    #[arg(long, requires = "fix")]
    pub(crate) dry_run: bool,
    /// Write `unsafe` fixes, which are judgment calls, whatever makes them
    /// (`true`), or only preview them (`false`); unset, `[spec.fix] unsafe`
    /// decides. A preview is applied by naming its finding.
    #[arg(skip)]
    pub(crate) unsafe_fixes: Option<bool>,
    /// Write `unsafe` fixes, as `unsafeFixes: true` does.
    #[arg(
        long = "unsafe-fixes",
        requires = "fix",
        overrides_with = "no_unsafe_fixes"
    )]
    #[serde(skip)]
    pub(crate) allow_unsafe: bool,
    /// Only preview `unsafe` fixes, whatever `[spec.fix] unsafe` says.
    #[arg(long, requires = "fix", overrides_with = "allow_unsafe")]
    #[serde(skip)]
    pub(crate) no_unsafe_fixes: bool,
    /// Use this registered fixer for the selected findings instead of the one
    /// their rule names. Its fixes are `unsafe`.
    #[arg(long, requires = "fix", value_name = "ID")]
    pub(crate) fixer: Option<String>,
}

impl FixOptions {
    /// Whether the run writes `unsafe` fixes: as the flags or `unsafeFixes`
    /// say, `None` leaving it to the project.
    pub(crate) fn unsafe_permission(&self) -> Option<bool> {
        if self.no_unsafe_fixes {
            Some(false)
        } else if self.allow_unsafe {
            Some(true)
        } else {
            self.unsafe_fixes
        }
    }
}

/// `rule list`.
#[derive(Debug, Default, Clone, Args, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct RuleListArgs {
    /// Include every catalog rule with its implementation status.
    #[arg(long)]
    pub(crate) all: bool,
    /// List at most this many rules and say how many were left out.
    #[arg(long, value_name = "N")]
    pub(crate) limit: Option<usize>,
}

/// `rule show`.
#[derive(Debug, Default, Clone, Args, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RuleShowArgs {
    /// A rule id such as `design/exported-doc`.
    #[arg(value_name = "ID")]
    pub(crate) id: String,
}

/// `rule signals`.
#[derive(Debug, Default, Clone, Args, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct RuleSignalsArgs {
    /// Include every signal: the settled ones, the prompts no rule decided
    /// and the findings of edits. By default, the open signals that state a
    /// rule.
    #[arg(long)]
    pub(crate) all: bool,
    /// List at most this many signals and say how many were left out.
    #[arg(long, value_name = "N")]
    pub(crate) limit: Option<usize>,
}

/// `rule signal dismiss`.
#[derive(Debug, Default, Clone, Args, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SignalDismissArgs {
    /// The signal, by id or by a unique prefix of at least 7 characters.
    #[arg(value_name = "ID")]
    pub(crate) id: String,
    /// Why the signal is not a rule. It labels the classifier's answer.
    #[arg(long, value_name = "TEXT")]
    pub(crate) reason: String,
    #[command(flatten)]
    #[serde(flatten)]
    pub(crate) attributed: Attributed,
}

/// `rule check`.
#[derive(Debug, Default, Clone, Args, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RuleCheckArgs {
    /// The rule to check. On the command line this is also the id of a
    /// rule of the catalog; the tool takes a document only.
    #[command(flatten)]
    #[serde(flatten)]
    pub(crate) document: DocumentArgs,
    /// Full adds the arrangements of an order contradiction's witness: each
    /// order of the declarations and who flags it.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub(crate) detail: Detail,
}

/// `rule create` and `rule update`.
#[derive(Debug, Default, Clone, Args, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DocumentArgs {
    /// A `Rule` document, as YAML or JSON. On the command line this is a
    /// file, or `-` for stdin; the tool takes the text or the object.
    /// `metadata.name` is the id (`local/<name>`); `spec.examples` needs at
    /// least one valid and one invalid example per language the project runs.
    #[arg(value_name = "FILE|-")]
    #[serde(deserialize_with = "text_or_object")]
    #[schemars(schema_with = "document_schema")]
    pub(crate) document: String,
}

/// `rule ask`.
#[derive(Debug, Clone, Args, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RuleAskArgs {
    /// The edit to ask about, as a unified diff in git's format with paths
    /// relative to the project root (what `git diff` prints and `git apply`
    /// takes; new files are allowed). On the command line this is a file, or
    /// `-` for stdin; the tool takes the text.
    #[arg(long, value_name = "FILE|-")]
    pub(crate) edit: String,
    /// Report the answer for these files or directories as well as the files
    /// the edit touches.
    #[serde(default)]
    pub(crate) paths: Vec<PathBuf>,
    /// With `--format json`: compact groups the findings by rule; full
    /// gives one record per finding with its evidence.
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub(crate) detail: Detail,
}

/// `rule test`.
#[derive(Debug, Default, Clone, Args, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct RuleTestArgs {
    /// Rules to test: ids and globs. Default: every checked rule.
    #[arg(value_name = "IDS", value_delimiter = ',')]
    pub(crate) rule: Vec<String>,
    /// Run the examples in this language only.
    #[arg(long)]
    pub(crate) language: Option<String>,
    /// How many examples run at once. Default: as many as the machine runs at
    /// once; 1 runs them in turn. What is reported does not depend on it.
    #[arg(long, short = 'j', value_name = "N")]
    pub(crate) jobs: Option<usize>,
    /// Print where the time went: starting the plugins, checking, fixing and
    /// crossing summed over the examples, and the ten slowest rules. Text:
    /// to stderr; JSON: under `timings`. Results do not change.
    #[arg(long)]
    #[serde(skip)]
    pub(crate) timings: bool,
}

/// Who a record is attributed to, for the commands that write one.
#[derive(Debug, Default, Clone, Args, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct Attributed {
    /// Who this is attributed to: `person` or `agent`, with an id after a
    /// colon (`agent:claude`). Default: the person from `git config
    /// user.name` on the command line, the client's name through MCP.
    #[arg(long, value_name = "WHO", env = ATTRIBUTED_TO, hide_env_values = true)]
    pub(crate) attributed_to: Option<String>,
}

/// `rule eval`.
#[derive(Debug, Default, Clone, Args, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RuleEvalArgs {
    /// The rule, such as `design/prefer-method`.
    #[arg(value_name = "ID")]
    pub(crate) id: String,
    #[command(flatten)]
    #[serde(flatten)]
    pub(crate) labels: LabelSource,
    /// A rule file whose check is evaluated beside the current one.
    #[arg(long, value_name = "FILE", conflicts_with = "model")]
    pub(crate) check: Option<PathBuf>,
    /// A model to grade as the first layer of the rule, beside the
    /// current check: `<provider>/<model>@sha256:<hex>`. One fitted on labels
    /// is graded on those by refits that leave each fold out.
    #[arg(long, value_name = "REF")]
    pub(crate) model: Option<String>,
    /// Write this many selected subjects the check did not flag to a table
    /// for a person to label (`TP` or `FP`), to measure recall.
    #[arg(long, value_name = "N")]
    pub(crate) audit: Option<usize>,
}

/// Where the labels of a rule come from: the table of reviewed findings
/// and the repositories it is about. Flags and tool arguments of every command
/// that learns from labels.
#[derive(Debug, Default, Clone, Args, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct LabelSource {
    /// A table of reviewed findings (`fingerprint repo location verdict`).
    /// Default: `plugins/<pack>/labels/<name>.tsv` for the rule `<pack>/<name>`, when it exists.
    #[arg(long, value_name = "FILE")]
    pub(crate) labels: Option<PathBuf>,
    /// A repository the labels are about, `name=dir`, where `name` is the
    /// `repo` column of the table. Repeatable; default: this project.
    #[arg(long, value_name = "NAME=DIR")]
    pub(crate) repo: Vec<String>,
}

impl LabelSource {
    /// What the labels of `rule` are drawn from: the table, else
    /// `plugins/<pack>/labels/<name>.tsv` when `rule` is one id and the file exists, and
    /// the repositories, inside the project when the caller is confined.
    pub(crate) fn resolve(&self, ctx: &Context, rule: Option<&str>) -> Result<Labelling> {
        let root = ctx.root();
        let repos = self
            .repo
            .iter()
            .map(|spec| {
                let mut repo = Repo::parse(spec)?;
                repo.root = ctx.paths(&root, &[repo.root])?.remove(0);
                Ok(repo)
            })
            .collect::<Result<_>>()?;
        let table = self.labels.clone().or_else(|| {
            let (pack, name) = rule?.split_once('/')?;
            let path = Path::new("plugins")
                .join(pack)
                .join("labels")
                .join(format!("{name}.tsv"));
            path.is_file().then_some(path)
        });
        Ok(Labelling {
            dir: ctx.dir.clone(),
            user: ctx.user.clone(),
            repos,
            table,
            config: ctx.config.clone(),
        })
    }
}

/// `review list`.
#[derive(Debug, Default, Clone, Args, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct ReviewListArgs {
    /// Only the findings of these rules: ids or globs.
    #[arg(long, value_delimiter = ',', value_name = "ID")]
    pub(crate) rule: Vec<String>,
    /// Which findings: `open` is still reported and not suppressed;
    /// `suppressed` lists those a judgment or a directive in the code keeps
    /// out, each with its `kind` (`external` or `inSource`).
    #[arg(long, value_enum, default_value_t)]
    pub(crate) status: StatusFilter,
    /// Also list findings that do not ask for review (errors, and judged
    /// ones).
    #[arg(long)]
    pub(crate) all: bool,
    /// List at most this many findings, errors first, and say how many were
    /// left out. Default: 50 with `--format json`, all otherwise.
    #[arg(long, value_name = "N")]
    pub(crate) limit: Option<usize>,
    /// With `--format json`: compact groups findings by rule; full gives
    /// one record per finding with its full fingerprint and `lastSeen`.
    #[arg(long, value_enum, default_value_t)]
    pub(crate) detail: Detail,
}

/// Which remembered findings a listing includes.
#[derive(
    Debug, Default, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub(crate) enum StatusFilter {
    /// Still reported and not suppressed.
    #[default]
    Open,
    /// Kept out of reports by a judgment.
    Suppressed,
    /// A suppression an agent proposed, awaiting `review accept`.
    Proposed,
    /// Judged `notApplicable`, so the rule is too broad.
    Narrowing,
    /// Of a rule the configuration no longer enables.
    Inactive,
    /// No longer reported by a complete run.
    Resolved,
    /// Every remembered finding.
    All,
}

impl From<StatusFilter> for lighthouse_session::review::StatusFilter {
    fn from(status: StatusFilter) -> Self {
        match status {
            StatusFilter::Open => Self::Open,
            StatusFilter::Suppressed => Self::Suppressed,
            StatusFilter::Proposed => Self::Proposed,
            StatusFilter::Narrowing => Self::Narrowing,
            StatusFilter::Inactive => Self::Inactive,
            StatusFilter::Resolved => Self::Resolved,
            StatusFilter::All => Self::All,
        }
    }
}

/// `review resolve`.
#[derive(Debug, Clone, Args, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewResolveArgs {
    #[command(flatten)]
    #[serde(flatten)]
    pub(crate) finding: FingerprintArgs,
    /// `fail`: the finding is right. `pass`: the code conforms. `notApplicable`:
    /// the rule does not apply here.
    #[arg(long, value_enum)]
    pub(crate) judgment: JudgmentArg,
    /// With `fail`: why the finding stays. A person's is written as a
    /// directive in the code when the target holds one and the write
    /// verifies, else recorded as an external suppression; the answer says
    /// which. Either keeps it out of later reports.
    #[arg(long, value_name = "JUSTIFICATION")]
    pub(crate) suppress: Option<String>,
    /// Why, written for the next reader.
    #[arg(long)]
    pub(crate) reason: Option<String>,
    #[command(flatten)]
    #[serde(flatten)]
    pub(crate) attributed: Attributed,
    /// The `last seen` time of the finding as you read it (its `seen`
    /// evidence); refuses the judgment if the finding has been seen again
    /// since.
    #[arg(long, value_name = "LAST_SEEN")]
    pub(crate) seen: Option<String>,
}

impl ReviewResolveArgs {
    /// The judgment these arguments record.
    pub(crate) fn judgment(&self, ctx: &Context) -> Result<NewJudgment> {
        let recorded = new_judgment(
            ctx,
            (&self.finding, self.judgment.into()),
            &self.reason,
            &self.attributed,
        )?;
        Ok(NewJudgment {
            suppress: self.suppress.clone(),
            expect_seen: self.seen.clone(),
            ..recorded
        })
    }
}

/// `review accept`.
#[derive(Debug, Clone, Args, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewAcceptArgs {
    #[command(flatten)]
    #[serde(flatten)]
    pub(crate) finding: FingerprintArgs,
    /// Why you accept it, written for the next reader.
    #[arg(long)]
    pub(crate) reason: Option<String>,
    #[command(flatten)]
    #[serde(flatten)]
    pub(crate) attributed: Attributed,
}

impl ReviewAcceptArgs {
    /// The judgment that accepts. The suppression is the proposed one.
    pub(crate) fn judgment(&self, ctx: &Context) -> Result<NewJudgment> {
        new_judgment(
            ctx,
            (&self.finding, Judgment::Fail),
            &self.reason,
            &self.attributed,
        )
    }
}

/// `review convert`: the one-time move of external suppressions into the code.
#[derive(Debug, Clone, Args, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewConvertArgs {
    /// Who stands behind the decisions an agent made: `person:<id>` or
    /// `agent:<id>`. Required, never defaulted.
    #[arg(long, value_name = "WHO", required = true)]
    pub(crate) attributed_to: String,
}

/// `review show` and `review history`.
#[derive(Debug, Default, Clone, Args, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FingerprintArgs {
    /// A fingerprint, or the start of one (at least 7 characters).
    #[arg(value_name = "FP")]
    pub(crate) fingerprint: String,
}

/// `review show`.
#[derive(Debug, Clone, Args, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewShowArgs {
    #[command(flatten)]
    #[serde(flatten)]
    pub(crate) finding: FingerprintArgs,
    /// Compact is the finding with its fix and brief; full adds `precedence`
    /// (how its severity was reached, layer by layer), `ruling` (the
    /// judgment that hides it or does not, and why) and `precedents` (the
    /// judgments on other findings of its rule).
    #[arg(long, value_enum, default_value_t)]
    #[serde(default)]
    pub(crate) detail: Detail,
}

/// A judgment, spelled as SARIF and the rule pipeline spell it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize, JsonSchema)]
pub(crate) enum JudgmentArg {
    /// The code conforms: the finding is a false positive.
    #[serde(rename = "pass")]
    #[value(name = "pass")]
    Pass,
    /// The finding is right.
    #[serde(rename = "fail")]
    #[value(name = "fail")]
    Fail,
    /// The rule does not apply here; a hint to narrow it.
    #[serde(rename = "notApplicable")]
    #[value(name = "notApplicable")]
    NotApplicable,
}

/// `model list`.
#[derive(Debug, Default, Clone, Args, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct ModelListArgs {
    /// Only the models bound to these rules: ids or globs.
    #[arg(long, value_delimiter = ',', value_name = "ID")]
    pub(crate) rule: Vec<String>,
    /// List at most this many models and say how many were left out.
    #[arg(long, value_name = "N")]
    pub(crate) limit: Option<usize>,
}

/// `config show`.
#[derive(Debug, Default, Clone, Args, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct ConfigShowArgs {
    /// Name, for each key, the layer its value comes from: `bundled`, or the
    /// file.
    #[arg(long)]
    pub(crate) origin: bool,
}

/// `model train`.
#[derive(Debug, Default, Clone, Args, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelTrainArgs {
    /// The rule whose labels the model learns, such as
    /// `design/prefer-method`.
    #[arg(value_name = "ID")]
    pub(crate) id: String,
    /// The model to train, `<provider>/<model>`. Default: the one bound to
    /// the rule.
    #[arg(long, value_name = "REF")]
    pub(crate) model: Option<String>,
    /// Also label the subjects nobody labelled with this model's answers
    /// (weight 0.5): a fail where it is sure of one, a pass where it is sure
    /// of the other. `<provider>/<model>`.
    #[arg(long, value_name = "REF")]
    pub(crate) from_model: Option<String>,
    #[command(flatten)]
    #[serde(flatten)]
    pub(crate) labels: LabelSource,
}

/// `model attach`.
#[derive(Debug, Default, Clone, Args, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelAttachArgs {
    /// The rule the model judges, such as `design/prefer-method`.
    #[arg(value_name = "ID")]
    pub(crate) id: String,
    /// The model to attach, `<provider>/<model>@sha256:<hex>` for a learned
    /// one: graded as the first layer of the rule before anything is
    /// written.
    #[arg(long, value_name = "REF")]
    pub(crate) model: String,
    #[command(flatten)]
    #[serde(flatten)]
    pub(crate) labels: LabelSource,
    #[command(flatten)]
    #[serde(flatten)]
    pub(crate) attributed: Attributed,
}

/// `model rebuild`.
#[derive(Debug, Default, Clone, Args)]
pub struct ModelRebuildArgs {
    /// Rules or globs such as `design/*`; default: every rule with an
    /// attached model.
    #[arg(value_name = "ID")]
    pub(crate) rule: Vec<String>,
    #[command(flatten)]
    pub(crate) labels: LabelSource,
}

/// `model detach`.
#[derive(Debug, Default, Clone, Args, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelDetachArgs {
    /// The rule whose attached model is detached, such as
    /// `design/prefer-method`.
    #[arg(value_name = "ID")]
    pub(crate) id: String,
    #[command(flatten)]
    #[serde(flatten)]
    pub(crate) attributed: Attributed,
}

/// A judgment on a finding with nothing else said, attributed by `ctx` and
/// made at the project's current commit.
fn new_judgment(
    ctx: &Context,
    (finding, judgment): (&FingerprintArgs, Judgment),
    reason: &Option<String>,
    attributed: &Attributed,
) -> Result<NewJudgment> {
    Ok(NewJudgment {
        fingerprint: finding.fingerprint.clone(),
        judgment,
        reason: reason.clone(),
        suppress: None,
        proposed: false,
        attribution: ctx.attribution(attributed.attributed_to.as_deref())?,
        commit: head(&ctx.root()),
        expect_seen: None,
        lighthouse_version: env!("CARGO_PKG_VERSION").to_owned(),
    })
}

/// The text of a document given as text, or an object given as JSON.
fn text_or_object<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<String, D::Error> {
    match Value::deserialize(deserializer)? {
        Value::String(text) => Ok(text),
        other => Ok(other.to_string()),
    }
}

/// A document is YAML or JSON text, or an object.
fn document_schema(_: &mut SchemaGenerator) -> Schema {
    json_schema!({ "type": ["string", "object"] })
}
