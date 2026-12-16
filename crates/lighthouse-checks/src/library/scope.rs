//! The variables of CEL read in place while judgments run: the `params`, the
//! `request`, the variables found when first read, and the `object`. What a
//! file's judgments share is held once ([`FileScope`]); what only one node
//! reads is found for it ([`NodeScope`]). A check, a fix and an attribute
//! block are judged through the same two.

use std::sync::OnceLock;

use cel::{
    ExecutionError,
    common::value::{CowVal, Val},
    context::VariableResolver,
};
use lighthouse_spec::{OBJECT, PARAMS, REQUEST, VARIABLES};
use serde_json::{Map, Value};

use super::Variables;
use crate::{
    eval::{Var, to_json},
    views::{Fields, Request, View},
};

/// The variables of one judgment: the node judged, if any, and the variables
/// that read it, found when first read; the rest is the file's.
pub(crate) struct NodeScope<'a> {
    file: &'a FileScope<'a>,
    /// The node, under the name `object`.
    object: Option<&'a dyn Val>,
    own: Vec<OnceLock<Option<Var>>>,
    /// Why a variable of this node could not be found: another node's failure
    /// is not this one's.
    failed: OnceLock<String>,
    /// The attribute a variable of this node read that the node has not.
    unavailable: OnceLock<String>,
}

impl<'a> NodeScope<'a> {
    pub(crate) fn new(file: &'a FileScope<'a>, object: Option<&'a dyn Val>) -> Self {
        Self {
            file,
            object,
            own: file
                .variables
                .values
                .iter()
                .map(|_| OnceLock::new())
                .collect(),
            failed: OnceLock::new(),
            unavailable: OnceLock::new(),
        }
    }

    /// The attribute that a variable of the node or of its file read and the
    /// subject's language does not have, if one did: what read it is not
    /// applicable to the subject.
    pub(crate) fn unavailable(&self) -> Option<&str> {
        self.unavailable
            .get()
            .map(String::as_str)
            .or_else(|| self.file.unavailable())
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
            Some(at) => self.own[at]
                .get_or_init(|| {
                    compute(
                        variables,
                        at,
                        self,
                        (
                            &self.failed,
                            &self.unavailable,
                            self.file.request.language(),
                        ),
                    )
                })
                .as_ref()
                .map(|value| value.as_ref())
                .ok_or_else(|| ExecutionError::undeclared_reference(name)),
            None => self.file.variable(name),
        }
    }
}

impl VariableResolver for NodeScope<'_> {
    fn resolve<'b>(&'b self, variable: &str) -> Option<CowVal<'b, 'b>> {
        match variable {
            OBJECT => self.object.map(CowVal::Borrowed),
            VARIABLES => Some(CowVal::owned(View(NodeVariables(self)))),
            _ => self.file.resolve(variable),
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
    cells: Vec<OnceLock<Option<Var>>>,
    failed: OnceLock<String>,
    unavailable: OnceLock<String>,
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
            unavailable: OnceLock::new(),
        }
    }

    /// The file holds the variables `found`, with the values already found;
    /// one that is not declared, or found twice, is refused.
    pub(crate) fn found(
        variables: &'a Variables,
        params: Var,
        request: Request,
        found: Vec<(String, Var)>,
    ) -> Result<Self, String> {
        let held: Vec<bool> = variables
            .values
            .iter()
            .map(|(name, _)| found.iter().any(|(held, _)| held == name))
            .collect();
        let scope = Self::new(variables, params, request, held);
        for (name, value) in found {
            let at = variables
                .index(&name)
                .ok_or_else(|| format!("variable `{name}` is not declared"))?;
            scope.cells[at]
                .set(Some(value))
                .map_err(|_| format!("variable `{name}` is found twice"))?;
        }
        Ok(scope)
    }

    /// The value of the held variable `name`, found when first read.
    pub(crate) fn variable(&self, name: &str) -> Result<&(dyn Val + 'static), ExecutionError> {
        let at = self
            .variables
            .index(name)
            .filter(|at| self.held[*at] && self.variables.used[*at])
            .ok_or_else(|| ExecutionError::no_such_key(name))?;
        self.cells[at]
            .get_or_init(|| {
                compute(
                    self.variables,
                    at,
                    self,
                    (&self.failed, &self.unavailable, self.request.language()),
                )
            })
            .as_ref()
            .map(|value| value.as_ref())
            .ok_or_else(|| ExecutionError::undeclared_reference(name))
    }

    /// The variables the file holds and the expressions reach, as JSON by
    /// name, found as the expressions find them; why one could not be found
    /// is the error. The inverse of [`found`](Self::found).
    pub(crate) fn held_values(&self) -> Result<Map<String, Value>, String> {
        let mut values = Map::new();
        for (at, (name, _)) in self.variables.values.iter().enumerate() {
            if !(self.held[at] && self.variables.used[at]) {
                continue;
            }
            let value = self
                .variable(name)
                .map_err(|e| self.failure().map_or_else(|| e.to_string(), str::to_owned))?;
            let value =
                cel::Value::try_from(value).map_err(|e| format!("variable `{name}`: {e}"))?;
            values.insert(name.clone(), to_json(&value));
        }
        Ok(values)
    }

    /// The `request` the judgments of the file read.
    pub(crate) fn request(&self) -> &Request {
        &self.request
    }

    /// Why a variable could not be found, if one could not.
    pub(crate) fn failure(&self) -> Option<&str> {
        self.failed.get().map(String::as_str)
    }

    /// The attribute a variable of the file read that its language does not
    /// have, if one did.
    pub(crate) fn unavailable(&self) -> Option<&str> {
        self.unavailable.get().map(String::as_str)
    }
}

impl VariableResolver for FileScope<'_> {
    fn resolve<'b>(&'b self, variable: &str) -> Option<CowVal<'b, 'b>> {
        match variable {
            PARAMS => Some(CowVal::Borrowed(self.params.as_ref())),
            REQUEST => Some(CowVal::Borrowed(&self.request)),
            VARIABLES => Some(CowVal::owned(View(FileVariables(self)))),
            _ => None,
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

/// The value of variable number `at`, read through `resolver` as the
/// expressions of a judgment read it; `None` when it could not be found, and
/// `failed` says why, or `unavailable` that it read an attribute the
/// language of the subject (`language`) does not have.
fn compute(
    variables: &Variables,
    at: usize,
    resolver: &dyn VariableResolver,
    (failed, unavailable, language): (&OnceLock<String>, &OnceLock<String>, &str),
) -> Option<Var> {
    let (name, program) = &variables.values[at];
    let mut scope = variables.library.new_inner_scope();
    scope.set_variable_resolver(resolver);
    let value = program
        .execute(&scope)
        .map_err(|e| {
            if let Some(field) = variables.absent.field(&e, language) {
                let _ = unavailable.set(field);
            }
            format!("variable `{name}`: {e}")
        })
        .and_then(|value| {
            Var::try_from(value).map_err(|_| format!("variable `{name}`: the value cannot be held"))
        });
    match value {
        Ok(value) => Some(value),
        Err(message) => {
            // the first failure wins
            let _ = failed.set(message);
            None
        }
    }
}

#[cfg(test)]
mod tests;
