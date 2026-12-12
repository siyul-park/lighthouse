//! Reads one fact the way a check's expression would, for the tests that hold
//! what the facts depend on. Not part of the API.

use std::{any::Any, sync::Arc};

use lighthouse_model::ucm::{File, Model, Symbol};
use lighthouse_plugin::{Context, Error, Queries, Text, Workspace};
use serde_json::Value;

use lighthouse_spec::Env;

use crate::{Composition, attribute, builder::Builder, facts, indexes::Computed, library::Needs};

struct Absent<Q>(Q);

impl<Q: Queries> Queries for Absent<Q> {
    fn pull(&self, kind: &str, key: &str) -> Result<Arc<dyn Any + Send + Sync>, Error> {
        if kind == attribute::KIND {
            return Ok(Arc::new(attribute::Evaluated::default()));
        }
        self.0.pull(kind, key)
    }
}

/// The value of `fact` of `symbol`, as an expression that mentions it sees it.
pub fn symbol_fact(
    cel: &Env,
    (ctx, model): (&Context, &(dyn Model + Sync)),
    symbol: &Symbol,
    fact: &'static str,
) -> Result<Value, Error> {
    let needs = Needs::of(cel, [format!("x.{fact}").as_str()], []);
    let indexes = Computed::new(model, ctx.workspace);
    let builder = Builder::new(ctx, &indexes, &needs)?;
    Ok(builder.symbol(symbol)[fact].clone())
}

/// The value of `fact` of `file`, whose text is `text`.
pub fn file_fact(
    cel: &Env,
    (ctx, model): (&Context, &(dyn Model + Sync)),
    file: &File,
    text: &str,
    fact: &'static str,
) -> Result<Value, Error> {
    let needs = Needs::of(cel, [format!("x.{fact}").as_str()], []);
    let indexes = Computed::new(model, ctx.workspace);
    let builder = Builder::new(ctx, &indexes, &needs)?;
    Ok(builder.file(file, &Text::given(text))[fact].clone())
}

/// The indexes of `model` as a fixer pulls them, made from the model alone.
pub fn queries<'a>(model: &'a (dyn Model + Sync), ws: &'a Workspace) -> impl Queries + 'a {
    Computed::new(model, ws)
}

/// [`queries`] where every attribute has no value for the file: what a fixer
/// meets in a language the attributes have no block for.
pub fn queries_without_attributes<'a>(
    model: &'a (dyn Model + Sync),
    ws: &'a Workspace,
) -> impl Queries + 'a {
    Absent(Computed::new(model, ws))
}

/// The fields every node of a list carries about a symbol.
pub fn node_fields(project: &dyn Model, symbol: &Symbol) -> Vec<String> {
    facts::node(project, symbol)
        .as_object()
        .map(|fields| fields.keys().cloned().collect())
        .unwrap_or_default()
}

/// The libraries (id and version) a decision's expressions call, and its
/// check revision with `versions` standing in for the versions of those
/// libraries: what the stored findings of the rule depend on.
pub fn revision(
    comp: &Composition,
    decision: &lighthouse_spec::Decision,
    versions: impl Fn(&str) -> Option<String>,
) -> Result<(std::collections::BTreeMap<String, String>, String), String> {
    let rule = crate::check::Check::new(comp, decision)
        .map_err(|e| e.to_string())?
        .ok_or("the decision has no program check")?;
    let used = rule.libraries();
    let shown: std::collections::BTreeMap<String, String> = used
        .iter()
        .map(|(id, version)| (id.clone(), versions(id).unwrap_or_else(|| version.clone())))
        .collect();
    let revision = crate::check::revision(decision, &shown).map_err(|e| e.to_string())?;
    Ok((used, revision))
}
