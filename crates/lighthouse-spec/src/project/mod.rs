//! The project: what `lighthouse.toml` holds, and the shareable projects
//! `extends` names. A project is a `Project` document; the `recommended` and
//! `strict` projects of a pack derive from its rules, and a catalog may
//! hold more.

mod docs;
mod environment;
mod events;
mod fixing;
mod inherit;
mod layers;
mod models;
mod provider;
mod resolved;
mod rules;
mod sandbox;
mod signals;
mod spec;
mod standard;

pub use environment::EnvironmentRule;
pub use fixing::{FixEnvironment, FixSpec};
pub use layers::Entry;
pub use sandbox::SandboxSpec;
pub use signals::SignalsSpec;
pub use spec::TestNamingSpec;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time,
};

pub use globset::GlobSet;

pub use docs::{DocSpec, is_relative};
pub use environment::EnvironmentSpec;
pub use events::EventsSpec;
pub use fixing::FixPolicy;
use globset::{GlobBuilder, GlobSetBuilder};
pub use layers::{BUNDLED, Layer, Layers};
use lighthouse_model::{
    AttributeParams, Duration, Format, Metadata, Options, Resource, Severity, documents, resource,
};
use lighthouse_process::Policy;
use lighthouse_protocol::Selector;
pub use models::{Evaluation, Models, Routing};
use provider::ProviderSpec;
pub use provider::{CommandProtocol, ModelProvider, RESERVED_PROVIDERS};
use resolved::Resolved;
use rules::{AttributeSetting, Place};
pub use rules::{Level, RuleConfig, RuleSetting, Rules, Stage, Step, Trace};
pub use signals::Surface;
use spec::PluginEntry;
pub use spec::{InjectionSpec, OverrideSpec, ProjectSpec};

pub(crate) use standard::standard;

use crate::Error;

/// Name of the configuration file discovered in a project directory.
pub const FILE_NAME: &str = "lighthouse.toml";

/// Names a project's configuration may have, in the order they are tried in
/// a directory; the format follows the extension.
pub const FILE_NAMES: [&str; 4] = [
    FILE_NAME,
    "lighthouse.yaml",
    "lighthouse.yml",
    "lighthouse.json",
];

/// The ids of the sets of projects made so far.
static NEXT: AtomicU64 = AtomicU64::new(1);

impl PluginRef {
    /// A listed plugin with no explicit path and no timeout override.
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            path: None,
            timeout: None,
        }
    }

    /// The per-request limit, if one was configured.
    pub fn timeout(&self) -> Option<time::Duration> {
        self.timeout.map(Duration::get)
    }

    fn from_entry(entry: PluginEntry) -> Self {
        match entry {
            PluginEntry::Id(id) => Self::new(id),
            PluginEntry::Detailed(detail) => Self {
                id: detail.id,
                path: detail.path,
                timeout: detail.timeout,
            },
        }
    }
}

impl Override {
    fn matches(&self, path: &Path, lang: &str) -> bool {
        self.files.as_ref().is_none_or(|g| g.is_match(path))
            && (self.languages.is_empty() || self.languages.iter().any(|l| l == lang))
    }
}

/// The projects `extends` can name, by name. Each is built, and so validated,
/// the way a project that is run is.
#[derive(Debug, Clone, Default)]
pub struct Projects {
    /// Identifies this set of projects, so that what is resolved against one
    /// is not taken for what another resolves to.
    id: u64,
    by_name: BTreeMap<String, Config>,
}

impl Projects {
    /// The projects the documents describe. Their `plugins` and `languages`
    /// are not used: only a project that is run has those.
    pub fn new(documents: impl IntoIterator<Item = Resource<ProjectSpec>>) -> Result<Self, Error> {
        let mut by_name = BTreeMap::new();
        for project in documents {
            let name = project.metadata.name.clone();
            if by_name
                .insert(name.clone(), Config::from_resource(project)?)
                .is_some()
            {
                return Err(Error::DuplicateProject(name));
            }
        }
        Ok(Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            by_name,
        })
    }

    /// The projects of both, as one set: those of `other` are added to these.
    pub fn with(&self, other: &Self) -> Result<Self, Error> {
        let mut by_name = self.by_name.clone();
        for (name, config) in &other.by_name {
            if by_name.insert(name.clone(), config.clone()).is_some() {
                return Err(Error::DuplicateProject(name.clone()));
            }
        }
        Ok(Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            by_name,
        })
    }

    /// The names, sorted.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.by_name.keys().map(String::as_str)
    }

    /// The project named `name`.
    pub fn get(&self, name: &str) -> Option<&Config> {
        self.by_name.get(name)
    }

    /// The names, sorted, of the projects whose own injections produce
    /// `language`: the shareable ones that say what a language is written in
    /// (`core/authoring` for CEL). An injection that reads its language from
    /// each region produces none in particular.
    pub fn injecting<'a>(&'a self, language: &'a str) -> impl Iterator<Item = &'a str> {
        self.by_name
            .iter()
            .filter(move |(_, config)| {
                config
                    .injections
                    .iter()
                    .any(|i| i.language.as_deref() == Some(language))
            })
            .map(|(name, _)| name.as_str())
    }
}

/// Parsed `Project`: the content of `lighthouse.toml`, or of a shareable
/// project; the resolved `Project`.
#[derive(Debug, Clone)]
pub struct Config {
    name: String,
    /// The file the project was read from; its name when it is shared.
    origin: String,
    plugins: Vec<PluginRef>,
    languages: BTreeMap<String, LanguageConfig>,
    injections: Vec<InjectionSpec>,
    /// The plugins only an extended project lists, with the project that
    /// does: set by [`Config::inheriting`].
    required: BTreeMap<String, String>,
    ignores: Vec<String>,
    version_files: Vec<String>,
    /// The documents the project generates; they are the project's own and
    /// no extended project brings any.
    docs: Vec<DocSpec>,
    generated_files: Vec<String>,
    generated_markers: Vec<String>,
    models: Models,
    sandbox: Policy,
    fix: FixPolicy,
    signals: SignalsSpec,
    extends: Vec<String>,
    rules: Rules,
    attributes: BTreeMap<String, AttributeSetting>,
    /// The model bindings of single rules the personal layers set: they
    /// win over every rule of the project.
    environment: BTreeMap<String, EnvironmentRule>,
    overrides: Vec<Override>,
    /// What an example sets: the options of a rule and the params of an
    /// attribute. They are applied after everything above, so they win over
    /// the project's overrides and over the projects it extends.
    example: Example,
    resolved: Resolved,
}

/// The settings an example brings to the configuration it runs under.
#[derive(Debug, Clone, Default)]
struct Example {
    rules: BTreeMap<String, Options>,
    attributes: BTreeMap<String, Options>,
}

impl Config {
    /// Parses `text` as a `lighthouse.toml`: a `Project` document. Unknown
    /// fields and invalid globs are errors.
    pub fn parse(text: &str) -> Result<Self, Error> {
        Self::parse_as(Format::Toml, FILE_NAME, text)
    }

    /// Parses `text` in `format`; `path` only names it in errors.
    pub fn parse_as(format: Format, path: &str, text: &str) -> Result<Self, Error> {
        let mut config = Self::from_resource(parse_project(format, path, text)?)?;
        path.clone_into(&mut config.origin);
        Ok(config)
    }

    /// Parses a bare spec written in TOML, without the envelope: for
    /// configurations built in code, such as the one a rule's example
    /// runs under. The project is named `inline`.
    pub fn parse_inline(text: &str) -> Result<Self, Error> {
        let spec: ProjectSpec =
            toml::from_str(text).map_err(|e| lighthouse_model::Error::Invalid {
                path: "<inline>".to_owned(),
                message: e.to_string(),
            })?;
        Self::from_resource(Resource::new(Metadata::named("inline"), spec))
    }

    /// Builds the configuration a parsed `Project` describes.
    pub fn from_resource(project: Resource<ProjectSpec>) -> Result<Self, Error> {
        let Resource { metadata, spec } = project;
        if let Some(share) = spec.models.explore
            && !(0.0..=1.0).contains(&share)
        {
            return Err(Error::Config(format!(
                "`models.explore` is {share}, not a share from 0 to 1"
            )));
        }
        if let Some(problem) = spec.fix.problem() {
            return Err(Error::Config(problem));
        }
        let rules = |settings: BTreeMap<String, RuleSetting>| -> Rules {
            settings
                .into_iter()
                .map(|(id, setting)| (id, setting.into()))
                .collect()
        };
        for (at, o) in spec.overrides.iter().enumerate() {
            if let Some(key) = environment::binding_in(&o.rules) {
                return Err(Error::Config(format!(
                    "`overrides[{at}].rules.{key}` is a model binding: bindings apply to a rule, not to some paths; set it in `rules`"
                )));
            }
        }
        let overrides = spec
            .overrides
            .into_iter()
            .map(|o| {
                Ok(Override {
                    selects: selects(&o.files, &o.languages),
                    files: globs(&o.files)?,
                    languages: o.languages,
                    rules: rules(o.rules),
                    attributes: o.attributes,
                })
            })
            .collect::<Result<_, Error>>()?;
        validate_injections(&spec.injections)?;
        docs::validate(&spec.docs)?;
        crate::ignores::matcher(Path::new("/"), &spec.ignores)?;
        crate::ignores::matcher(Path::new("/"), &spec.generated.files)?;
        crate::generated::markers(&spec.generated.markers)?;
        let mut languages = BTreeMap::new();
        for (id, language) in spec.languages {
            languages.insert(
                id,
                LanguageConfig {
                    options: language.options,
                    constructors: language.constructor_prefixes,
                    test_naming: language.test_naming,
                },
            );
        }
        Ok(Self {
            origin: metadata.name.clone(),
            name: metadata.name,
            plugins: spec
                .plugins
                .into_iter()
                .map(PluginRef::from_entry)
                .collect(),
            languages,
            injections: spec.injections,
            required: BTreeMap::new(),
            ignores: spec.ignores,
            version_files: spec.version_files,
            docs: spec.docs,
            generated_files: spec.generated.files,
            generated_markers: spec.generated.markers,
            models: Models::new(&spec.models),
            sandbox: spec.sandbox.into(),
            fix: FixPolicy::new(spec.fix),
            signals: spec.signals,
            extends: spec.extends,
            rules: rules(spec.rules),
            attributes: spec.attributes,
            environment: BTreeMap::new(),
            overrides,
            example: Example::default(),
            resolved: Resolved::default(),
        })
    }

    /// Reads and parses the file at `path`, in the format its extension says.
    pub fn load(path: &Path) -> Result<Self, Error> {
        let text = fs::read_to_string(path).map_err(Error::io(path))?;
        Self::parse_as(
            Format::of_path(path).unwrap_or(Format::Toml),
            &path.display().to_string(),
            &text,
        )
    }

    /// Walks up from `start` and returns the first config file with its path.
    pub fn discover(start: &Path) -> Result<Option<(PathBuf, Self)>, Error> {
        for dir in start.ancestors() {
            if let Some(path) = Self::file_in(dir) {
                let config = Self::load(&path)?;
                return Ok(Some((path, config)));
            }
        }
        Ok(None)
    }

    /// The configuration file in `dir`, if it has one.
    pub fn file_in(dir: &Path) -> Option<PathBuf> {
        lighthouse_model::file_in(dir, &FILE_NAMES)
    }

    /// The `metadata.name` of the project.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Listed plugins in declaration order; bare ids become [`PluginRef::new`].
    pub fn plugins(&self) -> &[PluginRef] {
        &self.plugins
    }

    /// The injections of this project and, once [`Config::inheriting`] has
    /// resolved it, of the projects it extends; host formats are inferred by
    /// normal file routing.
    pub fn injections(&self) -> &[InjectionSpec] {
        &self.injections
    }

    /// Whether `id` is listed in `plugins`.
    pub fn lists(&self, id: &str) -> bool {
        self.plugins.iter().any(|p| p.id == id)
    }

    /// The same configuration with the plugins `ids` enabled besides the
    /// listed ones: the plugins that need no listing (the bundled ones, the
    /// project's own rules, the packs of the plugins it lists).
    pub fn enabling<'a>(mut self, ids: impl IntoIterator<Item = &'a str>) -> Self {
        for id in ids {
            if !self.lists(id) {
                self.plugins.push(PluginRef::new(id));
            }
        }
        self.resolved = Resolved::default();
        self
    }

    /// The model providers the project defines itself, by name.
    pub fn providers(&self) -> &BTreeMap<String, ModelProvider> {
        &self.models.providers
    }

    /// `languages.<id>` options handed to the language's provider; the
    /// `constructorPrefixes` key is the host's and is not among them.
    pub fn languages(&self) -> impl Iterator<Item = (&str, &Options)> {
        self.languages
            .iter()
            .map(|(id, l)| (id.as_str(), &l.options))
    }

    /// The constructor prefixes the project sets per language id, which replace
    /// the ones the language's provider declares.
    pub fn constructor_prefixes(&self) -> impl Iterator<Item = (&str, &[String])> {
        self.languages
            .iter()
            .filter_map(|(id, l)| Some((id.as_str(), l.constructors.as_deref()?)))
    }

    /// The parts of the test naming convention the project replaces, per
    /// language id.
    pub fn test_naming(&self) -> impl Iterator<Item = (&str, &TestNamingSpec)> {
        self.languages
            .iter()
            .filter_map(|(id, l)| Some((id.as_str(), l.test_naming.as_ref()?)))
    }

    /// The project's `ignores` and, once [`Config::inheriting`] has resolved
    /// it, those of the projects it extends, extended first.
    pub fn ignores(&self) -> &[String] {
        &self.ignores
    }

    /// The project's `versionFiles` and, once [`Config::inheriting`] has
    /// resolved it, those of the projects it extends, extended first.
    pub fn version_files(&self) -> &[String] {
        &self.version_files
    }

    /// The documents the project generates, in the order it lists them. They
    /// belong to the project that is run: [`Config::inheriting`] adds none.
    pub fn docs(&self) -> &[DocSpec] {
        &self.docs
    }

    /// The project's `generated.files` and, once [`Config::inheriting`] has
    /// resolved it, those of the projects it extends, extended first.
    pub fn generated_files(&self) -> &[String] {
        &self.generated_files
    }

    /// The project's `generated.markers`, likewise.
    pub fn generated_markers(&self) -> &[String] {
        &self.generated_markers
    }

    /// The same configuration with `id` enabled at `level`, and its pack's
    /// plugin listed: how a candidate rule is run beside the project's.
    pub fn with_rule(mut self, id: &str, level: Severity) -> Self {
        let plugin = id.split_once('/').map_or(id, |(plugin, _)| plugin);
        if !self.lists(plugin) {
            self.plugins.push(PluginRef::new(plugin));
        }
        self.rules
            .insert(id.to_owned(), RuleConfig::new(Some(level)));
        self.resolved = Resolved::default();
        self
    }

    /// The same configuration with the options `params` set for rule `id`,
    /// which is enabled at `level` when the project does not say: how an
    /// example sets the options of its rule. They win over the project's
    /// overrides, since they are applied after them.
    pub fn with_rule_params(mut self, id: &str, level: Severity, params: &Options) -> Self {
        self.rules
            .entry(id.to_owned())
            .or_insert_with(|| RuleConfig::new(Some(level)));
        rules::merge_params(self.example.rules.entry(id.to_owned()).or_default(), params);
        self.resolved = Resolved::default();
        self
    }

    /// The same configuration with the params `attributes` set, over those of
    /// the project and its overrides: how an example sets the params of the
    /// attributes its rule reads.
    pub fn with_attribute_params(mut self, attributes: &AttributeParams) -> Self {
        for (id, params) in attributes {
            rules::merge_params(
                self.example.attributes.entry(id.clone()).or_default(),
                params,
            );
        }
        self.resolved = Resolved::default();
        self
    }

    /// The same configuration extending the projects `names` too, those it
    /// does not extend yet: how an example gets the projects that say what
    /// its language is written in.
    pub fn with_extends(mut self, names: &[String]) -> Self {
        for name in names {
            if !self.extends.contains(name) {
                self.extends.push(name.clone());
            }
        }
        self.resolved = Resolved::default();
        self
    }

    /// The models the project binds to its rules: its own `models`, and
    /// the routes and evaluation policies of the rules of it and of the
    /// projects it extends.
    pub fn models(&self, projects: &Projects) -> Result<Models, Error> {
        let rules = self.resolve(Path::new(""), "", projects)?;
        Ok(self.models.with_rules(rules))
    }

    /// How the programs of the project run: in the OS sandbox or, when the
    /// project says so, with the user's full access; and the hosts and
    /// places they may reach, besides what each program lists.
    pub fn sandbox(&self) -> &Policy {
        &self.sandbox
    }

    /// The project with `vars`, which its plugins declare, added to the
    /// environment of every program.
    #[must_use]
    pub fn with_plugin_env(mut self, vars: Vec<(String, String)>) -> Self {
        self.sandbox.plugin_env = vars;
        self
    }

    /// What the project allows of fixes: whether a verified one that is not
    /// safe is written, the rules a model may fix, the widest change, and
    /// the programs that must pass after them.
    pub fn fix(&self) -> &FixPolicy {
        &self.fix
    }

    /// What the project says about session signals.
    pub fn signals(&self) -> &SignalsSpec {
        &self.signals
    }

    /// Project names named in `extends`, in declaration order.
    pub fn extends(&self) -> &[String] {
        &self.extends
    }

    /// Entries named in `rules` and in every override, unmerged.
    pub fn configured(&self) -> impl Iterator<Item = (&str, &RuleConfig)> {
        self.rules
            .iter()
            .chain(self.overrides.iter().flat_map(|o| o.rules.iter()))
            .map(|(id, config)| (id.as_str(), config))
    }

    /// Like [`Config::configured`], over this project and every project it
    /// extends, the extended ones first.
    pub fn entries<'a>(
        &'a self,
        projects: &'a Projects,
    ) -> Result<Vec<(&'a str, &'a RuleConfig)>, Error> {
        Ok(self
            .chain(projects)?
            .into_iter()
            .flat_map(Config::configured)
            .collect())
    }

    /// Effective rules for a file: the projects it extends, then `rules`,
    /// then matching overrides in order. `path` is relative to the project
    /// root. Files that match the same overrides share one result.
    pub fn resolve(
        &self,
        path: &Path,
        lang: &str,
        projects: &Projects,
    ) -> Result<Arc<Rules>, Error> {
        let chain = self.chain(projects)?;
        let matched: Vec<bool> = chain
            .iter()
            .flat_map(|c| &c.overrides)
            .map(|o| o.matches(path, lang))
            .collect();
        Ok(self.resolved.get_or_merge(projects.id, matched, |matched| {
            let mut flags = matched.iter();
            let mut out = Rules::new();
            for config in &chain {
                let stage = if std::ptr::eq(*config, self) {
                    Stage::Project
                } else {
                    Stage::Extends
                };
                let at = Place {
                    stage,
                    source: &config.origin,
                    matched: None,
                };
                rules::merge(&mut out, &config.rules, &at);
                for (n, o) in config.overrides.iter().enumerate() {
                    if flags.next().copied().unwrap_or(false) {
                        let at = Place {
                            stage: Stage::Override,
                            source: &config.origin,
                            matched: Some(format!("overrides[{n}]: {}", o.selects)),
                        };
                        rules::merge(&mut out, &o.rules, &at);
                    }
                }
            }
            environment::bind(&mut out, &self.environment);
            for (id, params) in &self.example.rules {
                if let Some(rule) = out.get_mut(id) {
                    rules::merge_params(&mut rule.params, params);
                }
            }
            out
        }))
    }

    /// The params the project sets for each attribute at a file: the projects
    /// it extends, then its own `attributes`, then the matching overrides in
    /// order.
    pub fn attribute_params(
        &self,
        path: &Path,
        lang: &str,
        projects: &Projects,
    ) -> Result<BTreeMap<String, Options>, Error> {
        let mut out = BTreeMap::new();
        for config in self.chain(projects)? {
            rules::merge_attributes(&mut out, &config.attributes);
            for o in config.overrides.iter().filter(|o| o.matches(path, lang)) {
                rules::merge_attributes(&mut out, &o.attributes);
            }
        }
        for (id, params) in &self.example.attributes {
            rules::merge_params(out.entry(id.clone()).or_default(), params);
        }
        Ok(out)
    }

    /// Fails when the project, or one it extends, sets params of an attribute
    /// the catalog does not have, a param it does not declare, or one of
    /// another type.
    pub fn check_attributes(
        &self,
        projects: &Projects,
        catalog: &crate::Catalog,
    ) -> Result<(), Error> {
        for config in self.chain(projects)? {
            let sets = config
                .attributes
                .iter()
                .chain(config.overrides.iter().flat_map(|o| &o.attributes));
            for (id, setting) in sets {
                let attribute = catalog.attribute(id).ok_or_else(|| {
                    Error::Config(format!("`attributes.\"{id}\"`: no such attribute"))
                })?;
                attribute
                    .resolve_params(&setting.params, None)
                    .map_err(|e| Error::Config(format!("`attributes.\"{id}\"`: {e}")))?;
            }
        }
        Ok(())
    }

    /// This project and every project it extends, the extended ones first.
    fn chain<'a>(&'a self, projects: &'a Projects) -> Result<Vec<&'a Config>, Error> {
        let mut out = Vec::new();
        self.collect(projects, &mut Vec::new(), &mut out)?;
        Ok(out)
    }

    fn collect<'a>(
        &'a self,
        projects: &'a Projects,
        stack: &mut Vec<&'a str>,
        out: &mut Vec<&'a Config>,
    ) -> Result<(), Error> {
        for name in &self.extends {
            if stack.contains(&name.as_str()) {
                return Err(Error::ProjectCycle(name.clone()));
            }
            let base = projects
                .get(name)
                .ok_or_else(|| Error::UnknownProject(name.clone()))?;
            stack.push(name);
            base.collect(projects, stack, out)?;
            stack.pop();
        }
        out.push(self);
        Ok(())
    }
}

/// What a project says about one language.
#[derive(Debug, Clone)]
struct LanguageConfig {
    /// Handed to the language's provider.
    options: Options,
    constructors: Option<Vec<String>>,
    test_naming: Option<TestNamingSpec>,
}

/// Rules for the files and languages that match.
#[derive(Debug, Clone)]
struct Override {
    /// What it selects, as the project wrote it: `files internal/**`.
    selects: String,
    files: Option<GlobSet>,
    languages: Vec<String>,
    rules: Rules,
    attributes: BTreeMap<String, AttributeSetting>,
}

/// A listed plugin. `path` (relative to the config directory) names the
/// plugin directory explicitly instead of searching the plugin locations;
/// `timeout` is the per-request limit for process plugins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginRef {
    pub id: String,
    pub path: Option<PathBuf>,
    timeout: Option<Duration>,
}

/// Compiles path globs. `*` and `?` never cross `/`; `**` as a whole path
/// component matches any number of directories (so `**` matches every path).
pub fn glob_set<I>(patterns: I) -> Result<GlobSet, Error>
where
    I: IntoIterator,
    I::Item: AsRef<str>,
{
    let mut set = GlobSetBuilder::new();
    let mut all = Vec::new();
    for pattern in patterns {
        let pattern = pattern.as_ref();
        all.push(pattern.to_owned());
        let glob = GlobBuilder::new(pattern)
            .literal_separator(true)
            .build()
            .map_err(|source| Error::Glob {
                pattern: pattern.to_owned(),
                source,
            })?;
        set.add(glob);
    }
    set.build().map_err(|source| Error::Glob {
        pattern: all.join(", "),
        source,
    })
}

/// What an override selects, as text: `files a/**, b/**; languages go`.
fn selects(files: &[String], languages: &[String]) -> String {
    let mut parts = Vec::new();
    if !files.is_empty() {
        parts.push(format!("files {}", files.join(", ")));
    }
    if !languages.is_empty() {
        parts.push(format!("languages {}", languages.join(", ")));
    }
    parts.join("; ")
}

fn globs(patterns: &[String]) -> Result<Option<GlobSet>, Error> {
    if patterns.is_empty() {
        return Ok(None);
    }
    glob_set(patterns).map(Some)
}

/// The `Project` document `text` is, read in `format`; `path` only names it in
/// errors.
fn parse_project(format: Format, path: &str, text: &str) -> Result<Resource<ProjectSpec>, Error> {
    let mut docs = documents(format, path, text)?;
    if docs.len() != 1 {
        return Err(Error::Documents {
            path: path.to_owned(),
            found: docs.len(),
        });
    }
    Ok(resource::<ProjectSpec>(path, &docs.remove(0))?)
}

/// Why the injections are not usable, when they are not.
fn validate_injections(injections: &[InjectionSpec]) -> Result<(), Error> {
    let mut ids = BTreeSet::new();
    for (at, injection) in injections.iter().enumerate() {
        let here = format!("injections[{at}]");
        if injection.id.is_empty() || injection.select.is_empty() {
            return Err(Error::Config(format!(
                "{here} requires non-empty id and select"
            )));
        }
        let fixed = injection.language.is_some();
        let dynamic = injection.language_from.is_some();
        if injection.language.as_deref().is_some_and(str::is_empty)
            || injection
                .language_from
                .as_deref()
                .is_some_and(str::is_empty)
            || fixed == dynamic
        {
            return Err(Error::Config(format!(
                "{here} requires exactly one non-empty language or languageFrom"
            )));
        }
        if injection.syntax.as_deref().is_some_and(str::is_empty) {
            return Err(Error::Config(format!("{here}.syntax must not be empty")));
        }
        validate_selector(&injection.select, &format!("{here}.select"))?;
        if let Some(selector) = &injection.language_from {
            validate_selector(selector, &format!("{here}.languageFrom"))?;
        }
        if let Some(context) = &injection.context {
            validate_injection_context(context, &format!("{here}.context"))?;
        }
        if injection.files.is_empty() {
            return Err(Error::Config(format!(
                "injection `{}` requires at least one file glob",
                injection.id
            )));
        }
        if !ids.insert(&injection.id) {
            return Err(Error::Config(format!(
                "duplicate injection id `{}`",
                injection.id
            )));
        }
        globs(&injection.files)?;
    }
    Ok(())
}

fn validate_selector(selector: &str, field: &str) -> Result<(), Error> {
    Selector::parse(selector)
        .map(|_| ())
        .map_err(|reason| Error::Config(format!("{} has an invalid selector: {}", field, reason)))
}

fn validate_injection_context(context: &serde_json::Value, field: &str) -> Result<(), Error> {
    let object = context
        .as_object()
        .ok_or_else(|| Error::Config(format!("{} must be an object", field)))?;

    if let Some(value) = object.get("identity") {
        let nested = format!("{}.identity", field);
        let identity = value.as_object().ok_or_else(|| {
            Error::Config(format!("{} must map identity fields to selectors", nested))
        })?;
        if identity.is_empty() {
            return Err(Error::Config(format!("{} must not be empty", nested)));
        }
        for (name, selector) in identity {
            let selector = selector.as_str().ok_or_else(|| {
                Error::Config(format!("{}.{} must be a selector string", nested, name))
            })?;
            validate_selector(selector, &format!("{}.{}", nested, name))?;
        }
    }

    if let Some(value) = object.get("variable") {
        let nested = format!("{}.variable", field);
        let variable = value
            .as_object()
            .ok_or_else(|| Error::Config(format!("{} must be an object", nested)))?;
        if !variable.contains_key("value") {
            return Err(Error::Config(format!("{}.value is required", nested)));
        }
        for (name, setting) in variable {
            match name.as_str() {
                "value" | "name" | "params" => {
                    let selector = setting.as_str().ok_or_else(|| {
                        Error::Config(format!("{}.{} must be a selector string", nested, name))
                    })?;
                    validate_selector(selector, &format!("{}.{}", nested, name))?;
                }
                "shared" if setting.is_boolean() => {}
                "shared" => {
                    return Err(Error::Config(format!(
                        "{}.shared must be a boolean literal",
                        nested
                    )));
                }
                _ => {
                    return Err(Error::Config(format!(
                        "{}.{} is not a supported field",
                        nested, name
                    )));
                }
            }
        }
    }

    if object
        .get("example")
        .is_some_and(|value| !value.is_boolean())
    {
        return Err(Error::Config(format!(
            "{}.example must be a boolean literal",
            field
        )));
    }

    for (key, value) in object {
        if matches!(key.as_str(), "identity" | "variable" | "example") {
            continue;
        }
        let nested = format!("{}.{}", field, key);
        let Some(projection) = value
            .as_object()
            .filter(|projection| projection.contains_key("select"))
        else {
            continue;
        };
        if projection.len() != 1 {
            return Err(Error::Config(format!(
                "{} projection must contain only select",
                nested
            )));
        }
        let selector = projection
            .get("select")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| Error::Config(format!("{}.select must be a selector string", nested)))?;
        validate_selector(selector, &format!("{}.select", nested))?;
    }
    Ok(())
}
