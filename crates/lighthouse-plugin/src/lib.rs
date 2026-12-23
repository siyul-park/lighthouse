//! The plugin SPI: the traits and manifests every plugin kind implements, and
//! the `Registry` that holds them. It knows no specs and no configuration.

mod analysis;
mod cel;
mod directives;
mod documents;
mod error;
mod findings;
mod fix;
mod models;
mod notices;
mod queries;
mod registry;
mod report;
mod text;

pub use cel::{
    CatalogFunction, CelCatalog, CelLibrary, CelLibraryManifest, Function, Overload, Precedence,
};
pub use registry::{Language, Registry, plugin_of};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use lighthouse_model::{
    Diagnostic, Fingerprint, GeneratedSpec, Incomplete, Params, RunScope, Severity,
    ucm::{Applicability, Capability, File, Fragment, Methods, Model as CodeModel, Requirements},
};
use lighthouse_process::Policy;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use thiserror::Error;

pub use analysis::{
    ANALYSIS, AnalyzerContext, AttributeCounter, DEFAULT_ATTRIBUTE_DEADLINE, Runtime,
};
pub use directives::Directives;
pub use documents::{Documents, NO_DOCUMENTS};
pub use error::Error;
pub use findings::{
    BATCH, BATCHED, Batched, CHECK_CONFIG, COMMAND, CheckConfig, FINDINGS, Findings, Judging, Key,
    PATHS, PROJECT_STATE, THIS_RUN, TOOL, judge, queries, run_batches, set_check_config,
};
pub use fix::{FixRequest, FixRule, Fixer, FixerManifest, ValuesRequest};
use lighthouse_protocol::Units;
pub use lighthouse_protocol::{
    Comments, Conventions, LineIndex, Mapping, RegionMap, TestNaming, TextMapSegment, UnitsBy,
};
pub use models::{
    Abstained, Answer, Answered, Ask, Capabilities, CreateFineTuningJobRequest, DATASETS_DIR,
    Decided, EditRequest, Edited, Explored, FAIL_AT, FineTuneMethod, FineTuneSupervisedMethod,
    FineTuningJob, FineTuningJobStatus, LineKeys, MODELS_DIR, Model, ModelClient, Models, Neighbor,
    NoModels, Question, RuleRef, Settle, State, Subject, Supports, SystemOneRequest,
    SystemOneResponse, Tool, ToolEvent, TrainingLine, artifact_path, dataset_path, fails,
    request_of,
};
pub use notices::Notices;
pub use queries::{Level, NoQueries, Pulling, Queries, Reads};
pub use report::{Read, quiet_report, set_run, state_report};
use serde::{Deserialize, Serialize};
pub use text::Text;

/// The language of the files no language provider reads, and of the examples
/// that need none.
pub const NEUTRAL: &str = "text";

/// Identity of a plugin: `id` prefixes every analyzer, rule and fixer
/// it contributes. Every plugin kind describes itself through a manifest, a
/// static value separate from the behavior of the kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginManifest {
    pub id: String,
    pub version: String,
}

impl Workspace {
    /// A workspace at `root` with no language options.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            languages: BTreeMap::new(),
            source_globs: Vec::new(),
            test_naming: BTreeMap::new(),
            overlays: BTreeMap::new(),
            tests: BTreeSet::new(),
            cel_libraries: Vec::new(),
            sandbox: Policy::default(),
            ignores: Vec::new(),
        }
    }

    /// The text of a file as the run sees it: the overlay, else the disk.
    pub fn read(&self, path: &Path) -> Result<Cow<'_, str>, Error> {
        if let Some(text) = self.overlays.get(path) {
            return Ok(Cow::Borrowed(text));
        }
        fs::read_to_string(self.root.join(path))
            .map(Cow::Owned)
            .map_err(|e| Error::Incomplete(format!("{}: {e}", path.display())))
    }

    /// The test naming of `language`; the default convention for a language
    /// that declares none.
    pub fn test_naming(&self, language: &str) -> TestNaming {
        self.test_naming.get(language).cloned().unwrap_or_default()
    }
}

/// Everything an analyzer or rule may read in one run.
pub struct Context<'a> {
    pub workspace: &'a Workspace,
    /// The code model as the graph holds it: what a rule reads of it is
    /// recorded as a dependency of its findings.
    pub model: &'a dyn CodeModel,
    /// The focused file and its text; `None` for project scope.
    pub file: Option<(&'a File, &'a Text<'a>)>,
    pub analyses: &'a Analyses,
    /// What the suppression directives of the files say, once the engine has
    /// judged them; read by the rules that run after suppression.
    pub directives: &'a Directives,
    /// Where the rule says what it left out or could not read; drained after
    /// each rule into the notices of the run.
    pub notices: &'a Notices,
    /// What code the rule being run may report on: its rule's scope as
    /// the project's configuration left it. The engine drops the files that
    /// are out before the rule runs; a rule drops the symbols that are.
    pub applies: Applicability,
    /// The batch the focused file is in, for a rule that
    /// [`batches`](Rule::batches); empty for another.
    pub batch: &'a Batch,
    /// The project's own documents, found by the engine for the rules that are
    /// about them.
    pub documents: &'a Documents,
    /// The models rules may put subjects to.
    pub models: &'a dyn Models,
    /// The graph the run's attributes and indexes are pulled from.
    pub queries: &'a dyn Queries,
}

/// The files a program is run over together, and the configuration of the rule
/// that runs it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Batch {
    pub variant: String,
    pub files: Vec<String>,
}

impl Context<'_> {
    /// The analyzer's analysis for the focused file, else its project analysis.
    pub fn analysis<T: DeserializeOwned>(&self, analyzer: &str) -> Result<T, Error> {
        let file = self.file.map(|(f, _)| f.path.to_string_lossy());
        let value = file
            .and_then(|key| self.analyses.get(analyzer, &key))
            .or_else(|| self.analyses.get(analyzer, ""))
            .ok_or_else(|| Error::MissingAnalysis(analyzer.to_owned()))?;
        T::deserialize(value).map_err(|e| Error::BadAnalysis {
            analyzer: analyzer.to_owned(),
            message: e.to_string(),
        })
    }
}

/// What the analyzers computed in one run, by analyzer id and scope key (the
/// file path, or empty for project scope).
#[derive(Debug, Clone, Default)]
pub struct Analyses(BTreeMap<String, BTreeMap<String, Value>>);

impl Analyses {
    /// No analyses yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Keeps `value` as the analysis of `analyzer` at `key`.
    pub fn insert(&mut self, analyzer: &str, key: String, value: Value) {
        self.0
            .entry(analyzer.to_owned())
            .or_default()
            .insert(key, value);
    }

    /// The analysis of `analyzer` at `key`.
    pub fn get(&self, analyzer: &str, key: &str) -> Option<&Value> {
        self.0.get(analyzer)?.get(key)
    }

    /// Every analysis as `(analyzer, key, value)`, sorted.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str, &Value)> {
        self.0.iter().flat_map(|(analyzer, keys)| {
            keys.iter()
                .map(move |(key, value)| (analyzer.as_str(), key.as_str(), value))
        })
    }
}

/// Where the checked project lives and how each language is configured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    pub root: PathBuf,
    /// Per-language options from the configuration, keyed by language id.
    pub languages: BTreeMap<String, Map<String, Value>>,
    /// File globs that require serialized ASTs from their owning provider.
    pub source_globs: Vec<String>,
    /// How tests are named after the symbols they own, by language id: what
    /// the provider declares, with the project's `testNaming` over it.
    pub test_naming: BTreeMap<String, TestNaming>,
    /// Text that stands in for the file of the same project-relative path:
    /// what a provider must read instead of the disk. Empty for a normal run;
    /// a fix run checks candidate edits this way before anything is written.
    pub overlays: BTreeMap<PathBuf, String>,
    /// The project's test files, by project-relative path: the one decision of
    /// which files are tests, told to the providers.
    pub tests: BTreeSet<String>,
    /// CEL libraries registered by the host, as manifests for language providers.
    pub cel_libraries: Vec<CelLibraryManifest>,
    /// How the programs the project names run: the project's `[sandbox]`.
    pub sandbox: Policy,
    /// The `ignores` of the project, with those of its plugins first: what
    /// keeps files out of the project, for whoever lists its files again.
    pub ignores: Vec<String>,
}

/// What a language provider declares about itself: which files are its own and
/// what it guarantees about them. The `initialize` result of a plugin process
/// carries one per language, field for field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageManifest {
    /// The language id, such as `go`.
    pub id: String,
    /// The names the language goes by in a document, as GitHub Linguist's
    /// `aliases` are: what a fenced code block may call it (`golang`, `rs`).
    /// Matched without regard to case; no two providers of a registry have one
    /// alike.
    pub aliases: Vec<String>,
    pub globs: Vec<String>,
    /// Gitignore patterns (the syntax of a plugin's `ignores`) of the files the
    /// language does not claim although `globs` match them; other languages
    /// still see them.
    pub ignores: Vec<String>,
    pub conventions: Conventions,
    /// The comment syntax of the language; a language that declares one has
    /// the capability `comments`, which the host derives and no provider lists.
    pub comments: Comments,
    pub capabilities: Vec<Capability>,
    /// A fallback provider claims a file only when no other provider does.
    pub fallback: bool,
    /// Among regular providers the higher priority claims a file first.
    pub priority: i32,
    /// The language evaluates declarations in the order they are written, so
    /// that the host keeps load-time uses in order when it moves them.
    pub ordered_declarations: bool,
    /// How the language's files group into the units that are indexed and
    /// kept one by one.
    pub units: Units,
}

impl LanguageManifest {
    /// A regular provider of `id` for `globs`, with no conventions or
    /// capabilities; set those directly.
    pub fn new(id: impl Into<String>, globs: Vec<String>) -> Self {
        Self {
            id: id.into(),
            aliases: Vec::new(),
            globs,
            ignores: Vec::new(),
            conventions: Conventions::default(),
            comments: Comments::default(),
            capabilities: Vec::new(),
            fallback: false,
            priority: 0,
            ordered_declarations: false,
            units: Units::default(),
        }
    }

    /// The language with its comment syntax and, when the syntax names a
    /// token, the capability `comments`.
    #[must_use]
    pub fn with_comments(mut self, comments: Comments) -> Self {
        let declared = !comments.is_empty();
        self.comments = comments;
        self.capabilities.retain(|c| *c != Capability::Comments);
        if declared {
            self.capabilities.push(Capability::Comments);
        }
        self
    }
}

/// One physical host file and the regions selected for another provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostFile {
    pub file: File,
    pub text: String,
    pub regions: Vec<Region>,
}

/// A region an injection selected in a host file, routed to the provider of its
/// language.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Region {
    pub id: String,
    /// JSON Pointer of the selected candidate in the host AST.
    pub node_pointer: String,
    /// The exact registered destination provider key.
    pub provider: String,
    pub syntax: Option<String>,
    pub context: serde_json::Value,
    pub text: String,
    /// Whole source-scalar range, used when `text_map` is absent.
    pub source_range: [u32; 2],
    /// Fine-grained mapping from text bytes to the physical host file.
    pub text_map: Option<Vec<TextMapSegment>>,
}

impl Region {
    /// Where the text lies in the host; refused when the range or the map does
    /// not fit the two.
    pub fn map<'a>(&'a self, host: &'a LineIndex<'a>) -> Result<RegionMap<'a>, String> {
        RegionMap::new(
            &self.node_pointer,
            &self.text,
            host,
            self.source_range,
            self.text_map.as_deref(),
        )
    }
}

/// What a provider produced for a batch of units.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Indexed {
    /// One per unit asked for.
    pub units: Vec<Fragments>,
    /// Things the user should see that do not make the analysis incomplete.
    pub notices: Vec<String>,
    /// Files or scopes that could not be analyzed.
    pub incomplete: Vec<Incomplete>,
    /// Where the provider's own time went, phase by phase.
    pub timings: Vec<(String, std::time::Duration)>,
}

/// What a provider produced for one unit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Fragments {
    pub id: String,
    pub fragments: Vec<Fragment>,
    /// What the unit's types provide and its interfaces require, for the host
    /// to settle across the units of the language.
    pub methods: Methods,
    /// Serialized ASTs and source mappings returned for common source selection.
    pub sources: Vec<lighthouse_protocol::Source>,
    /// A hash of what an importer can see of the unit, and of what it imports.
    pub api: String,
    /// The units of the project it imports, sorted.
    pub imports: Vec<String>,
    /// Files outside the project the answer depended on, by absolute path.
    pub reads: Vec<String>,
    /// Messages about the unit that leave its analysis complete.
    pub notices: Vec<String>,
    /// Files of the unit that could not be analyzed.
    pub incomplete: Vec<Incomplete>,
}

impl Fragments {
    /// The result of a unit that nothing imports: its `api` is a hash of its
    /// fragments.
    pub fn new(id: impl Into<String>, fragments: Vec<Fragment>) -> Self {
        let text = serde_json::to_string(&fragments).unwrap_or_default();
        let api = lighthouse_protocol::hash::sha256(text);
        Self {
            id: id.into(),
            fragments,
            methods: Methods::default(),
            sources: Vec::new(),
            api,
            imports: Vec::new(),
            reads: Vec::new(),
            notices: Vec::new(),
            incomplete: Vec::new(),
        }
    }
}

/// A file handed to a provider with its text as read by the engine.
#[derive(Debug, Clone, Copy)]
pub struct Source<'a> {
    pub file: &'a File,
    pub text: &'a str,
    /// Empty for a physical file; populated when the same index interface
    /// analyzes source regions selected from another provider's syntax tree.
    pub regions: &'a [Region],
}

/// A unit to index: the files (or the host file whose regions) it holds, and
/// the `api` of what it imported when it was last indexed.
#[derive(Debug, Clone, Copy)]
pub struct Unit<'a> {
    pub id: &'a str,
    /// The host's key of the unit.
    pub key: &'a str,
    pub files: &'a [Source<'a>],
    pub imports: &'a BTreeMap<String, String>,
}

/// Turns the units of one language into UCM fragments. Implementations must
/// be thread-safe, and `index` must not read outside `units` and `workspace`.
pub trait LanguageProvider: Send + Sync {
    fn manifest(&self) -> &LanguageManifest;
    /// What besides its manifest decides what the provider answers: the
    /// digest of the binary of a plugin process, so that a rebuilt plugin is
    /// asked again. Empty for a provider that is part of the host, whose
    /// build the host's own identity covers.
    fn identity(&self) -> String {
        String::new()
    }
    /// Indexes the units in one call. `files` are all the files of the
    /// language that the project holds, sorted, for an analysis that reads
    /// beyond its unit. An `Err` means the whole batch failed; every file is
    /// then incomplete.
    fn index(
        &self,
        workspace: &Workspace,
        units: &[Unit],
        files: &[String],
    ) -> Result<Indexed, Error>;
}

/// Computes one analysis, declared by `id`, from the project and the analyses of its `requires`.
/// `run` must be deterministic for equal inputs; the engine runs it once per `scope`.
pub trait Analyzer: Send + Sync {
    fn manifest(&self) -> &AnalyzerManifest;
    fn run(&self, ctx: &AnalyzerContext) -> Result<Value, Error>;
}

/// What an analyzer declares: the analysis it computes, what that analysis is
/// computed from, and what it looks at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnalyzerManifest {
    /// Fully qualified `plugin/name`.
    pub id: String,
    /// Analyzers whose analyses this one reads.
    pub requires: Vec<String>,
    pub scope: RunScope,
}

/// Static description of a rule: its identity, default severity, scope and
/// the analyzers and provider capabilities it depends on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleManifest {
    /// Fully qualified `plugin/name`.
    pub id: String,
    /// The uid of the catalog rule this compiled rule enforces: what its findings'
    /// fingerprints are seeded with, so that renaming the rule moves none
    /// of them. `None` for a compiled rule no catalog rule describes.
    pub uid: Option<String>,
    pub severity: Severity,
    pub scope: RunScope,
    pub description: String,
    pub docs: String,
    pub analyzers: Vec<String>,
    pub capabilities: Vec<Capability>,
    /// What code the rule's subjects may be in, from its rule's scope.
    pub applicability: Applicability,
    /// Changes whenever the way the rule judges changes (its check, scope,
    /// severity and param defaults, as the rule wrote them), so that the
    /// findings of the old way are not used. `None` for a rule whose findings
    /// are no node of the graph and are made again every run, such as one that
    /// reads more than the code model.
    pub revision: Option<String>,
    /// The programs the findings come from, by name: their identity is an
    /// input of the findings.
    pub tools: Vec<String>,
}

impl RuleManifest {
    /// The fingerprint of a finding of this rule about `symbol_path` with
    /// `snippet`, seeded by the rule's uid; a rule without a uid is
    /// seeded by its id.
    pub fn fingerprint(&self, symbol_path: &str, snippet: &str) -> Fingerprint {
        Fingerprint::new(
            self.uid.as_deref().unwrap_or(&self.id),
            symbol_path,
            snippet,
        )
    }
}

/// A check that turns attributes into diagnostics. `validate` rejects bad params
/// before any run; `check` must report only for the scope in `manifest()`.
pub trait Rule: Send + Sync {
    fn manifest(&self) -> &RuleManifest;
    fn validate(&self, params: &Params) -> Result<(), Error>;
    fn check(&self, ctx: &Context, params: &Params) -> Result<Vec<Diagnostic>, Error>;
    /// Whether the rule puts subjects to models (an `abstain` route). Its findings
    /// are a node of the graph only for a run that does not ask the models.
    fn reviews(&self) -> bool {
        false
    }
    /// Whether the rule runs one program over a batch of files, the files of
    /// the unit (or the directory) of the file it judges, and takes what the
    /// program says of the file from the answer for the batch ([`Rule::batch`]).
    fn batches(&self) -> bool {
        false
    }
    /// Whether the rule runs a program that does not say what it reads: its
    /// findings are kept only while the project is as it is on disk and only
    /// when there are none, since what it reads may be outside the project.
    fn reads_project(&self) -> bool {
        false
    }
    /// The findings in each of `files` that one run of the rule's program over
    /// them tells; a file left out is not answered, and the rule judges it by
    /// itself.
    fn batch(
        &self,
        _ctx: &Context,
        _params: &Params,
        _files: &[PathBuf],
    ) -> Result<BTreeMap<PathBuf, Vec<Diagnostic>>, Error> {
        Ok(BTreeMap::new())
    }
    /// Whether a block of the rule reads the suppression directives of its
    /// files with what each suppressed (see [`Directives`]). The engine runs
    /// such a block once the other rules' findings are known, and its
    /// findings are not themselves suppressed.
    fn after_suppression(&self) -> bool {
        false
    }
    /// Whether a block of the rule runs with the other rules, before the
    /// directives are judged: any block that does not read them. A rule with
    /// blocks of both kinds runs in both phases, each running its own blocks.
    fn before_suppression(&self) -> bool {
        !self.after_suppression()
    }
    /// What the rule requires of the place it runs in for the files of
    /// `language`, the ones of the block that judges them. By default the
    /// capabilities its manifest declares.
    fn requirements_in(&self, _language: &str) -> std::borrow::Cow<'_, Requirements> {
        std::borrow::Cow::Owned(Requirements::of_capabilities(&self.manifest().capabilities))
    }
    /// The kind of subject whose attributes the rule's expressions read (`symbol`,
    /// `function` or `test`) and the fields they read of it; none for a rule
    /// that reads no attribute of a subject.
    fn reads(&self) -> Option<(&'static str, Reads)> {
        None
    }
    /// The fields of a project document the rule reads that no file states
    /// and the engine works out (see [`Documents`]); a run that selects the
    /// rule works them out, and a run that does not never does.
    fn reads_documents(&self) -> Vec<String> {
        Vec::new()
    }
    /// The ids of the attributes the rule reads, directly or through others:
    /// the engine tells the graph what the project configures of each.
    fn attributes(&self) -> Vec<String> {
        Vec::new()
    }
}

/// A bundle of language providers, analyzers, rules and fixers, all of whose
/// ids are qualified with `manifest().id`. Everything defaults to empty.
pub trait Plugin {
    fn manifest(&self) -> &PluginManifest;
    fn languages(&self) -> Vec<Box<dyn LanguageProvider>> {
        Vec::new()
    }
    fn analyzers(&self) -> Vec<Box<dyn Analyzer>> {
        Vec::new()
    }
    fn rules(&self) -> Vec<Box<dyn Rule>> {
        Vec::new()
    }
    /// The fixers of the plugin's rules; see [`Fixer`].
    fn fixers(&self) -> Vec<Box<dyn Fixer>> {
        Vec::new()
    }
    /// The models of the plugin; each has the id of the plugin.
    fn models(&self) -> Vec<Box<dyn ModelClient>> {
        Vec::new()
    }
    /// The CEL libraries of the plugin; each id is qualified with the plugin's.
    fn cel_libraries(&self) -> Vec<Box<dyn CelLibrary>> {
        Vec::new()
    }
    /// The files its toolchain leaves out of a project (`testdata/`,
    /// `node_modules/`), as the project's `ignores` are written.
    fn ignores(&self) -> Vec<String> {
        Vec::new()
    }
    /// What the attributes of rules are pulled with, if the plugin owns them.
    fn pulling(&self) -> Option<Arc<dyn Pulling>> {
        None
    }
    /// The files and the head-of-file markers that tell the generated code of
    /// its ecosystem apart, as the project's `generated` is written.
    fn generated(&self) -> GeneratedSpec {
        GeneratedSpec::default()
    }
}

/// Deserializes rule params; unknown keys are rejected when `T` denies them.
pub fn params<T: DeserializeOwned>(rule: &str, params: &Params) -> Result<T, Error> {
    serde_json::from_value(Value::Object(params.clone())).map_err(|e| Error::Params {
        rule: rule.to_owned(),
        message: e.to_string(),
    })
}
