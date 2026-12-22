//! The calls of a file as expressions read them: the `calls` a function holds,
//! the `arguments` of a call and the calls that `enclose` a place.
//!
//! A call written at one place may be stated several times (a guessed call for
//! each candidate): the calls here are the distinct places, the first one
//! stated standing for the place.

use std::{cell::OnceCell, collections::HashMap, path::Path, rc::Rc};

use lighthouse_model::{
    Span,
    ucm::{Argument, Node, Reference, ReferenceKind, Symbol, SymbolKind},
};
use serde_json::{Value, json};

use super::Builder;
use crate::base;

/// The distinct calls of one file, in source order.
pub(super) struct FileCalls<'a> {
    calls: Vec<Call<'a>>,
    /// The calls each declaration holds: indexes into `calls`.
    held: HashMap<String, Vec<usize>>,
    /// The calls with a function literal among their arguments.
    functions: Vec<usize>,
}

struct Call<'a> {
    span: Span,
    /// The spans of the function literals among its arguments.
    literals: Vec<Span>,
    reference: &'a Reference,
    id: String,
    /// What the calls it encloses read of it, made once.
    outer: OnceCell<Value>,
}

impl<'a> Builder<'a> {
    /// The calls `symbol` holds, one for each place, in source order.
    pub(super) fn calls(&self, symbol: &Symbol) -> Value {
        // A variable's initializer holds calls too: only a function states them.
        if !matches!(
            symbol.kind,
            SymbolKind::Function | SymbolKind::Method | SymbolKind::Test
        ) {
            return Value::Array(Vec::new());
        }
        let file = self.file_calls(&symbol.file);
        let held = file.held.get(symbol.id.as_str());
        Value::Array(
            held.into_iter()
                .flatten()
                .map(|&at| file.value(self, &symbol.file, &file.calls[at]))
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
                .map(|call| calls.outer(self, file, call))
                .collect(),
        )
    }

    fn file_calls(&self, file: &Path) -> Rc<FileCalls<'a>> {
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

impl<'a> FileCalls<'a> {
    /// The call with the calls that enclose it.
    fn value(&self, builder: &Builder<'a>, file: &Path, call: &Call<'a>) -> Value {
        let mut value = self.plain(builder, file, call);
        let enclosing: Vec<Value> = self
            .enclosing(call.span)
            .into_iter()
            .map(|outer| self.outer(builder, file, outer))
            .collect();
        value["enclosing"] = Value::Array(enclosing);
        value
    }

    /// The call as a call that encloses another is read: its `id`, `kind`, `to`
    /// and `span`, which is all the calls inside it ask of it.
    fn outer(&self, builder: &Builder<'a>, file: &Path, call: &Call<'a>) -> Value {
        call.outer
            .get_or_init(|| {
                let value = self.plain(builder, file, call);
                let to = &value["to"];
                json!({
                    "id": value["id"],
                    "kind": value["kind"],
                    "to": { "name": to["name"], "qualified_name": to["qualified_name"] },
                })
            })
            .clone()
    }

    /// The call as a reference is read, without `from` and `enclosing`.
    fn plain(&self, builder: &Builder<'a>, file: &Path, call: &Call<'a>) -> Value {
        let mut value = base::call(builder.project, call.reference, file, &call.id);
        if let Some(map) = value.as_object_mut() {
            map.insert("arguments".to_owned(), arguments(&call.reference.arguments));
            for key in ["file", "line", "col", "resolution"] {
                map.remove(key);
            }
            if let Some(to) = map.get_mut("to").and_then(Value::as_object_mut) {
                to.retain(|key, _| matches!(key.as_str(), "id" | "name" | "qualified_name"));
            }
        }
        value
    }

    /// The calls whose function-literal argument contains `span`, innermost
    /// first.
    fn enclosing(&self, span: Span) -> Vec<&Call<'a>> {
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

    fn of(builder: &Builder<'a>, file: &Path) -> Self {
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
                reference,
                id: id.clone(),
                outer: OnceCell::new(),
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
