//! The attributes about the types a declaration is written with (`params` and
//! `results` of a function, `type` of a field) and the body events of a function, which a
//! `select: event` check takes one finding each.

use lighthouse_model::{
    Span,
    ucm::{Event, Symbol, TypeRef},
};
use serde_json::{Map, Value, json};

use super::{Builder, Summary, users::declared};
use crate::eval::{Var, cel_var};

/// One event of a function, ready to be judged.
pub(crate) struct EventSubject {
    pub native: Var,
    pub span: Span,
    /// What tells this event from the others of the function from one run to
    /// the next: its kind and its place among the events of that kind.
    pub key: String,
}

impl Builder<'_> {
    /// `params`, `results`, `type`, `constructs`, `configures` and `optional`, for the expressions that mention them,
    /// of a node `hop` hops from the node of the check.
    pub(super) fn api_fields(
        &self,
        map: &mut Map<String, Value>,
        symbol: &Symbol,
        summary: Summary<'_>,
        hop: usize,
    ) {
        let needs = self.needs_at(hop);
        if needs.field("params") || needs.field("results") {
            let signature = summary.get().map(|s| &s.signature);
            let list = |types: Option<&[TypeRef]>| {
                types
                    .unwrap_or_default()
                    .iter()
                    .enumerate()
                    .map(|(at, t)| self.type_ref(Some(t), at, hop))
                    .collect::<Vec<_>>()
            };
            map.insert(
                "params".to_owned(),
                json!(list(signature.map(|s| s.params.as_slice()))),
            );
            map.insert(
                "results".to_owned(),
                json!(list(signature.map(|s| s.results.as_slice()))),
            );
        }
        if needs.field("constructs") {
            let constructs = summary.get().is_some_and(|s| s.constructs);
            map.insert("constructs".to_owned(), json!(constructs));
        }
        if needs.field("configures") {
            let named = summary
                .get()
                .and_then(|s| s.configures.as_deref())
                .and_then(|id| id.rsplit_once("::"))
                .map_or("", |(_, name)| name);
            map.insert("configures".to_owned(), json!(named));
        }
        if needs.field("optional") {
            map.insert("optional".to_owned(), json!(symbol.optional));
        }
        if needs.field("type") {
            let written = self.type_ref(symbol.type_ref.as_ref(), 0, hop);
            map.insert("type".to_owned(), written);
        }
    }

    /// A type as a declaration `hop` hops from the node of the check writes it;
    /// `known` is false for a field the provider gave no type. `definition` is
    /// the declaration of the project it names, a node one hop further.
    fn type_ref(&self, t: Option<&TypeRef>, index: usize, hop: usize) -> Value {
        let mut value = json!({
            "index": index,
            "known": t.is_some(),
            "text": t.map_or("", |t| t.text.as_str()),
            "symbol": t.and_then(|t| t.symbol.as_deref()).unwrap_or_default(),
            "exported": t.and_then(|t| t.exported).unwrap_or(false),
        });
        if self.needs_at(hop).field("definition") {
            value["definition"] = t
                .and_then(|t| t.symbol.as_deref())
                .and_then(|ty| declared(self.project, ty))
                .map_or(Value::Null, |s| self.related(s, hop + 1));
        }
        value
    }

    /// The events of a function, each as `event` sees it: `kind`, `detail`,
    /// the place (`line`, `end_line`, `col`, `end_col`) and the function it is in
    /// (`func`).
    pub(crate) fn event_fields(&self, symbol: &Symbol) -> Vec<EventSubject> {
        let Some(summary) = self.project.function(&symbol.id) else {
            return Vec::new();
        };
        if summary.events.is_empty() {
            return Vec::new();
        }
        let func = self.symbol(symbol);
        let mut seen: Vec<((&str, &str), u32)> = Vec::new();
        summary
            .events
            .iter()
            .map(|event| {
                let kind = event.kind.as_str();
                let detail = event.detail.as_deref().unwrap_or_default();
                let ordinal = ordinal(&mut seen, (kind, detail));
                EventSubject {
                    native: cel_var(&event_value(event, &func)),
                    span: event.span,
                    key: format!("{}#{kind}#{detail}#{ordinal}", symbol.id.as_str()),
                }
            })
            .collect()
    }
}

/// How many events of the same kind and detail came before this one, so that
/// a different event in front of it does not move its identity.
fn ordinal<'a>(seen: &mut Vec<((&'a str, &'a str), u32)>, id: (&'a str, &'a str)) -> u32 {
    match seen.iter_mut().find(|(k, _)| *k == id) {
        Some((_, n)) => {
            *n += 1;
            *n
        }
        None => {
            seen.push((id, 0));
            0
        }
    }
}

fn event_value(event: &Event, func: &Value) -> Value {
    json!({
        "kind": event.kind.as_str(),
        "detail": event.detail.clone().unwrap_or_default(),
        "line": event.span.start.line,
        "end_line": event.span.end.line,
        "col": event.span.start.col,
        "end_col": event.span.end.col,
        "func": func,
    })
}
