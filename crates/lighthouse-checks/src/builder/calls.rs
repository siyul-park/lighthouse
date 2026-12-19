//! The calls of a file as expressions read them: the `calls` a function holds,
//! the `arguments` of a call and the calls that `enclose` a place.
//!
//! A call written at one place may be stated several times (a guessed call for
//! each candidate): the calls here are the distinct places, the first one
//! stated standing for the place.

use std::{collections::HashMap, path::Path, rc::Rc};

use lighthouse_model::{
    Span,
    ucm::{Argument, Node, Reference, ReferenceKind, Symbol},
};
use serde_json::{Value, json};

use super::Builder;
use crate::base;

/// The distinct calls of one file, in source order.
pub(super) struct FileCalls {
    calls: Vec<Call>,
    /// The calls each declaration holds: indexes into `calls`.
    held: HashMap<String, Vec<usize>>,
    /// The calls with a function literal among their arguments.
    functions: Vec<usize>,
}

struct Call {
    span: Span,
    /// The spans of the function literals among its arguments.
    literals: Vec<Span>,
    /// As a reference is read, without `from` and `enclosing`.
    value: Value,
}

impl Builder<'_> {
    /// The calls `symbol` holds, one for each place, in source order.
    pub(super) fn calls(&self, symbol: &Symbol) -> Value {
        let file = self.file_calls(&symbol.file);
        let held = file.held.get(symbol.id.as_str());
        Value::Array(
            held.into_iter()
                .flatten()
                .map(|&at| file.value(&file.calls[at]))
                .collect(),
        )
    }

    /// The calls whose function-literal argument contains `span` of `file`,
    /// innermost first.
    pub(super) fn enclosing(&self, file: &Path, span: Span) -> Value {
        let calls = self.file_calls(file);
        Value::Array(
            calls
                .enclosing(span)
                .into_iter()
                .map(|call| call.value.clone())
                .collect(),
        )
    }

    fn file_calls(&self, file: &Path) -> Rc<FileCalls> {
        if let Some(found) = self.calls.borrow().get(file) {
            return Rc::clone(found);
        }
        let found = Rc::new(FileCalls::of(self, file));
        self.calls
            .borrow_mut()
            .insert(file.to_path_buf(), Rc::clone(&found));
        found
    }
}

impl FileCalls {
    fn value(&self, call: &Call) -> Value {
        let mut value = call.value.clone();
        let enclosing: Vec<Value> = self
            .enclosing(call.span)
            .into_iter()
            .map(|outer| outer.value.clone())
            .collect();
        value["enclosing"] = Value::Array(enclosing);
        value
    }

    /// The calls whose function-literal argument contains `span`, innermost
    /// first.
    fn enclosing(&self, span: Span) -> Vec<&Call> {
        let mut found: Vec<(Span, &Call)> = self
            .functions
            .iter()
            .map(|&at| &self.calls[at])
            .filter_map(|call| {
                let literal = call
                    .literals
                    .iter()
                    .find(|l| l.start <= span.start && span.end <= l.end)?;
                Some((*literal, call))
            })
            .collect();
        found.sort_by(|(a, _), (b, _)| b.start.cmp(&a.start).then(a.end.cmp(&b.end)));
        found.into_iter().map(|(_, call)| call).collect()
    }

    fn of(builder: &Builder<'_>, file: &Path) -> Self {
        let references: Vec<&Reference> = builder.project.references_in(file).collect();
        let ids = base::reference_ids(file, references.iter().copied());
        let mut found = Self {
            calls: Vec::new(),
            held: HashMap::new(),
            functions: Vec::new(),
        };
        let mut places: HashMap<Span, ()> = HashMap::new();
        for (reference, id) in references.into_iter().zip(&ids) {
            if reference.kind != ReferenceKind::Call || places.insert(reference.span, ()).is_some()
            {
                continue;
            }
            let at = found.calls.len();
            let mut value = base::reference(builder.project, reference, file, id);
            if let Some(map) = value.as_object_mut() {
                map.remove("from");
                map.insert("arguments".to_owned(), arguments(&reference.arguments));
            }
            let literals: Vec<Span> = reference
                .arguments
                .iter()
                .filter_map(|a| a.function)
                .collect();
            if !literals.is_empty() {
                found.functions.push(at);
            }
            let holder = match &reference.from {
                Node::Symbol(id) => id.as_str().to_owned(),
                Node::Module(path) => path.clone(),
            };
            found.held.entry(holder).or_default().push(at);
            found.calls.push(Call {
                span: reference.span,
                literals,
                value,
            });
        }
        found
    }
}

/// The arguments of a call as expressions read them.
pub(crate) fn arguments(arguments: &[Argument]) -> Value {
    Value::Array(
        arguments
            .iter()
            .map(|a| json!({ "constant": a.constant, "function": a.function.is_some() }))
            .collect(),
    )
}
