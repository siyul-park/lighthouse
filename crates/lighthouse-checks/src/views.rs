//! The roots of an expression that hold named values: `variables` and
//! `request`. Each is read by field, in place, so a value is never copied
//! into a map: `variables.found` is the value of the variable `found` as the
//! evaluation holds it.

use std::sync::Arc;
use std::{
    fmt::{self, Debug},
    sync::OnceLock,
};

use cel::{
    ExecutionError,
    common::{
        traits::Indexer,
        types::{CelString, DYN_TYPE, Type},
        value::{CowVal, Val},
    },
};
use serde_json::{Map, Value, json};

use crate::eval::{Var, cel_var};

/// What a root holds, by name.
pub(crate) trait Fields: Send + Sync + Clone {
    /// The value of the field `name`; `NoSuchKey` when there is none, which
    /// `has()` reads as false.
    fn field(&self, name: &str) -> Result<&(dyn Val + 'static), ExecutionError>;
}

/// A root read by field.
pub(crate) struct View<F>(pub(crate) F);

impl<F> Debug for View<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("View")
    }
}

impl<F: Fields> Val for View<F> {
    fn get_type(&self) -> &Type {
        &DYN_TYPE
    }

    fn cel_type() -> &'static Type {
        &DYN_TYPE
    }

    fn as_indexer<'b, 'v>(&'b self) -> Option<&'b (dyn Indexer + 'v)>
    where
        Self: 'v,
    {
        Some(self)
    }

    fn clone_as_boxed<'v>(&self) -> Box<dyn Val + 'v>
    where
        Self: 'v,
    {
        Box::new(View(self.0.clone()))
    }
}

impl<F: Fields> Indexer for View<F> {
    fn get<'b, 'v>(&'b self, idx: &dyn Val) -> Result<CowVal<'b, 'v>, ExecutionError>
    where
        Self: 'v,
    {
        let Some(name) = idx.downcast_ref::<CelString>() else {
            return Err(ExecutionError::UnexpectedType {
                got: idx.get_type().name().to_owned(),
                want: "string".to_owned(),
            });
        };
        self.0.field(name.inner()).map(CowVal::Borrowed)
    }

    fn steal<'v>(self: Box<Self>, idx: &dyn Val) -> Result<Box<dyn Val + 'v>, ExecutionError>
    where
        Self: 'v,
    {
        self.get(idx).map(CowVal::into_owned)
    }
}

/// The context of a run: what `request` holds.
pub(crate) struct Request {
    /// Shared by the copies for the modules: a file holds all its symbols.
    file: Arc<OnceLock<Var>>,
    /// What the fixes of the file share as JSON, whose `file` is converted
    /// when an expression first reads it.
    shared: Option<Arc<Value>>,
    /// The module of the subject judged, when it has one.
    module: Option<Var>,
    rule: Var,
    language: Var,
    /// The language of the run, as text.
    language_text: String,
    finding: Option<Var>,
}

impl Request {
    /// The request of a run of `rule` over `language`.
    pub(crate) fn new(id: &str, severity: &str, language: &str) -> Self {
        Self {
            file: Arc::default(),
            shared: None,
            module: None,
            rule: cel_var(json!({ "id": id, "severity": severity })),
            language: cel_var(Value::String(language.to_owned())),
            language_text: language.to_owned(),
            finding: None,
        }
    }

    /// The same request about `finding`, the one a fix is asked for.
    pub(crate) fn about(mut self, finding: Var) -> Self {
        self.finding = Some(finding);
        self
    }

    /// The same request, its file as `shared` states it.
    #[must_use]
    pub(crate) fn sharing(mut self, shared: Arc<Value>) -> Self {
        self.shared = Some(shared);
        self
    }

    /// The `variables` the fixes of the file share, by name.
    pub(crate) fn shared_variables(&self) -> Option<&Map<String, Value>> {
        self.shared.as_ref()?.get("variables")?.as_object()
    }

    /// The same request for a subject in `module`.
    #[must_use]
    pub(crate) fn in_module(&self, module: Var) -> Self {
        Self {
            module: Some(module),
            ..self.clone_whole()
        }
    }

    fn clone_whole(&self) -> Self {
        Self {
            file: self.file.clone(),
            shared: self.shared.clone(),
            module: self.module.clone(),
            rule: self.rule.clone(),
            language: self.language.clone(),
            language_text: self.language_text.clone(),
            finding: self.finding.clone(),
        }
    }

    /// The language of the run.
    pub(crate) fn language(&self) -> &str {
        &self.language_text
    }

    fn file(&self) -> Option<&Var> {
        let stated = || self.shared.as_ref()?.get("file").filter(|f| !f.is_null());
        self.file
            .get()
            .or_else(|| stated().map(|file| self.file.get_or_init(|| cel_var(file.clone()))))
    }

    /// Holds the file of the run, once.
    pub(crate) fn set_file(&self, file: Var) {
        let _ = self.file.set(file);
    }
}

impl Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Request")
    }
}

impl Val for Request {
    fn get_type(&self) -> &Type {
        &DYN_TYPE
    }

    fn cel_type() -> &'static Type {
        &DYN_TYPE
    }

    fn as_indexer<'b, 'v>(&'b self) -> Option<&'b (dyn Indexer + 'v)>
    where
        Self: 'v,
    {
        Some(self)
    }

    fn clone_as_boxed<'v>(&self) -> Box<dyn Val + 'v>
    where
        Self: 'v,
    {
        Box::new(self.clone_whole())
    }
}

impl Indexer for Request {
    fn get<'b, 'v>(&'b self, idx: &dyn Val) -> Result<CowVal<'b, 'v>, ExecutionError>
    where
        Self: 'v,
    {
        let Some(name) = idx.downcast_ref::<CelString>() else {
            return Err(ExecutionError::UnexpectedType {
                got: idx.get_type().name().to_owned(),
                want: "string".to_owned(),
            });
        };
        let found = match name.inner() {
            "file" => self.file(),
            "module" => self.module.as_ref(),
            "rule" => Some(&self.rule),
            "language" => Some(&self.language),
            "finding" => self.finding.as_ref(),
            _ => None,
        };
        found
            .map(|value| CowVal::Borrowed(value.as_ref()))
            .ok_or_else(|| ExecutionError::no_such_key(name.inner()))
    }

    fn steal<'v>(self: Box<Self>, idx: &dyn Val) -> Result<Box<dyn Val + 'v>, ExecutionError>
    where
        Self: 'v,
    {
        self.get(idx).map(CowVal::into_owned)
    }
}
