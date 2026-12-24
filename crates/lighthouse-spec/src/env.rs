//! The CEL environment of the tool: the standard library of CEL with the
//! extensions `cel` ships (strings, lists, math, base64 encoders) and the
//! optional syntax, exactly as that crate provides them, and the edit
//! constructors of a fix, plus the libraries the plugins register. The
//! composition root builds one [`Env`] and hands it to everything that
//! compiles or runs an expression: the catalog, the checks, the fixes, the
//! variables and the event mappings of the providers.

use std::{
    collections::{BTreeSet, HashMap},
    fmt,
    ops::Deref,
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

use cel::{Context, DeclarationError, Program, extensions};

use crate::{REQUEST, RootReads, VARIABLES, program_identifiers, root_reads};

/// The namespaces of the functions the `cel` crate ships (`lists.range`,
/// `math.greatest`, ...). The libraries a plugin registers add their own.
const NAMESPACES: [&str; 7] = [
    "lists", "math", "strings", "base64", "optional", "sets", "encoders",
];

/// An extension of the `cel` crate, as it installs itself.
type Extension = fn(&mut cel::Env) -> Result<(), DeclarationError>;

struct Inner {
    env: Arc<cel::Env>,
    namespaces: BTreeSet<String>,
    natives: Vec<crate::Native>,
    compiled: Arc<Mutex<Programs>>,
}

/// One CEL environment, with what is derived from it: the namespaces of its
/// functions and the programs compiled in it. Clones share all of it.
#[derive(Clone)]
pub struct Env(Arc<Inner>);

type Programs = HashMap<String, Result<Arc<SharedProgram>, String>>;

/// A program compiled once, with what it reads: found when first asked for
/// and kept with it, for whoever shares the program asks the same.
#[derive(Debug)]
pub struct SharedProgram {
    program: Program,
    identifiers: OnceLock<BTreeSet<String>>,
    variables: OnceLock<RootReads>,
    request: OnceLock<RootReads>,
}

impl SharedProgram {
    /// [`program_identifiers`] of the program.
    pub fn identifiers(&self) -> &BTreeSet<String> {
        self.identifiers
            .get_or_init(|| program_identifiers(&self.program))
    }

    /// What the program reads of `variables`.
    pub fn variables(&self) -> &RootReads {
        self.variables
            .get_or_init(|| root_reads(&self.program, VARIABLES))
    }

    /// What the program reads of `request`.
    pub fn request(&self) -> &RootReads {
        self.request
            .get_or_init(|| root_reads(&self.program, REQUEST))
    }
}

impl Deref for SharedProgram {
    type Target = Program;

    fn deref(&self) -> &Program {
        &self.program
    }
}

impl Env {
    /// The environment `env`, whose libraries added the functions of
    /// `namespaces`.
    pub fn new(env: cel::Env, namespaces: impl IntoIterator<Item = String>) -> Self {
        Self(Arc::new(Inner {
            env: Arc::new(env),
            namespaces: namespaces.into_iter().collect(),
            natives: Vec::new(),
            compiled: Arc::default(),
        }))
    }

    /// The environment with the natives the host and the providers observe:
    /// the registry's side of what a rule reads, checked against when a
    /// catalog is loaded.
    #[must_use]
    pub fn with_natives(self, natives: Vec<crate::Native>) -> Self {
        Self(Arc::new(Inner {
            env: self.0.env.clone(),
            namespaces: self.0.namespaces.clone(),
            natives,
            // A program depends on the environment alone, not on the natives.
            compiled: self.0.compiled.clone(),
        }))
    }

    /// The natives of the registry.
    pub fn natives(&self) -> &[crate::Native] {
        &self.0.natives
    }

    /// The environment of the `cel` crate alone, with no library.
    pub fn standard() -> Result<Self, String> {
        Ok(Self::new(base()?, []))
    }

    /// The environment itself.
    pub fn environment(&self) -> Arc<cel::Env> {
        self.0.env.clone()
    }

    /// A context of the environment, to add variables and functions to.
    pub fn context(&self) -> Context<'static, 'static> {
        Context::with_env(self.environment())
    }

    /// `source` compiled in the environment.
    pub fn compile(&self, source: &str) -> Result<Program, String> {
        self.environment()
            .compile(source)
            .map_err(|e| e.to_string())
    }

    /// `source` compiled in the environment, once: the same program is shared
    /// by whoever asks for it again. The variables of a pack are named by many
    /// rules, and each is read when the catalog is validated, built into a
    /// rule and built into a fixer.
    pub fn compile_shared(&self, source: &str) -> Result<Arc<SharedProgram>, String> {
        if let Some(found) = self.compiled().get(source) {
            return found.clone();
        }
        let made = self.compile(source).map(|program| {
            Arc::new(SharedProgram {
                program,
                identifiers: OnceLock::new(),
                variables: OnceLock::new(),
                request: OnceLock::new(),
            })
        });
        // Another thread may have compiled it meanwhile: the first one stays.
        self.compiled()
            .entry(source.to_owned())
            .or_insert(made)
            .clone()
    }

    /// Whether `name` is the namespace of functions (`regex` of
    /// `regex.extract`), as the `cel` crate or a library has them.
    pub fn is_namespace(&self, name: &str) -> bool {
        NAMESPACES.contains(&name) || self.0.namespaces.contains(name)
    }

    fn compiled(&self) -> std::sync::MutexGuard<'_, Programs> {
        self.0
            .compiled
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

impl fmt::Debug for Env {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Env")
            .field("namespaces", &self.0.namespaces)
            .finish_non_exhaustive()
    }
}

/// The environment without any library: the `cel` crate's standard library
/// and extensions as shipped, and the edit constructors of a fix. The
/// composition root registers the libraries of its plugins into it and builds
/// the [`Env`] with [`Env::new`]; spec never knows a library.
pub fn base() -> Result<cel::Env, String> {
    let mut env = cel::Env::stdlib();
    let installed: [(&str, Extension); 4] = [
        ("strings", extensions::strings),
        ("lists", extensions::lists),
        ("math", extensions::math),
        ("encoders", extensions::encoders),
    ];
    for (name, install) in installed {
        env.add_extension(install)
            .map_err(|e| format!("the CEL `{name}` extension: {e}"))?;
    }
    crate::edit::install(&mut env).map_err(|e| format!("the CEL edit constructors: {e}"))?;
    Ok(env)
}
