//! The calls of a file as expressions read them: the `calls` a function holds,
//! the `arguments` of a call and the calls that `enclose` a place.
//!
//! A call written at one place may be stated several times (a guessed call for
//! each candidate): the calls here are the distinct places, the first one
//! stated standing for the place.

use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    path::Path,
    rc::Rc,
};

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
    /// The function literals among the arguments of the calls, by where they
    /// start, the outer of two before the inner.
    literals: Vec<Literal>,
}

struct Call<'a> {
    reference: &'a Reference,
    id: String,
}

struct Literal {
    span: Span,
    /// The call it is an argument of: an index into `calls`.
    call: usize,
    /// The nearest literal around it: an index into `literals`.
    around: Option<usize>,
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
                .map(|&at| file.value(self, &file.calls[at]))
                .collect(),
        )
    }

    /// The calls whose function-literal argument contains `span` of `file`,
    /// innermost first.
    pub(super) fn enclosing(&self, file: &Path, span: Span) -> Value {
        self.file_calls(file).enclosing(self, span)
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
    /// The call with its arguments and the calls that enclose it.
    fn value(&self, builder: &Builder<'a>, call: &Call<'a>) -> Value {
        let to = base::named(builder.project, &call.reference.to);
        json!({
            "id": call.id,
            "kind": call.reference.kind.as_str(),
            "to": { "id": to.id, "name": to.name, "qualified_name": to.qualified_name },
            "arguments": arguments(&call.reference.arguments),
            "enclosing": self.enclosing(builder, call.reference.span),
        })
    }

    /// The calls whose function-literal argument contains `span`, innermost
    /// first, each with what the calls inside it ask of it.
    fn enclosing(&self, builder: &Builder<'a>, span: Span) -> Value {
        // Literals nest or stand apart, so those around `span` are the last
        // one to start before it that reaches its end, and the ones around.
        let after = self
            .literals
            .partition_point(|literal| literal.span.start <= span.start);
        let mut at = after.checked_sub(1);
        while let Some(literal) = at.map(|at| &self.literals[at])
            && literal.span.end < span.end
        {
            at = literal.around;
        }
        let mut found = Vec::new();
        while let Some(literal) = at.map(|at| &self.literals[at]) {
            let call = &self.calls[literal.call];
            let to = base::named(builder.project, &call.reference.to);
            found.push(json!({
                "id": call.id,
                "kind": call.reference.kind.as_str(),
                "to": { "name": to.name, "qualified_name": to.qualified_name },
            }));
            at = literal.around;
        }
        Value::Array(found)
    }

    fn of(builder: &Builder<'a>, file: &Path) -> Self {
        let references: Vec<&Reference> = builder.project.references_in(file).collect();
        let ids = base::reference_ids(file, references.iter().copied());
        let mut found = Self {
            calls: Vec::new(),
            held: HashMap::new(),
            literals: Vec::new(),
        };
        let mut places: HashSet<Span> = HashSet::new();
        for (reference, id) in references.into_iter().zip(ids) {
            if reference.kind != ReferenceKind::Call || !places.insert(reference.span) {
                continue;
            }
            let at = found.calls.len();
            let literals = reference.arguments.iter().filter_map(|a| a.function);
            found.literals.extend(literals.map(|span| Literal {
                span,
                call: at,
                around: None,
            }));
            let holder = match &reference.from {
                Node::Symbol(id) => id.as_str().to_owned(),
                Node::Module(path) => path.clone(),
            };
            found.held.entry(holder).or_default().push(at);
            found.calls.push(Call { reference, id });
        }
        nest(&mut found.literals);
        found
    }
}

/// The arguments of a call as expressions read them.
pub(crate) fn arguments(arguments: &[Argument]) -> Value {
    Value::Array(
        arguments
            .iter()
            .map(|a| {
                let mut stated =
                    json!({ "constant": a.constant, "function_literal": a.function.is_some() });
                if let Some(parameter) = &a.parameter {
                    stated["parameter"] = json!(parameter);
                }
                stated
            })
            .collect(),
    )
}

/// Orders the literals by where they start and links each to the one around
/// it. Of two calls with one span the one stated first is the inner.
fn nest(literals: &mut [Literal]) {
    literals.sort_by_key(|literal| {
        (
            literal.span.start,
            Reverse(literal.span.end),
            Reverse(literal.call),
        )
    });
    let mut open: Vec<usize> = Vec::new();
    for at in 0..literals.len() {
        while open
            .last()
            .is_some_and(|&last| literals[last].span.end < literals[at].span.end)
        {
            open.pop();
        }
        literals[at].around = open.last().copied();
        open.push(at);
    }
}
