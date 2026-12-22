//! What every command that reads a project needs: its configuration, the
//! registry of bundled, project-local and language plugins, and the project's
//! own catalog layer.

use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use lighthouse_checks::Composition;
use lighthouse_engine::{CommandModels, ContradictionSearch, Engine, Orders};
use lighthouse_model::Format;
use lighthouse_plugin::{ModelClient, Registry};
use lighthouse_rpc::{CommandModel, Found, Registered, StartOptions, Started};
use lighthouse_spec::{Catalog, Files, Native, ProjectFiles, Projects, load_local, local_files};
use lighthouse_spec::{Config, FILE_NAME, LOCAL_PACK, Layers, Surface};

use crate::environment::User;
use crate::{Result, environment, permit::permitted};

/// What `init` writes and what a project without a config is checked with.
pub const DEFAULT_CONFIG: &str = "apiVersion = \"lighthouse/v1alpha1\"\nkind = \"Project\"\n\n[metadata]\nname = \"project\"\n\n[spec]\nextends = [\"core/recommended\"]\n";

/// What every run says when the sandbox is off.
const SANDBOX_OFF: &str = "sandbox off: programs run with your full access";

/// A project as the frontends open it: its configuration, its root directory
/// and its rules.
#[derive(Clone)]
pub struct Session {
    pub config: Config,
    pub root: PathBuf,
    /// The root of the store of datasets and trained models: `root`, or the
    /// first repository's when a run spans several, so that every repository
    /// finds the model trained on all of them.
    pub store: PathBuf,
    /// The catalog layer of `.lighthouse/rules`, when the project has one.
    pub(crate) local: Option<Catalog>,
    /// The catalog as it ships: the bundled packs and the packs of the plugins
    /// the project lists.
    pub(crate) base: Arc<Catalog>,
    /// The shipped catalog with the project's layer on top.
    pub catalog: Arc<Catalog>,
    /// The manifests of the listed plugins, as the project was loaded with
    /// them.
    pub(crate) plugins: Vec<Found>,
    /// The files inside the project that the programs it would run name:
    /// a change to one is a change to what a run does.
    pub(crate) program_files: Vec<PathBuf>,
    /// The environment of the configuration, layer by layer.
    pub(crate) layers: Layers,
    /// The CEL environment every rule of the session is compiled in.
    pub comp: Composition,
    /// Where loading the session took its time, part by part.
    pub(crate) loading: Vec<(&'static str, Duration)>,
    /// What of the user's own the project was loaded with.
    pub(crate) user: User,
}

impl Session {
    /// Loads `config`, or discovers `lighthouse.toml` upward from the current
    /// directory, and the project's local rules.
    pub fn load(config: Option<&Path>, user: &User) -> Result<Self> {
        Self::load_in(&env::current_dir()?, config, user)
    }

    /// Like `load`, for the project `dir` belongs to.
    pub fn load_in(dir: &Path, config: Option<&Path>, user: &User) -> Result<Self> {
        Self::open(dir, config, true, user)
    }

    /// Like `load`, but a missing `lighthouse.toml` means the default
    /// configuration over the current directory.
    pub fn load_or_default(config: Option<&Path>, user: &User) -> Result<Self> {
        Self::open(&env::current_dir()?, config, false, user)
    }

    /// The project that `dir` or a directory above it configures with a
    /// `lighthouse.toml`; `None` when there is none, an error when the config
    /// or the local rules are broken. Unlike `load`, it never reads the
    /// process's current directory, so a hook can name the project it was
    /// started for.
    pub fn find_in(dir: &Path, user: &User) -> Result<Option<Self>> {
        for ancestor in dir.ancestors() {
            if let Some(path) = Config::file_in(ancestor) {
                let text =
                    fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                return Ok(Some(Self::assemble(
                    &path,
                    &text,
                    ancestor.to_owned(),
                    user,
                )?));
            }
        }
        Ok(None)
    }

    /// The same project keeping its datasets and models in the store at
    /// `store`.
    pub(crate) fn stored_in(self, store: &Path) -> Self {
        Self {
            store: store.to_owned(),
            ..self
        }
    }

    pub(crate) fn open(
        here: &Path,
        config: Option<&Path>,
        required: bool,
        user: &User,
    ) -> Result<Self> {
        if let Some(path) = config {
            let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
            return Self::assemble(path, &text, here.to_owned(), user);
        }
        match Self::find_in(here, user)? {
            Some(session) => Ok(session),
            None if required => Err(format!("no {FILE_NAME} found (run `lighthouse init`)").into()),
            None => Self::assemble(Path::new(FILE_NAME), DEFAULT_CONFIG, here.to_owned(), user),
        }
    }

    /// Builds the session from the text of the configuration file at `path`
    /// and the rule files read here, once.
    fn assemble(path: &Path, text: &str, root: PathBuf, user: &User) -> Result<Self> {
        let mut loading = Vec::new();
        let mut since = Instant::now();
        let mut lap = |part: &'static str| {
            loading.push((
                part,
                std::mem::replace(&mut since, Instant::now()).elapsed(),
            ))
        };
        let comp = crate::compose()?;
        let format = Format::of_path(path).unwrap_or(Format::Toml);
        let personal = environment::read(&root, user)?;
        let (own, layers) =
            Layers::build(format, &path.display().to_string(), text, personal.clone())?;
        lap("config");
        let bundled = lighthouse_checks::ids(&comp, &crate::libraries()?)?;
        lap("bundled catalog");
        if let Some(why) = listed_bundled(&own, &bundled).next() {
            return Err(why.into());
        }
        if own.lists(LOCAL_PACK) {
            return Err(format!(
                "plugin `{LOCAL_PACK}` is the project's own rules: remove it from `plugins`"
            )
            .into());
        }
        let files = local_files(&root)?;
        // A local rule may read a native of a plugin the configuration lists,
        // which the registry holds only once the plugins are known: the local
        // layer is read here for the projects it holds, which `extends` may
        // name, without the check of what its rules read, and compiled for
        // good below.
        let local_over = |comp: &Composition| {
            files
                .clone()
                .map(|files| Catalog::from_local(files, comp.cel()))
                .transpose()
        };
        let local = local_over(&comp)?;
        lap("local rules");
        let search = lighthouse_rpc::search_dirs(&root, user.plugins.as_deref());
        // The natives the listed plugins declare join the registry, for the
        // packs they ship and for the project's own rules alike.
        let projects = projects_over(comp.bundled()?, local.as_ref())?;
        let (config, listed, (comp, local, base, catalog)) =
            settled(&own, &projects, (&root, &search), |listed| {
                let comp = comp.with_natives(natives(listed)?)?;
                let local = local_over(&comp)?;
                let base = shipped(&comp, listed)?;
                let catalog = layered(&base, local.as_ref())?;
                Ok((catalog.projects().clone(), (comp, local, base, catalog)))
            })?;
        lap("plugin catalogs");
        let program_files = program_files(&config, local.as_ref(), &root, &listed);
        let plugin_env = lighthouse_rpc::plugin_env(&listed)?;
        let config = config.with_plugin_env(plugin_env);
        environment::check_local(&root, &personal, &catalog)?;
        lap("environment");
        Ok(Self {
            config,
            store: root.clone(),
            root,
            local,
            base: Arc::new(base),
            catalog: Arc::new(catalog),
            plugins: listed,
            program_files,
            layers,
            comp,
            loading,
            user: user.clone(),
        })
    }

    /// A session over `root` with the default configuration and no local
    /// rules: for commands that must work on a project whose own files
    /// are broken or out of date.
    pub fn bare(root: PathBuf, user: &User) -> Result<Self> {
        let comp = crate::compose()?;
        Ok(Self {
            config: Config::parse(DEFAULT_CONFIG)?,
            store: root.clone(),
            root,
            local: None,
            base: Arc::new(comp.bundled()?.clone()),
            catalog: Arc::new(comp.bundled()?.clone()),
            plugins: Vec::new(),
            program_files: Vec::new(),
            layers: Layers::default(),
            comp,
            loading: Vec::new(),
            user: user.clone(),
        })
    }

    /// Where the manifests of the project's plugins are searched.
    pub(crate) fn plugin_dirs(&self) -> Vec<PathBuf> {
        lighthouse_rpc::search_dirs(&self.root, self.user.plugins.as_deref())
    }

    /// The files of the project, or of a copy of it at `root`: the listed
    /// plugins' `ignores` and the project's own, as every run sees them. They
    /// are read from the plugins' manifests, so that no process starts.
    pub fn project_files(&self, root: &Path) -> Result<ProjectFiles> {
        let mut ignores: Vec<String> = self
            .plugins
            .iter()
            .flat_map(|plugin| plugin.resource.spec.ignores.clone())
            .collect();
        ignores.extend(self.config.ignores().iter().cloned());
        Ok(ProjectFiles::new(root, &ignores)?)
    }

    /// The version files that exist at the project root, by name, with their
    /// text: the files a version manager's shim reads to choose a toolchain,
    /// as `core`, the listed plugins and the project name them. Only the root
    /// is read: a shim that finds none there would look above the project.
    pub fn version_files(&self) -> Result<BTreeMap<String, String>> {
        let mut names = lighthouse_checks::core_version_files();
        names.extend(
            self.plugins
                .iter()
                .flat_map(|plugin| plugin.resource.spec.version_files.clone()),
        );
        names.extend(self.config.version_files().iter().cloned());
        let mut found = BTreeMap::new();
        for name in names {
            if !lighthouse_spec::is_relative(&name) {
                return Err(format!("`versionFiles` `{name}` is not relative to the root").into());
            }
            if let Ok(text) = fs::read_to_string(self.root.join(&name)) {
                found.insert(name, text);
            }
        }
        Ok(found)
    }

    /// The bundled and local plugins, the packs of the listed plugins, and the
    /// language plugins the config lists, which are started here. A plugin that serves models is started
    /// in the store.
    pub fn registry(&self) -> Result<(Registry, Registered)> {
        let started = self.start_plugins(&StartOptions::default())?;
        let registry = self.registry_from(&started)?;
        Ok((registry, started.registered))
    }

    /// The language plugins the config lists, started once. Any number of
    /// registries can be built from them with [`registry_from`](Self::registry_from);
    /// they share the processes, which end with the returned value.
    ///
    /// With a cache directory in `options` a plugin it holds the answer of is
    /// not started until a request needs it.
    pub fn start_plugins(&self, options: &StartOptions<'_>) -> Result<Started> {
        let search = self.plugin_dirs();
        let in_process = self.in_process_registry()?;
        Ok(lighthouse_rpc::start(
            &in_process,
            &self.config,
            &self.root,
            &self.store,
            &search,
            options,
        )?)
    }

    /// A registry of the bundled and local plugins and the `started` ones; no
    /// process starts.
    pub fn registry_from(&self, started: &Started) -> Result<Registry> {
        let mut registry = self.in_process_registry()?;
        started.register(&mut registry)?;
        Ok(registry)
    }

    /// An engine over `root` with `registry`, `config` and `catalog`, that
    /// runs the models the project's providers name.
    pub fn engine_with(
        &self,
        registry: impl Into<Arc<Registry>>,
        config: Config,
        catalog: &Catalog,
        root: &Path,
    ) -> Result<Engine> {
        let policy = self.config.sandbox().clone();
        let cel = self.comp.cel().clone();
        let commands_root = self.root.clone();
        let commands: CommandModels = Arc::new(move |name, model, provider| {
            CommandModel::new(
                &cel,
                &commands_root,
                name,
                model,
                provider,
                &policy,
                |name| env::var(name).ok(),
            )
            .map(|command| Box::new(command) as Box<dyn ModelClient>)
        });
        let engine = Engine::new(registry, config, catalog, root)?.with_commands(commands);
        Ok(match attribute_deadline()? {
            Some(deadline) => engine.with_attribute_deadline(deadline),
            None => engine,
        })
    }

    /// Which rules of a catalog order declarations.
    pub(crate) fn orders(&self) -> Orders {
        let cel = self.comp.cel().clone();
        Arc::new(move |rule| {
            lighthouse_logic::decidability(&cel, rule).decidability
                == lighthouse_logic::Decidability::Order
        })
    }

    /// The engine of the project with its plugins started, and what starting
    /// them had to say. It runs the models the project's providers name.
    pub fn engine(&self) -> Result<(Engine, Vec<String>)> {
        let (engine, notices, _) = self.engine_kept(None)?;
        Ok((engine, notices))
    }

    /// Like [`engine`](Self::engine), keeping what the plugins answered to
    /// `initialize` in `cache` (see [`start_plugins`](Self::start_plugins)): a
    /// plugin that no file of the run needs is not started. The plugins come
    /// with it, so that a host that serves run after run can start again
    /// one that crashed.
    pub fn engine_kept(&self, cache: Option<&Path>) -> Result<(Engine, Vec<String>, Started)> {
        let sandbox = self.config.sandbox().clone();
        let options = StartOptions {
            cache,
            ..StartOptions::default()
        };
        let started = self.start_plugins(&options)?;
        let registry = self.registry_from(&started)?;
        self.require_packs(true, |pack| registry.has_plugin(pack))?;
        let config = self.enabled_in(&registry);
        let engine = self
            .engine_with(registry, config, &self.catalog, &self.root)?
            .with_incomplete(started.registered.incomplete.clone())
            .with_contradictions(ContradictionSearch::new(
                Arc::clone(&self.catalog),
                self.orders(),
            ));
        let listed = permitted(&self.config, &self.catalog, &|id| engine.active(id))?;
        let mut notices = started.registered.notices.clone();
        if !sandbox.enabled {
            notices.push(SANDBOX_OFF.to_owned());
        }
        notices.extend(listed.notices);
        Ok((engine, notices, started))
    }

    /// The configuration with every plugin of `registry` enabled: those the
    /// project lists, and those that need no listing (the bundled ones, the
    /// project's own rules, the packs of the plugins it lists).
    pub(crate) fn enabled_in(&self, registry: &Registry) -> Config {
        self.config
            .clone()
            .enabling(registry.manifests().iter().map(|m| m.id.as_str()))
    }

    /// Fails when the configuration names a pack that `provided` does not
    /// know, in `extends` and, with `rules`, in `rules` too, and says which
    /// plugin provides it.
    pub(crate) fn require_packs(&self, rules: bool, provided: impl Fn(&str) -> bool) -> Result<()> {
        let configured = self.config.configured().map(|(id, _)| id);
        let named = self
            .config
            .extends()
            .iter()
            .map(String::as_str)
            .chain(configured.filter(|_| rules));
        for name in named {
            let Some((pack, _)) = name.split_once('/') else {
                continue;
            };
            if provided(pack) || self.catalog.projects().get(name).is_some() {
                continue;
            }
            return Err(self.missing_pack(name, pack).into());
        }
        Ok(())
    }

    /// Why `name` of the pack `pack` cannot be resolved: the plugin that
    /// provides the pack is not listed.
    pub(crate) fn missing_pack(&self, name: &str, pack: &str) -> String {
        let plugin = lighthouse_rpc::plugin_of_pack(pack, &self.plugin_dirs());
        format!("`{name}`: pack `{pack}` comes from plugin `{plugin}`; add it to `plugins`")
    }

    /// Fails when `extends` names a pack the shipped catalog lacks.
    pub(crate) fn require_extended_packs(&self) -> Result<()> {
        self.require_packs(false, |pack| {
            pack == LOCAL_PACK || self.base.packs().iter().any(|p| p.id == pack)
        })
    }

    /// The same project with another local layer, such as a candidate that
    /// has not been written yet. Fails when the layer does not stack on the
    /// bundled one.
    pub(crate) fn with_local(&self, local: Option<Catalog>) -> Result<Self> {
        Ok(Self {
            catalog: Arc::new(layered(&self.base, local.as_ref())?),
            local,
            ..self.clone()
        })
    }

    /// Plugins that run in this process only: the bundled ones and the local
    /// rules. Nothing is started, so it is cheap and cannot fail on a
    /// language plugin.
    pub fn in_process_registry(&self) -> Result<Registry> {
        let mut registry = self.bare_registry()?;
        if self.local.is_some() {
            lighthouse_checks::with_local(&self.comp, &mut registry, &self.catalog)?;
        }
        Ok(registry)
    }

    /// The registry of the bundled and listed checks alone: without the
    /// project's local rules.
    pub(crate) fn bare_registry(&self) -> Result<Registry> {
        Ok(
            lighthouse_checks::registry_of(&self.comp, &self.base, crate::libraries()?)
                .map_err(|e| e.to_string())?,
        )
    }

    /// How long signals are kept, in seconds.
    pub(crate) fn retention(&self) -> u64 {
        self.config.signals().retention().as_secs()
    }

    /// Whether the agent hears about signals.
    pub fn surfaces(&self) -> bool {
        self.config.signals().surface() == Surface::On
    }
}

/// The project root as commands that need no plugins see it: the current
/// directory when `config` names the project file, else the directory of the
/// `lighthouse.toml` found upward from it, else the current directory. Nothing
/// of the project is loaded, so a broken rule or catalog cannot get in
/// the way.
pub fn project_root(config: Option<&Path>) -> Result<PathBuf> {
    let here = env::current_dir()?;
    if config.is_some() {
        return Ok(here);
    }
    let found = here.ancestors().find(|dir| Config::file_in(dir).is_some());
    Ok(found.map_or(here.clone(), Path::to_owned))
}

/// The configuration file in `root`, if it has one.
pub fn config_file(root: &Path) -> Option<PathBuf> {
    Config::file_in(root)
}

/// The catalog of the project at `root`: the bundled one with the packs of the
/// plugins its configuration lists, and the project's layer on top. When the
/// configuration does not load, the bundled one with the project's layer. Fails
/// when the project's layer is broken.
pub fn catalog_at(root: &Path, user: &User) -> Result<Catalog> {
    let comp = crate::compose()?;
    let local = load_local(root, comp.cel())?;
    if let Ok(Some(session)) = Session::find_in(root, user)
        && session.root == root
    {
        return Ok((*session.catalog).clone());
    }
    layered(comp.bundled()?, local.as_ref())
}

/// The bundled catalog with the catalogs `plugins` ship added.
pub(crate) fn shipped(comp: &Composition, plugins: &[Found]) -> Result<Catalog> {
    let mut files = Files::new();
    for plugin in plugins {
        let Some(dir) = plugin.catalog_dir() else {
            continue;
        };
        for (path, text) in Catalog::read_files(&dir)? {
            if files.insert(path.clone(), text).is_some() {
                return Err(format!(
                    "plugin `{}`: catalog file `{path}` is also in the catalog of another plugin",
                    plugin.id()
                )
                .into());
            }
        }
    }
    if files.is_empty() {
        return Ok(comp.bundled()?.clone());
    }
    Ok(comp.bundled()?.with(files, comp.cel())?)
}

/// The bundled catalog with the catalogs of the plugins found in
/// `<root>/plugins` that the binary does not embed: what the docs of a repository
/// that develops plugins are generated from, with the composition whose
/// registry holds the natives their manifests declare.
pub(crate) fn repository_catalog(
    comp: &Composition,
    root: &Path,
) -> Result<(Catalog, Composition)> {
    let bundled = lighthouse_checks::ids(comp, &crate::libraries()?)?;
    let mut found = lighthouse_rpc::discover(&[root.join("plugins")])?.found;
    let comp = comp.with_natives(natives(&found)?)?;
    found.retain(|plugin| !bundled.iter().any(|id| id == plugin.id()));
    Ok((shipped(&comp, &found)?, comp))
}

/// What is wrong with each plugin `config` lists that is one of `bundled`.
pub(crate) fn listed_bundled(config: &Config, bundled: &[String]) -> impl Iterator<Item = String> {
    config
        .plugins()
        .iter()
        .filter(|plugin| bundled.contains(&plugin.id))
        .map(|plugin| {
            format!(
                "plugin `{}` is bundled: remove it from `plugins`",
                plugin.id
            )
        })
}

/// The projects of `catalog` with those of the `local` layer.
pub(crate) fn projects_over(catalog: &Catalog, local: Option<&Catalog>) -> Result<Projects> {
    let under = catalog.projects();
    Ok(match local {
        Some(local) => under.with(local.projects())?,
        None => under.clone(),
    })
}

/// What `own` lists, itself or by a project it extends: the plugins, found
/// from `root` and in `search`, and what `load` makes of them, which also says
/// what projects there are with them. The plugins an
/// extended project lists are plugins of this one, and the catalogs they ship
/// may hold projects that list more: go on until the listing no longer grows.
pub(crate) fn settled<T>(
    own: &Config,
    projects: &Projects,
    (root, search): (&Path, &[PathBuf]),
    load: impl Fn(&[Found]) -> Result<(Projects, T)>,
) -> Result<(Config, Vec<Found>, T)> {
    let mut config = inheriting(own, projects);
    loop {
        let listed = lighthouse_rpc::listed(&config, root, search)?.found;
        let (projects, made) = load(&listed)?;
        let next = inheriting(own, &projects);
        if next.plugins() == config.plugins() {
            return Ok((config, listed, made));
        }
        config = next;
    }
}

/// The natives the manifests of `plugins` declare, in their order.
pub(crate) fn natives(plugins: &[Found]) -> Result<Vec<Native>> {
    let mut natives = Vec::new();
    for plugin in plugins {
        natives.extend(plugin.resource.spec.natives(plugin.id())?);
    }
    Ok(natives)
}

fn layered(base: &Catalog, local: Option<&Catalog>) -> Result<Catalog> {
    match local {
        Some(local) => Ok(Catalog::overlay(base, local)?),
        None => Ok(base.clone()),
    }
}

/// The files inside the project that the programs it would run name: the
/// programs of the fix verification of its configuration, its command model
/// providers, the listed plugins, and the command fixes and command checks of
/// its own rules. A program outside the project names no file; the programs of
/// a plugin's catalog are not among them.
/// The warm cache reads these back, so a change to one reloads the project.
fn program_files(
    config: &Config,
    local: Option<&Catalog>,
    root: &Path,
    listed: &[Found],
) -> Vec<PathBuf> {
    let mut argv: Vec<Vec<String>> = config
        .fix()
        .verify
        .iter()
        .map(|program| program.command.clone())
        .collect();
    argv.extend(listed.iter().map(|found| {
        // A `path` entry is relative to the root as it was given: its program
        // is named from where the directory really is.
        let dir = found
            .dir
            .canonicalize()
            .unwrap_or_else(|_| found.dir.clone());
        Found {
            dir,
            ..found.clone()
        }
        .argv()
    }));
    for provider in config.providers().values() {
        if let lighthouse_spec::ModelProvider::Command { program, .. } = provider {
            argv.push(program.command.clone());
        }
    }
    for rule in local.iter().flat_map(|local| local.rules()) {
        let checks = rule.checks().filter_map(|check| check.kind.program());
        let fixes = rule.fixes().filter_map(|fix| fix.kind.program());
        for program in checks.chain(fixes) {
            argv.push(program.command.clone());
        }
    }
    let root = root.canonicalize().ok();
    let mut files = Vec::new();
    for command in &argv {
        for (at, arg) in command.iter().enumerate() {
            let named = root.as_deref().and_then(|r| {
                if at == 0 {
                    inside(r, arg)
                } else {
                    in_project(r, arg)
                }
            });
            files.extend(named);
        }
    }
    files.sort();
    files.dedup();
    files
}

/// The file `program` names when it lies inside `root`: a path relative to it
/// or absolute, or a bare name found in a `PATH` directory inside it.
fn inside(root: &Path, program: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH");
    lighthouse_process::which(program, root, path.as_deref())
        .filter_map(|found| found.canonicalize().ok())
        .find(|found| found.starts_with(root))
}

/// The file `arg` names when it is a path inside `root`, relative to it or
/// absolute.
fn in_project(root: &Path, arg: &str) -> Option<PathBuf> {
    if arg.starts_with('-') || arg.starts_with('{') {
        return None;
    }
    root.join(arg)
        .canonicalize()
        .ok()
        .filter(|p| p.starts_with(root) && p.is_file())
}

/// `config` with what the `projects` it extends bring; as it is when they
/// cannot be resolved, which the run then reports.
fn inheriting(config: &Config, projects: &Projects) -> Config {
    config
        .inheriting(projects)
        .unwrap_or_else(|_| config.clone())
}

/// How long one attribute may take in one file, when
/// `LIGHTHOUSE_ATTRIBUTE_DEADLINE` (seconds) says.
fn attribute_deadline() -> Result<Option<std::time::Duration>> {
    const NAME: &str = "LIGHTHOUSE_ATTRIBUTE_DEADLINE";
    match std::env::var(NAME) {
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(e) => Err(invalid(NAME, e.to_string()).into()),
        Ok(value) => value
            .parse::<f64>()
            .ok()
            .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
            .map(|seconds| Some(std::time::Duration::from_secs_f64(seconds)))
            .ok_or_else(|| invalid(NAME, format!("`{value}` is no number of seconds")).into()),
    }
}

fn invalid(name: &str, message: String) -> lighthouse_model::Error {
    lighthouse_model::Error::Invalid {
        path: name.to_owned(),
        message,
    }
}
