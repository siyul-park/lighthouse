//! The composition of the CEL environment: the libraries of the bundled
//! plugins registered into the `cel` crate's standard environment, and the
//! function catalog they declare, which the load-time check of the functions a
//! rule calls, the revision of a check and the generated docs read. The
//! composition root builds one [`Composition`] and passes it to everything
//! that compiles or runs an expression; nothing keeps it in a global.

use std::{
    collections::BTreeSet,
    sync::{Arc, OnceLock},
};

use lighthouse_plugin::{Function, Registry};
use lighthouse_spec::{Catalog, Env};

use crate::Error;

/// The environment of the bundled libraries and the catalog of their
/// functions. Clones share both.
#[derive(Clone)]
pub struct Composition {
    cel: Env,
    functions: Arc<[Entry]>,
    bundled: Arc<OnceLock<Result<Catalog, String>>>,
    built_in: bool,
}

impl Composition {
    /// The environment.
    pub fn cel(&self) -> &Env {
        &self.cel
    }

    /// The catalog compiled into the binary, validated against the
    /// environment once: made with a built-in composition, on first use for
    /// the others.
    pub fn bundled(&self) -> Result<&Catalog, Error> {
        self.bundled
            .get_or_init(|| Catalog::embedded(&self.cel).map_err(|e| e.to_string()))
            .as_ref()
            .map_err(|why| Error::invalid("the bundled catalog", why.as_str()))
    }

    /// This composition with the natives `extra` declares added to the registry,
    /// those of the plugins a project lists. A native two sources declare with
    /// one schema is held once; with two schemas it is an error that names both
    /// sources.
    pub fn with_natives(&self, extra: Vec<lighthouse_spec::Native>) -> Result<Self, String> {
        let mut natives = self.cel.natives().to_vec();
        for native in extra {
            let held = natives
                .iter()
                .find(|n| n.subject == native.subject && n.field == native.field);
            match held {
                None => natives.push(native),
                Some(held) if held.schema == native.schema && held.version == native.version => {}
                Some(held) => {
                    return Err(format!(
                        "the native `{}` of `{:?}` is declared by {} and by {} with different schemas",
                        native.field,
                        native.subject,
                        source(&held.by),
                        source(&native.by)
                    ));
                }
            }
        }
        Ok(Self {
            cel: self.cel.clone().with_natives(natives),
            functions: Arc::clone(&self.functions),
            bundled: Arc::clone(&self.bundled),
            built_in: self.built_in,
        })
    }

    /// The function catalog of the libraries, sorted by name.
    pub fn functions(&self) -> &[Entry] {
        &self.functions
    }

    /// Whether this was composed from the bundled library registry and can
    /// therefore build the matching bundled plugin registry.
    pub(crate) fn is_built_in(&self) -> bool {
        self.built_in
    }
}

/// A function of the catalog with the library that provides it.
#[derive(Debug, Clone)]
pub struct Entry {
    pub library: String,
    pub version: String,
    pub function: Function,
}
/// The composition of the bundled libraries, which the composition root
/// registers in `libraries`: what every entry point builds before it reads a
/// rule.
pub fn compose(libraries: &Registry) -> Result<Composition, String> {
    compose_with(libraries, true)
}

/// The composition of the libraries `registry` holds.
pub fn compose_from(registry: &Registry) -> Result<Composition, String> {
    compose_with(registry, false)
}

fn compose_with(registry: &Registry, built_in: bool) -> Result<Composition, String> {
    let mut env = lighthouse_spec::base()?;
    for library in registry.cel().libraries() {
        let id = &library.manifest().id;
        library
            .register(&mut env)
            .map_err(|e| format!("CEL library `{id}`: {e}"))?;
    }
    let functions: Vec<Entry> = registry
        .cel()
        .functions()
        .into_iter()
        .map(|c| Entry {
            library: c.library.to_owned(),
            version: c.version.to_owned(),
            function: c.function.clone(),
        })
        .collect();
    let namespaces: BTreeSet<String> = functions
        .iter()
        .filter_map(|e| e.function.namespace().map(str::to_owned))
        .collect();
    let composition = Composition {
        cel: Env::new(env, namespaces).with_natives(crate::native::host()),
        functions: functions.into(),
        bundled: Arc::default(),
        built_in,
    };
    // Made here, before any pool runs: the catalog is made on rayon, so a
    // worker that made it on demand while others waited for it could steal
    // a job that waits for it too, and wait for itself.
    if built_in {
        composition.bundled().map_err(|e| e.to_string())?;
    }
    Ok(composition)
}

/// Who declares a native, as a message names it.
fn source(by: &lighthouse_spec::Observer) -> String {
    match by {
        lighthouse_spec::Observer::Host => "the host".to_owned(),
        lighthouse_spec::Observer::Provider(plugin) => format!("plugin `{plugin}`"),
    }
}
