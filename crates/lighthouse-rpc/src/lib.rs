//! The adapter that makes a plugin process a `Plugin`: it starts the process
//! and converts the wire types to the core ones. It does not depend on the
//! engine.

mod agent;
mod attributes;
mod client;
mod command;
mod comments;
mod convert;
mod error;
mod events;
mod kept;
mod manifest;
mod model;
mod plugin;
mod regions;
mod shell;
mod stamp;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Duration,
};

use lighthouse_model::Incomplete;
use lighthouse_plugin::{Plugin, Registry};
use lighthouse_spec::{Config, PluginRef};
use thiserror::Error;

pub use command::CommandModel;
pub use error::Error;
pub(crate) use manifest::Discovered;
pub use manifest::{FILE_NAME, Found, PluginSpec, Provides, discover, load, search_dirs};
pub use plugin::{RpcPlugin, StartOptions};

/// Per-request limit unless the plugin entry sets `timeout`; generous because
/// a first index may build a cold cache.
const PLUGIN_TIMEOUT: Duration = Duration::from_secs(600);

/// A listed plugin whose handshake failed: registered without languages so the
/// configuration stays valid, while its incomplete part is reported as incomplete.
struct Unavailable(
    lighthouse_plugin::PluginManifest,
    Vec<String>,
    lighthouse_model::GeneratedSpec,
);

impl Plugin for Unavailable {
    fn manifest(&self) -> &lighthouse_plugin::PluginManifest {
        &self.0
    }

    fn ignores(&self) -> Vec<String> {
        self.1.clone()
    }

    fn generated(&self) -> lighthouse_model::GeneratedSpec {
        self.2.clone()
    }
}

/// The listed plugins as [`start`] left them: running processes and the ones
/// that did not come up. Any number of registries can be built from it
/// ([`Started::register`]); they all share the one process of each plugin, and
/// the processes end when this does.
pub struct Started {
    entries: Vec<Entry>,
    /// What starting them left for the run to report.
    pub registered: Registered,
}

enum Entry {
    Running(Box<RpcPlugin>),
    Gone(Unavailable),
}

impl Started {
    /// Makes every plugin whose process is gone start again at its next
    /// request. A plugin that never came up stays unavailable.
    pub fn revive(&self) {
        for entry in &self.entries {
            if let Entry::Running(plugin) = entry {
                plugin.revive();
            }
        }
    }

    /// Puts the started plugins into `registry`. No process starts. A plugin
    /// whose id `registry` already holds is an error.
    pub fn register(&self, registry: &mut Registry) -> Result<(), Error> {
        for entry in &self.entries {
            let plugin: &dyn Plugin = match entry {
                Entry::Running(plugin) => plugin.as_ref(),
                Entry::Gone(gone) => gone,
            };
            registry.register(plugin).map_err(|e| Error::Plugin {
                id: plugin.manifest().id.clone(),
                reason: e.to_string(),
            })?;
        }
        Ok(())
    }
}

/// What registering external plugins left for the run to report.
#[derive(Debug, Default)]
pub struct Registered {
    /// Ignored broken manifests and what unavailable plugins wrote to stderr.
    pub notices: Vec<String>,
    /// One entry per listed plugin that started but failed its handshake; pass
    /// to the engine so the run is reported incomplete.
    pub incomplete: Vec<Incomplete>,
}

/// The JSON Schema of the kinds this crate defines.
pub fn descriptors() -> Vec<lighthouse_model::Schema> {
    vec![lighthouse_model::Schema::new::<PluginSpec>()]
}

/// Starts every plugin listed in `config` that is not already registered and
/// registers it: [`start`] and [`Started::register`] in one step, for a run
/// that needs one registry. See [`start`] for what is started and what is an
/// error.
pub fn register(
    registry: &mut Registry,
    config: &Config,
    root: &Path,
    store: &Path,
    search: &[PathBuf],
) -> Result<Registered, Error> {
    let started = start(
        registry,
        config,
        root,
        store,
        search,
        &StartOptions::default(),
    )?;
    started.register(registry)?;
    Ok(started.registered)
}

/// Starts every plugin listed in `config` that `registry` does not already
/// hold, once. An entry with `path` uses that directory (relative to `root`);
/// other ids are looked up in `search`. An id provided by more than one place,
/// a registered in-process plugin included, is an error, as are a protocol
/// version or identity mismatch and a missing binary. A process that starts
/// but crashes, times out or answers badly during `initialize` is reported as
/// incomplete instead. Ids found nowhere are left for the engine to report as
/// unknown. Manifests of unlisted plugins are never started and, when broken,
/// ignored. A plugin that provides models is started in `store`, the root of
/// the datasets and models, which is `root` unless a run spans several
/// projects; any other plugin is started in `root`.
///
/// With a cache directory in `options`, what a plugin answered to
/// `initialize` is kept there by build of the plugin, and a plugin with a kept
/// answer is not started here: its process starts when its first request is
/// made, so a run that never needs a plugin never starts it. Every plugin
/// process has the environment the listed manifests declare ([`plugin_env`])
/// and then the one in `options`.
pub fn start(
    registry: &Registry,
    config: &Config,
    root: &Path,
    store: &Path,
    search: &[PathBuf],
    options: &StartOptions<'_>,
) -> Result<Started, Error> {
    let listed = listed(config, root, search)?;
    let mut registered = Registered {
        notices: listed
            .broken
            .iter()
            .map(|broken| format!("ignored plugin manifest: {broken}"))
            .collect(),
        incomplete: Vec::new(),
    };
    let env = [plugin_env(&listed.found)?, options.env.to_vec()].concat();
    let options = &StartOptions {
        env: &env,
        ..*options
    };
    let mut entries = Vec::new();
    for one in &listed.found {
        let id = one.id();
        if registry.has_plugin(id) {
            return Err(Error::Conflict {
                id: id.to_owned(),
                places: vec!["built in".to_owned(), one.dir.display().to_string()],
            });
        }
        let timeout = config
            .plugins()
            .iter()
            .find(|plugin| plugin.id == id)
            .and_then(PluginRef::timeout)
            .unwrap_or(PLUGIN_TIMEOUT);
        let at = if one.resource.spec.provides.models.is_empty() {
            root
        } else {
            store
        };
        match RpcPlugin::connect(one, at, timeout, options) {
            Ok(plugin) => entries.push(Entry::Running(Box::new(
                plugin.confined(config.sandbox(), root),
            ))),
            Err(Error::Unavailable {
                id,
                reason,
                notices,
            }) => {
                registered.notices.extend(notices);
                registered.incomplete.push(Incomplete::new(
                    None,
                    format!(
                        "plugin `{id}` is unavailable, its files fall back to plain text: {reason}"
                    ),
                ));
                entries.push(Entry::Gone(Unavailable(
                    lighthouse_plugin::PluginManifest {
                        id: one.id().to_owned(),
                        version: one.resource.spec.version.clone(),
                    },
                    one.resource.spec.ignores.clone(),
                    one.resource.spec.generated.clone(),
                )));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(Started {
        entries,
        registered,
    })
}

/// The manifests of the listed plugins, in listing order, with no process
/// started: what a project takes from a plugin before, or without, running
/// it. An entry with `path` uses that directory (relative to `root`); other
/// ids are looked up in `search`, and one found nowhere is left out, for the
/// engine to report as unknown. An id found in two places is an error, as is
/// a broken manifest of a listed plugin where it is looked for; the other
/// broken manifests are in `broken`, for the run to mention.
pub fn listed(config: &Config, root: &Path, search: &[PathBuf]) -> Result<Discovered, Error> {
    let discovered = discover(search)?;
    let searched = |id: &str| {
        let mut plugins = config.plugins().iter();
        plugins.any(|plugin| plugin.path.is_none() && plugin.id == id)
    };
    let mut ignored = Vec::new();
    for broken in discovered.broken {
        match &broken {
            Error::Manifest { path, .. } | Error::Io { path, .. }
                if path
                    .parent()
                    .and_then(Path::file_name)
                    .is_some_and(|name| searched(&name.to_string_lossy())) =>
            {
                return Err(broken);
            }
            _ => ignored.push(broken),
        }
    }
    let mut found = Vec::new();
    for plugin in config.plugins() {
        found.extend(choose(plugin, &discovered.found, root)?);
    }
    Ok(Discovered {
        found,
        broken: ignored,
    })
}

/// The plugin that provides the pack `pack`, for the message of a config that
/// uses a pack whose plugin is not listed: the one of the search locations
/// whose catalog holds the pack, else the plugin of the language, which is
/// named `lang-<pack>`.
pub fn plugin_of_pack(pack: &str, search: &[PathBuf]) -> String {
    let holds = |dir: PathBuf| dir.join(pack).join("pack.yaml").is_file();
    discover(search)
        .map(|discovered| discovered.found)
        .unwrap_or_default()
        .iter()
        .find(|one| one.catalog_dir().is_some_and(holds))
        .map_or_else(|| format!("lang-{pack}"), |one| one.id().to_owned())
}

/// The variables the plugins `listed` declare for every program and plugin
/// process, by name. A
/// name two plugins declare with two values, or one a plugin may not declare,
/// is an error that names the plugins.
pub fn plugin_env(listed: &[Found]) -> Result<Vec<(String, String)>, Error> {
    let mut vars: BTreeMap<&str, (&str, &str)> = BTreeMap::new();
    for plugin in listed {
        let id = plugin.id();
        let failed = |reason: String| Error::Plugin {
            id: id.to_owned(),
            reason,
        };
        for (name, value) in &plugin.resource.spec.env {
            if let Some(reason) = lighthouse_process::plugin_env_problem(name) {
                return Err(failed(format!("`env`: {reason}")));
            }
            let (first, other) = vars.entry(name).or_insert((id, value));
            if other != value {
                return Err(failed(format!(
                    "`env` gives `{name}` a value other than the one of plugin `{first}`"
                )));
            }
        }
    }
    Ok(vars
        .into_iter()
        .map(|(name, (_, value))| (name.to_owned(), value.to_owned()))
        .collect())
}

/// The manifest that provides the listed plugin, if one does: its `path`
/// entry, else the discovered match. More than one match is a conflict.
fn choose(listed: &PluginRef, found: &[Found], root: &Path) -> Result<Option<Found>, Error> {
    let id = listed.id.as_str();
    if let Some(path) = &listed.path {
        let dir = root.join(path);
        let one = load(&dir)?;
        if one.id() != id {
            return Err(Error::IdMismatch {
                id: id.to_owned(),
                found: one.id().to_owned(),
                dir,
            });
        }
        return Ok(Some(one));
    }
    let matches: Vec<&Found> = found.iter().filter(|one| one.id() == id).collect();
    if matches.len() > 1 {
        return Err(Error::Conflict {
            id: id.to_owned(),
            places: matches
                .iter()
                .map(|f| f.dir.display().to_string())
                .collect(),
        });
    }
    Ok(matches.first().map(|&one| one.clone()))
}
