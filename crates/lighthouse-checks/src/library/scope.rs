//! The variables of CEL read in place while judgments run: the `params`, the
//! `request`, the variables found when first read, and the `object`. What a
//! file's judgments share is held once ([`FileScope`]); what only one node
//! reads is found for it ([`NodeScope`]). A check, a fix and an attribute
//! block are judged through the same two.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

use cel::{
    ExecutionError,
    common::value::{CowVal, Val},
    context::VariableResolver,
};
use lighthouse_spec::{OBJECT, PARAMS, REQUEST, VARIABLES};
use serde_json::{Map, Value};

use super::Variables;
use crate::{
    eval::{Var, cel_var, to_json},
    views::{Fields, Request, View},
};

/// The variables of one judgment: the node judged, if any, and the variables
/// that read it, found when first read; the rest is the file's.
pub(crate) struct NodeScope<'a> {
    file: &'a FileScope<'a>,
    /// The node, under the name `object`.
    object: Option<&'a dyn Val>,
    /// The request of a node in a module: the file's, with the module.
    request: Option<Request>,
    own: Vec<OnceLock<Found>>,
    /// Why a variable of this node could not be found: another node's failure
    /// is not this one's.
    failed: OnceLock<String>,
}

impl<'a> NodeScope<'a> {
    pub(crate) fn new(file: &'a FileScope<'a>, object: Option<&'a dyn Val>) -> Self {
        Self {
            file,
            object,
            request: None,
            own: file
                .variables
                .values
                .iter()
                .map(|_| OnceLock::new())
                .collect(),
            failed: OnceLock::new(),
        }
    }

    /// The node is in `module`, when it has one: `request.module` is that.
    #[must_use]
    pub(crate) fn in_module(mut self, module: Option<Var>) -> Self {
        self.request = module.map(|module| self.file.request.in_module(module));
        self
    }

    /// Why a variable could not be found for the node or for its file, if one
    /// could not.
    pub(crate) fn failure(&self) -> Option<&str> {
        self.failed
            .get()
            .map(String::as_str)
            .or_else(|| self.file.failure())
    }

    /// The variable `name`: one the file does not hold is found here, when
    /// first read.
    pub(crate) fn variable(&self, name: &str) -> Result<&(dyn Val + 'static), ExecutionError> {
        let variables = self.file.variables;
        let at = variables
            .index(name)
            .filter(|at| variables.used[*at] && !self.file.held[*at]);
        match at {
            Some(at) => found(
                self.own[at].get_or_init(|| {
                    compute(
                        variables,
                        at,
                        self,
                        &self.failed,
                        self.file.request.language(),
                    )
                }),
                name,
                variables,
            ),
            None => self.file.variable(name),
        }
    }
}

impl VariableResolver for NodeScope<'_> {
    fn resolve<'b>(&'b self, variable: &str) -> Option<CowVal<'b, 'b>> {
        match variable {
            OBJECT => self.object.map(CowVal::Borrowed),
            VARIABLES => Some(CowVal::owned(View(NodeVariables(self)))),
            REQUEST if let Some(request) = &self.request => Some(CowVal::Borrowed(request)),
            _ => match named(variable) {
                Some(name) => self.variable(name).ok().map(CowVal::Borrowed),
                None => self.file.resolve(variable),
            },
        }
    }
}

/// `variables` while a node is judged.
#[derive(Clone, Copy)]
struct NodeVariables<'s, 'a>(&'s NodeScope<'a>);

impl Fields for NodeVariables<'_, '_> {
    fn field(&self, name: &str) -> Result<&(dyn Val + 'static), ExecutionError> {
        self.0.variable(name)
    }
}

/// The values of one file that all its judgments read without holding a copy
/// each: the `params`, the `request` (with the file as a value, for
/// expressions that read `request.file` while judging something in it) and the
/// variables the file holds, found when first read and never when nothing
/// reads them.
pub(crate) struct FileScope<'a> {
    variables: &'a Variables,
    params: Var,
    request: Request,
    /// Per variable, whether the file holds its value.
    held: Vec<bool>,
    /// The values of the held variables, `None` when one could not be found:
    /// `failed` says why.
    cells: Vec<OnceLock<Found>>,
    failed: OnceLock<String>,
    /// What the fixes of the file share as JSON, whose `variables` are
    /// converted when first read.
    shared: Option<Arc<Value>>,
    /// The modules of the nodes judged, by path, as the file's judgments
    /// found them: none for a module the project does not know.
    modules: Mutex<BTreeMap<String, Option<Var>>>,
}

impl<'a> FileScope<'a> {
    /// The file holds the variables `held` says; none are found yet.
    pub(crate) fn new(
        variables: &'a Variables,
        params: Var,
        request: Request,
        held: Vec<bool>,
    ) -> Self {
        Self {
            variables,
            params,
            request,
            held,
            cells: variables.values.iter().map(|_| OnceLock::new()).collect(),
            failed: OnceLock::new(),
            shared: None,
            modules: Mutex::default(),
        }
    }

    /// The file and the variables as `shared` states them, `{"file": ...,
    /// "variables": {name: value}}`, each converted when first read; one that
    /// is not declared is refused.
    pub(crate) fn shared(
        variables: &'a Variables,
        params: Var,
        request: Request,
        shared: Arc<Value>,
    ) -> Result<Self, String> {
        let mut held = vec![false; variables.values.len()];
        for name in shared_variables(&shared).into_iter().flat_map(Map::keys) {
            let at = variables
                .index(name)
                .ok_or_else(|| format!("variable `{name}` is not declared"))?;
            held[at] = true;
        }
        Ok(Self {
            shared: Some(Arc::clone(&shared)),
            ..Self::new(variables, params, request.sharing(shared), held)
        })
    }

    /// The value of the held variable `name`, found when first read.
    pub(crate) fn variable(&self, name: &str) -> Result<&(dyn Val + 'static), ExecutionError> {
        let at = self
            .variables
            .index(name)
            .filter(|at| self.held[*at] && self.variables.used[*at])
            .ok_or_else(|| ExecutionError::no_such_key(name))?;
        let stated = || shared_variables(self.shared.as_ref()?)?.get(name);
        found(
            self.cells[at].get_or_init(|| match stated() {
                Some(value) => Ok(cel_var(value)),
                None => compute(
                    self.variables,
                    at,
                    self,
                    &self.failed,
                    self.request.language(),
                ),
            }),
            name,
            self.variables,
        )
    }

    /// The variables the file holds and the expressions reach, as JSON by
    /// name, found as the expressions find them; why one could not be found
    /// is the error. The inverse of [`shared`](Self::shared).
    pub(crate) fn held_values(&self) -> Result<Map<String, Value>, String> {
        let mut values = Map::new();
        for (at, (name, _)) in self.variables.values.iter().enumerate() {
            if !(self.held[at] && self.variables.used[at]) {
                continue;
            }
            let value = match self.variable(name) {
                Ok(value) => value,
                // What reads the variable where the language has not the
                // attribute is not applicable: the variable is not held.
                Err(e) if self.variables.absent.carried(&e).is_some() => continue,
                Err(e) => {
                    return Err(self.failure().map_or_else(|| e.to_string(), str::to_owned));
                }
            };
            let value =
                cel::Value::try_from(value).map_err(|e| format!("variable `{name}`: {e}"))?;
            values.insert(name.clone(), to_json(&value));
        }
        Ok(values)
    }

    /// The module at `path`, found by `find` when first asked for.
    pub(crate) fn module(&self, path: &str, find: impl FnOnce() -> Option<Var>) -> Option<Var> {
        let mut modules = self.modules.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = modules.get(path) {
            return found.clone();
        }
        let found = find();
        modules.insert(path.to_owned(), found.clone());
        found
    }

    /// The `request` the judgments of the file read.
    pub(crate) fn request(&self) -> &Request {
        &self.request
    }

    /// Why a variable could not be found, if one could not.
    pub(crate) fn failure(&self) -> Option<&str> {
        self.failed.get().map(String::as_str)
    }
}

impl VariableResolver for FileScope<'_> {
    fn resolve<'b>(&'b self, variable: &str) -> Option<CowVal<'b, 'b>> {
        match variable {
            PARAMS => Some(CowVal::Borrowed(self.params.as_ref())),
            REQUEST => Some(CowVal::Borrowed(&self.request)),
            VARIABLES => Some(CowVal::owned(View(FileVariables(self)))),
            _ => self.variable(named(variable)?).ok().map(CowVal::Borrowed),
        }
    }
}

/// `variables` while only what the file holds is read.
#[derive(Clone, Copy)]
struct FileVariables<'s, 'a>(&'s FileScope<'a>);

impl Fields for FileVariables<'_, '_> {
    fn field(&self, name: &str) -> Result<&(dyn Val + 'static), ExecutionError> {
        self.0.variable(name)
    }
}

/// What a variable is: its value, or why it has none.
type Found = Result<Var, Missing>;

/// Why a variable has no value.
enum Missing {
    /// It reads an attribute the language of the subject has not, `.0`.
    Absent(String),
    /// It failed: `failed` says why.
    Failed,
}

/// The `variables` that `shared` states, by name.
fn shared_variables(shared: &Value) -> Option<&Map<String, Value>> {
    shared.get("variables").and_then(Value::as_object)
}

/// The variable a read of `variables.<name>` names. CEL asks a resolver for
/// the whole name first: answered here, the value is borrowed from where it is
/// held. Selected from `variables`, which is made for each read, it would be
/// copied whole every time. One that cannot be found is left to that
/// selection, which gives the error.
fn named(variable: &str) -> Option<&str> {
    variable.strip_prefix(VARIABLES)?.strip_prefix('.')
}

/// The value of a variable as `cell` holds it, or the error that reading it
/// is: the absence it carries, so that what reads it is judged by the error
/// it returns.
fn found<'c>(
    cell: &'c Found,
    name: &str,
    variables: &Variables,
) -> Result<&'c (dyn Val + 'static), ExecutionError> {
    match cell {
        Ok(value) => Ok(value.as_ref()),
        Err(Missing::Absent(field)) => Err(variables.absent.carry(field)),
        Err(Missing::Failed) => Err(ExecutionError::undeclared_reference(name)),
    }
}

/// The value of variable number `at`, read through `resolver` as the
/// expressions of a judgment read it; why it has none when it could not be
/// found (`failed` says why, unless it reads what the language of the
/// subject (`language`) has not).
fn compute(
    variables: &Variables,
    at: usize,
    resolver: &dyn VariableResolver,
    failed: &OnceLock<String>,
    language: &str,
) -> Found {
    let (name, program) = &variables.values[at];
    let mut scope = variables.library.new_inner_scope();
    scope.set_variable_resolver(resolver);
    let value = match program.execute(&scope) {
        Ok(value) => value,
        Err(e) => {
            if let Some(field) = variables.absent.field(&e, language, program) {
                return Err(Missing::Absent(field));
            }
            // the first failure wins
            let _ = failed.set(format!("variable `{name}`: {e}"));
            return Err(Missing::Failed);
        }
    };
    Var::try_from(value).map_err(|_| {
        let _ = failed.set(format!("variable `{name}`: the value cannot be held"));
        Missing::Failed
    })
}

#[cfg(test)]
mod tests;
